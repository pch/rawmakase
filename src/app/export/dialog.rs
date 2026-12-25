//! Lightroom's Export dialog, and the question it asks when the file exists.
use super::{Editor, Status};
use crate::app::export::naming::menu::Choice;
use crate::app::export::naming::presets::Preset;
use crate::app::extensions::FormOf;
use crate::app::shell::dialogs::DialogPurpose;
use crate::app::shell::host::HostRequest;
use crate::app::ui::design::{Tone, button, radius, size, space, text};
use crate::app::ui::theme;
use crate::app::ui::widgets::{confirm_modal, form_row, modal_frame, pretty_path, primary_button};
use crate::color::OutputSpace;
use crate::export_settings::{AfterExport, Destination, Existing, Format, Include, NameContext};
use eframe::egui::{self, Color32, Sense, Stroke, Vec2};
use std::path::{Path, PathBuf};

const WIDTH: f32 = 880.;
/// The presets' column, on the dialog's left.
const PRESETS: f32 = 220.;
const HEIGHT: f32 = 600.;
/// The name the built-in watermark is listed under.
const SIMPLE_COPYRIGHT_LABEL: &str = "Simple Copyright Watermark";

fn destination_label(d: Destination) -> &'static str {
    match d {
        Destination::SameFolder => "Same folder as original photo",
        Destination::Desktop => "Desktop",
        Destination::Pictures => "Pictures",
        Destination::Folder => "Specific folder",
    }
}
fn existing_label(e: Existing) -> &'static str {
    match e {
        Existing::Ask => "Ask what to do",
        Existing::Unique => "Choose a new name for the exported file",
        Existing::Overwrite => "Overwrite without warning",
        Existing::Skip => "Skip",
    }
}

impl Editor {
    pub(in crate::app) fn export_windows(&mut self, ctx: &egui::Context) {
        self.conflict_window(ctx);
        if self.exports.dialog {
            self.export_dialog(ctx);
        }
        self.watermark_editor(ctx);
        self.name_editor_window(ctx);
        self.export_waiting(ctx);
        self.export_later();
    }

    fn export_dialog(&mut self, ctx: &egui::Context) {
        let palette = theme::palette(ctx);
        // Names and folders are shown for the first photo.
        let (source, fields, place) = self
            .exports
            .scope
            .photos
            .first()
            .map(|p| (p.source.clone(), p.fields.clone(), p.place))
            .unwrap_or_default();
        let count = self.exports.scope.photos.len();
        let chosen = self.exports.scope.chosen.max(count);
        // As the export names it.
        let at = NameContext {
            index: place,
            total: chosen,
            fields: &fields,
        };
        // What the names need from the files is read once they need it
        // (here, or once the Filename Template Editor adds it); Export waits
        // for it, and says when it could not be read.
        let template = self.exports.draft.name_template();
        self.names_wait(&template);
        let read = self.names_read_status(&template);
        let reading = matches!(read, Some(Status::Reading { .. }));
        let left_out = self.exports.scope.left_out.clone();
        // Return is the Export button, as in Lightroom, also from a text field;
        // it is taken before the dialog draws so a focused control does not also
        // act on it. An open menu, the Edit Watermark window on top, or a preset's
        // name being typed (Return saves it) keeps it.
        let mut confirmed = (!egui::Popup::is_any_open(ctx)
            && self.exports.watermark_editor.is_none()
            && self.exports.name_editor.is_none()
            && self.exports.presets.naming.is_none()
            && self.exports.presets.renaming.is_none()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)))
        .then_some(true);
        let response = egui::Modal::new(egui::Id::new("export-dialog"))
            .backdrop_color(Color32::from_black_alpha(140))
            .frame(modal_frame(&palette))
            .show(ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::new(WIDTH, HEIGHT), Sense::hover());
                let title = if count == 1 {
                    "Export One File".to_string()
                } else {
                    format!("Export {count} Files")
                };
                crate::app::ui::widgets::name_dialog(ui, &title);
                ui.painter().text(
                    rect.left_top() + Vec2::new(24., 26.),
                    egui::Align2::LEFT_CENTER,
                    title,
                    egui::FontId::proportional(text::TITLE),
                    palette.tone(Tone::STRONG),
                );
                // Said before the export starts: what will not be exported, and why.
                if !left_out.is_empty() {
                    let mut reasons: Vec<(String, usize)> = Vec::new();
                    for (_, why) in &left_out {
                        match reasons.iter_mut().find(|(r, _)| r == why) {
                            Some((_, n)) => *n += 1,
                            None => reasons.push((why.clone(), 1)),
                        }
                    }
                    let reasons = reasons
                        .iter()
                        .map(|(why, n)| format!("{why} ({n})"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let line = format!(
                        "{} won't be exported: {reasons}",
                        crate::app::ui::widgets::plural(left_out.len(), "photo", "photos")
                    );
                    let at = egui::Rect::from_min_size(
                        rect.left_top() + Vec2::new(200., 16.),
                        Vec2::new(WIDTH - 224., 20.),
                    );
                    ui.put(
                        at,
                        egui::Label::new(
                            egui::RichText::new(line)
                                .size(text::LABEL)
                                .color(Color32::from_rgb(230, 170, 100)),
                        )
                        .truncate(),
                    )
                    .on_hover_text(
                        left_out
                            .iter()
                            .map(|(name, why)| format!("{name}: {why}"))
                            .collect::<Vec<_>>()
                            .join("\n"),
                    );
                }
                // One split card: the vertical tab rail on the left and the
                // active tab's settings on the right.
                let (top, bottom) = (rect.top() + 52., rect.bottom() - 76.);
                let card = egui::Rect::from_min_max(
                    egui::pos2(rect.left() + 24., top),
                    egui::pos2(rect.right() - 24., bottom),
                );
                let column = egui::Rect::from_min_max(
                    card.min,
                    egui::pos2(card.left() + PRESETS, card.bottom()),
                );
                let settings =
                    egui::Rect::from_min_max(egui::pos2(column.right(), card.top()), card.max);
                // Slightly recessed surface behind the tab rail so the right
                // pane reads as the active tab's content.
                ui.painter().rect_filled(
                    column,
                    egui::CornerRadius {
                        nw: radius::CARD as u8,
                        sw: radius::CARD as u8,
                        ne: 0,
                        se: 0,
                    },
                    Color32::from_black_alpha(38),
                );
                ui.painter().rect_stroke(
                    card,
                    radius::CARD,
                    Stroke::new(1., palette.tone(Tone::RAISED)),
                    egui::StrokeKind::Inside,
                );
                ui.painter().vline(
                    column.right(),
                    card.y_range(),
                    Stroke::new(1., palette.tone(Tone::RAISED)),
                );
                // Extend 1px across the divider so the active tab merges
                // seamlessly into the right-hand settings pane.
                let inside = egui::Rect::from_min_max(
                    column.min + Vec2::new(8., 2.),
                    egui::pos2(column.right() + 1., column.max.y - 8.),
                );
                self.presets_column(&mut ui.new_child(egui::UiBuilder::new().max_rect(inside)));
                let body = settings.shrink2(Vec2::new(8., 2.));
                let mut content = ui.new_child(egui::UiBuilder::new().max_rect(body));
                let ticked = self.exports.presets.ticked.len();
                let active_ticked = self
                    .exports
                    .presets
                    .ticked
                    .contains(&self.exports.presets.active);
                if ticked > 0 && !active_ticked {
                    content.add_space(space::S);
                    let active_label = self.exports.presets.tab_label(&self.exports.presets.active);
                    let notice = if ticked == 1
                        && let Some(only) = self.exports.presets.ticked.iter().next()
                    {
                        format!(
                            "“{active_label}” is not checked — only “{}” will be exported",
                            self.exports.presets.tab_label(only)
                        )
                    } else {
                        format!(
                            "“{active_label}” is not checked — {} will be exported",
                            crate::app::ui::widgets::plural(
                                ticked,
                                "checked export",
                                "checked exports"
                            )
                        )
                    };
                    let (banner, _) = content.allocate_exact_size(
                        Vec2::new(content.available_width(), size::FIELD + 10.),
                        Sense::hover(),
                    );
                    content.painter().rect(
                        banner,
                        radius::CONTROL,
                        Color32::from_rgba_unmultiplied(230, 170, 100, 24),
                        Stroke::new(1., Color32::from_rgba_unmultiplied(230, 170, 100, 90)),
                        egui::StrokeKind::Inside,
                    );
                    let inner = banner.shrink2(Vec2::new(space::M, 5.));
                    let mut row = content.new_child(
                        egui::UiBuilder::new()
                            .max_rect(inner)
                            .layout(egui::Layout::right_to_left(egui::Align::Center)),
                    );
                    if row
                        .add(egui::Button::new("Include").min_size(Vec2::new(64., size::FIELD)))
                        .clicked()
                    {
                        self.exports
                            .presets
                            .ticked
                            .insert(self.exports.presets.active.clone());
                    }
                    row.add_space(space::M);
                    row.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&notice)
                                    .size(text::LABEL)
                                    .color(Color32::from_rgb(230, 170, 100)),
                            )
                            .truncate(),
                        )
                        .on_hover_text(&notice);
                    });
                    content.add_space(space::XS);
                }
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(&mut content, |ui| {
                        self.export_sections(ui, &source, &at, read.as_ref());
                    });
                ui.painter().hline(
                    rect.x_range(),
                    rect.bottom() - 64.,
                    Stroke::new(1., palette.tone(Tone::RAISED)),
                );
                let footer = egui::Rect::from_min_max(
                    egui::pos2(rect.left() + 24., rect.bottom() - 56.),
                    egui::pos2(rect.right() - 24., rect.bottom() - 8.),
                );
                let mut bar = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(footer)
                        .layout(egui::Layout::right_to_left(egui::Align::Center)),
                );
                bar.spacing_mut().button_padding = button::DIALOG;
                // Re-read after the banner's Include button may have changed it.
                let ticked = self.exports.presets.ticked.len();
                let single_active_ticked = ticked == 1
                    && self
                        .exports
                        .presets
                        .ticked
                        .contains(&self.exports.presets.active);
                let batch_export = ticked > 0 && !single_active_ticked;
                // Checked tabs other than the single active one export with
                // their own settings, so the names shown here aren't waited for.
                let export = match &read {
                    _ if ticked == 0 => "Export".into(),
                    _ if ticked > 1 => format!(
                        "Export {}",
                        crate::app::ui::widgets::plural(ticked, "Output", "Outputs")
                    ),
                    _ if batch_export => "Export 1 Checked".into(),
                    Some(Status::Reading { done, total }) => {
                        format!("Reading photo info… {done} of {total}")
                    }
                    Some(Status::Failed(_)) => "Export without them".into(),
                    _ => "Export".into(),
                };
                let can_export = ticked > 0 && (!reading || batch_export);
                if bar
                    .add_enabled_ui(can_export, |ui| primary_button(ui, &export))
                    .inner
                    .clicked()
                {
                    confirmed = Some(true);
                }
                if bar
                    .add(egui::Button::new("Cancel").min_size(Vec2::new(84., 30.)))
                    .clicked()
                {
                    confirmed = Some(false);
                }
                if ticked == 0 {
                    bar.add_space(space::L);
                    bar.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new("Check at least one export")
                                    .size(text::LABEL)
                                    .color(palette.tone(Tone::MUTED)),
                            )
                            .truncate(),
                        );
                    });
                } else if ticked > 1 {
                    let shares = self
                        .exports
                        .presets
                        .shares_folder_cached(&self.exports.scope.photos, &self.exports.draft);
                    let mut subfolder_changed = false;
                    bar.add_space(space::L);
                    bar.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        if shares {
                            subfolder_changed = ui
                                .checkbox(
                                    &mut self.exports.presets.batch_subfolders,
                                    "Put each export in its own subfolder",
                                )
                                .on_hover_text(
                                    "Two or more checked exports save to the same folder",
                                )
                                .changed();
                        } else {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(
                                        "Each checked export saves to its configured folder",
                                    )
                                    .size(text::LABEL)
                                    .color(palette.tone(Tone::MUTED)),
                                )
                                .truncate(),
                            );
                        }
                    });
                    if subfolder_changed {
                        let _ = self.save_session();
                    }
                } else if batch_export
                    && let Some(only) = self.exports.presets.ticked.iter().next().cloned()
                {
                    let only_label = self.exports.presets.tab_label(&only);
                    let target = self
                        .exports
                        .presets
                        .live_settings_cached(&only, &self.exports.draft)
                        .and_then(|s| {
                            s.target_for(&source, &at, &Self::user_folders(s.destination))
                        });
                    let (text, tip) = match target {
                        Some((path, _)) => (
                            format!("Exports “{only_label}” to {}", pretty_path(&path)),
                            Some(path.display().to_string()),
                        ),
                        None => (format!("Exports “{only_label}”"), None),
                    };
                    bar.add_space(space::L);
                    bar.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let label = ui.add(
                            egui::Label::new(
                                egui::RichText::new(text)
                                    .size(text::LABEL)
                                    .color(palette.tone(Tone::MUTED)),
                            )
                            .truncate(),
                        );
                        if let Some(tip) = tip {
                            label.on_hover_text(tip);
                        }
                    });
                } else if let Some((target, _)) = self.exports.draft.target_for(
                    &source,
                    &at,
                    &Self::user_folders(self.exports.draft.destination),
                ) {
                    bar.add_space(space::L);
                    bar.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(format!("Saves to {}", pretty_path(&target)))
                                    .size(text::LABEL)
                                    .color(palette.tone(Tone::MUTED)),
                            )
                            .truncate(),
                        )
                        .on_hover_text(target.display().to_string());
                    });
                }
            });
        // Escape closes one window at a time: a window opened from the
        // dialog keeps it, also on the frame it opens, while the dialog is
        // still the top one.
        let close = self.exports.watermark_editor.is_none()
            && self.exports.name_editor.is_none()
            && self.exports.presets.naming.is_none()
            && self.exports.presets.renaming.is_none()
            && response.should_close();
        let single_active_ticked = self.exports.presets.ticked.len() == 1
            && self
                .exports
                .presets
                .ticked
                .contains(&self.exports.presets.active);
        match confirmed.or(close.then_some(false)) {
            Some(true) if self.exports.presets.ticked.is_empty() => {}
            Some(true) if !self.exports.presets.ticked.is_empty() && !single_active_ticked => {
                // Closed first: the presets' exports wait while it is open.
                self.exports.dialog = false;
                match self.export_ticked() {
                    Ok(()) => self.exports.option_form = Default::default(),
                    Err(why) => {
                        self.exports.dialog = true;
                        self.core.messages.warn(why);
                    }
                }
            }
            // Return too waits for the names' files.
            Some(true) if reading => {}
            Some(true)
                if self
                    .exports
                    .draft
                    .target(&source, &Self::user_folders(self.exports.draft.destination))
                    .is_none() =>
            {
                self.core.messages.warn("Choose a folder to export to");
            }
            Some(true) if let Err(e) = self.exports.draft.check_output() => {
                self.core.messages.warn(e.to_string());
            }
            Some(true) => {
                if let Some(key) = self.exports.draft.send_to.clone() {
                    self.take_send_to_drafts(&key, true);
                }
                self.exports.option_form = Default::default();
                self.exports.dialog = false;
                self.export(self.exports.draft.clone());
            }
            Some(false) => {
                // Nothing typed outlives a cancelled dialog, nor a ticked
                // preset's settings waiting to be saved as the last export's.
                self.exports.option_form = Default::default();
                self.exports.save_as = None;
                self.exports.dialog = false;
                self.exports.read.cancel();
            }
            None => {}
        }
    }

    /// The dialog's sections, in its scroll area; a shot draws them whole.
    pub(super) fn export_sections(
        &mut self,
        ui: &mut egui::Ui,
        source: &Path,
        example: &NameContext,
        read: Option<&Status>,
    ) {
        ui.spacing_mut().item_spacing = Vec2::new(space::M, space::M);
        ui.spacing_mut().interact_size.y = size::FIELD;
        let palette = theme::palette(ui.ctx());
        let picking = self.exports.picking;
        let s = &mut self.exports.draft;
        let mut choose = false;
        section(ui, "Export Location");
        form_row(ui, "Export To", |ui| {
            crate::app::ui::widgets::named_menu(
                crate::app::ui::widgets::dropdown(ui, "export-to")
                    .width(300.)
                    .selected_text(destination_label(s.destination))
                    .show_ui(ui, |ui| {
                        for d in Destination::ALL {
                            ui.selectable_value(&mut s.destination, d, destination_label(d));
                        }
                    }),
                "Export To",
            );
        });
        let folder = s.base_folder(source, &Self::user_folders(s.destination));
        form_row(ui, "Folder", |ui| {
            choose = ui
                .add_enabled(!picking, egui::Button::new("Choose…"))
                .clicked();
            let text = folder
                .as_deref()
                .map_or("No folder chosen".into(), pretty_path);
            ui.add(
                egui::Label::new(egui::RichText::new(text).color(palette.tone(Tone::SECONDARY)))
                    .truncate(),
            );
        });
        form_row(ui, "", |ui| {
            ui.checkbox(&mut s.subfolder, "Put in Subfolder:");
            crate::app::ui::widgets::named(
                ui.add_enabled(
                    s.subfolder,
                    egui::TextEdit::singleline(&mut s.subfolder_name).desired_width(240.),
                ),
                "Subfolder",
            );
        });
        form_row(ui, "Existing Files", |ui| {
            crate::app::ui::widgets::named_menu(
                crate::app::ui::widgets::dropdown(ui, "export-existing")
                    .width(300.)
                    .selected_text(existing_label(s.existing))
                    .show_ui(ui, |ui| {
                        for e in Existing::ALL {
                            ui.selectable_value(&mut s.existing, e, existing_label(e));
                        }
                    }),
                "Existing Files",
            );
        });
        self.send_to(ui);

        let s = &mut self.exports.draft;
        section(ui, "File Naming");
        let naming = s.naming();
        let custom = s.custom_tokens().map(str::to_string);
        let mut edit_names = false;
        form_row(ui, "Rename To", |ui| {
            let combo = crate::app::ui::widgets::dropdown(ui, "export-naming").width(220.);
            match crate::app::export::naming::menu::combo(
                ui,
                combo,
                "Rename To",
                naming,
                custom.as_deref(),
                &self.exports.saved,
                false,
            ) {
                Some(Choice::Preset(n)) => s.choose_naming(n),
                Some(Choice::Tokens(tokens)) => s.choose_tokens(&tokens),
                Some(Choice::Edit) => edit_names = true,
                None => {}
            }
        });
        let template = s.name_template();
        form_row(ui, "Custom Text", |ui| {
            crate::app::ui::widgets::named(
                ui.add_enabled(
                    template.uses_text(),
                    egui::TextEdit::singleline(&mut s.custom_text).desired_width(220.),
                ),
                "Custom Text",
            );
        });
        form_row(ui, "Start Number", |ui| {
            crate::app::ui::widgets::named(
                ui.add_enabled(
                    template.uses_sequence(),
                    egui::DragValue::new(&mut s.start_number).range(0..=999_999),
                ),
                "Start Number",
            );
        });
        form_row(ui, "Example", |ui| {
            let (name, notes) = s.file_name_for(source, example);
            match read {
                Some(Status::Reading { .. }) => ui.label(
                    egui::RichText::new("Reading photo info…").color(palette.tone(Tone::SECONDARY)),
                ),
                _ => ui.label(egui::RichText::new(name).color(palette.tone(Tone::TEXT))),
            };
            if let Some(Status::Failed(why)) = read {
                ui.label(
                    egui::RichText::new(format!("Photo info could not be read: {why}"))
                        .size(text::LABEL)
                        .color(Color32::from_rgb(230, 170, 100)),
                );
            } else if !notes.is_empty() && !matches!(read, Some(Status::Reading { .. })) {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(notes.join(" · "))
                            .size(text::LABEL)
                            .color(palette.tone(Tone::MUTED)),
                    )
                    .truncate(),
                );
            }
        });
        if edit_names {
            let tokens = custom.as_deref().unwrap_or(naming.tokens()).to_string();
            let preset = Preset::of(naming, custom.as_deref(), &self.exports.saved);
            self.exports.name_editor = Some(super::NameEditor::new(&tokens, preset));
            return;
        }
        let s = &mut self.exports.draft;
        form_row(ui, "Extensions", |ui| {
            crate::app::ui::widgets::named_menu(
                crate::app::ui::widgets::dropdown(ui, "export-case")
                    .width(140.)
                    .selected_text(if s.uppercase {
                        "Uppercase"
                    } else {
                        "Lowercase"
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut s.uppercase, false, "Lowercase");
                        ui.selectable_value(&mut s.uppercase, true, "Uppercase");
                    }),
                "Extensions",
            );
        });

        section(ui, "File Settings");
        form_row(ui, "Image Format", |ui| {
            crate::app::ui::widgets::named_menu(
                crate::app::ui::widgets::dropdown(ui, "export-format")
                    .width(140.)
                    .selected_text(s.format.raster().name())
                    .show_ui(ui, |ui| {
                        for format in Format::ALL {
                            if ui
                                .selectable_label(s.format == format, format.raster().name())
                                .clicked()
                            {
                                s.choose_format(format);
                            }
                        }
                    }),
                "Image Format",
            );
        });
        // One row for either format, and a JPEG's size limit under it, as
        // Lightroom's: the limit picks the quality, so the slider is off with it.
        match s.format {
            Format::Jpeg => {
                form_row(ui, "Quality", |ui| {
                    ui.spacing_mut().slider_width = 220.;
                    crate::app::ui::widgets::named(
                        ui.add_enabled(!s.limit_size, egui::Slider::new(&mut s.quality, 1..=100)),
                        "Quality",
                    );
                });
                form_row(ui, "", |ui| {
                    ui.checkbox(&mut s.limit_size, "Limit File Size To:");
                    crate::app::ui::widgets::named(
                        ui.add_enabled(
                            s.limit_size,
                            egui::DragValue::new(&mut s.size_limit)
                                .range(1..=crate::export_settings::SIZE_LIMIT_MAX)
                                .suffix(" K"),
                        ),
                        "File Size Limit",
                    );
                });
            }
            Format::Tiff => form_row(ui, "Bit Depth", |ui| {
                let linear = s
                    .hdr
                    .is_some_and(|h| h.transfer == crate::color::hdr_output::HdrTransfer::Linear);
                let depth = if linear {
                    "32-bit float for HDR edits, 16 bits/component otherwise"
                } else {
                    "16 bits/component, uncompressed"
                };
                ui.label(egui::RichText::new(depth).color(palette.tone(Tone::TEXT)));
            }),
            Format::Png => form_row(ui, "Bit Depth", |ui| {
                ui.label(egui::RichText::new("8 bits/component").color(palette.tone(Tone::TEXT)));
            }),
            // Lossy at the quality, as JPEG is, or lossless; 8 bits/component, 16 for HDR.
            Format::Jxl => form_row(ui, "Quality", |ui| {
                ui.spacing_mut().slider_width = 160.;
                crate::app::ui::widgets::named(
                    ui.add_enabled(s.jxl_lossy, egui::Slider::new(&mut s.quality, 1..=100)),
                    "Quality",
                );
                let mut lossless = !s.jxl_lossy;
                if ui
                    .checkbox(&mut lossless, "Lossless")
                    .on_hover_text("8 bits/component, 16 for HDR; much larger files")
                    .changed()
                {
                    s.jxl_lossy = !lossless;
                }
            }),
        }
        form_row(ui, "Color Space", |ui| {
            let later = s.later_color_space().is_some();
            let shown = if later {
                "Not available in this version"
            } else {
                s.color_space.label()
            };
            crate::app::ui::widgets::named_menu(
                crate::app::ui::widgets::dropdown(ui, "export-color-space")
                    .width(220.)
                    .selected_text(shown)
                    .show_ui(ui, |ui| {
                        for space in OutputSpace::ALL {
                            let supported = s.format.supports(space);
                            let item = ui
                                .add_enabled(
                                    supported.is_ok(),
                                    egui::Button::selectable(
                                        !later && s.color_space == space,
                                        space.label(),
                                    ),
                                )
                                .on_disabled_hover_text(
                                    supported.err().map(|e| e.to_string()).unwrap_or_default(),
                                );
                            if item.clicked() {
                                s.choose_color_space(space);
                            }
                        }
                    }),
                "Color Space",
            );
        });
        if s.format.holds_hdr() {
            hdr_rows(ui, s);
        }
        if s.hdr.is_none_or(|h| h.gain_map) {
            sdr_rendition_row(ui, s, self.core.session.sdr_rendition);
        }
        // Why the choice can't be exported as it is: ProPhoto RGB in JPEG or PNG,
        // or a space from a later release.
        if let Err(e) = s.check_encoding() {
            form_row(ui, "", |ui| {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(e.to_string())
                            .size(text::LABEL)
                            .color(Color32::from_rgb(230, 170, 100)),
                    )
                    .wrap(),
                );
            });
        }

        section(ui, "Image Sizing");
        image_sizing_rows(ui, s, &palette);

        section(ui, "Output Sharpening");
        output_sharpening_rows(ui, s, &palette);

        section(ui, "Watermarking");
        let presets = self.exports.watermarks.clone();
        let marks = self.core.watermarks();
        let simple = crate::watermark::SIMPLE_COPYRIGHT;
        let mut edit = None;
        form_row(ui, "", |ui| {
            ui.checkbox(&mut s.watermark, "Watermark:");
            let label = if s.watermark_name == simple {
                SIMPLE_COPYRIGHT_LABEL.to_string()
            } else {
                s.watermark_name.clone()
            };
            ui.add_enabled_ui(s.watermark, |ui| {
                crate::app::ui::widgets::named_menu(
                    crate::app::ui::widgets::dropdown(ui, "export-watermark")
                        .width(260.)
                        .selected_text(label)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut s.watermark_name,
                                simple.to_string(),
                                SIMPLE_COPYRIGHT_LABEL,
                            );
                            for w in &presets {
                                ui.selectable_value(&mut s.watermark_name, w.name.clone(), &w.name);
                            }
                            ui.separator();
                            if ui.selectable_label(false, "Edit Watermarks…").clicked() {
                                edit = Some(
                                    presets
                                        .iter()
                                        .find(|w| w.name == s.watermark_name)
                                        .cloned()
                                        .unwrap_or_default(),
                                );
                            }
                        }),
                    "Watermark",
                );
            });
            // A preset whose image went missing is flagged here, and the
            // export would stop before rendering.
            let missing = s.watermark
                && presets
                    .iter()
                    .find(|w| w.name == s.watermark_name)
                    .is_some_and(|w| w.image_missing(&marks));
            if missing {
                ui.label(
                    egui::RichText::new("Watermark image not found")
                        .size(text::LABEL)
                        .color(Color32::from_rgb(230, 120, 100)),
                );
            }
        });
        if let Some(w) = edit {
            self.exports.watermark_editor = Some(super::watermark_editor::WatermarkEditor::new(
                w,
                self.watermarks(),
                ui.ctx(),
            ));
            return;
        }
        let s = &mut self.exports.draft;
        section(ui, "Metadata");
        form_row(ui, "Include", |ui| {
            crate::app::ui::widgets::named_menu(
                crate::app::ui::widgets::dropdown(ui, "export-include")
                    .width(260.)
                    .selected_text(s.include.label())
                    .show_ui(ui, |ui| {
                        for include in Include::ALL {
                            if include == Include::Custom {
                                ui.separator();
                            }
                            ui.selectable_value(&mut s.include, include, include.label());
                        }
                    }),
                "Include",
            );
        });
        // Five rows in every mode, so nothing below moves.
        if s.include == Include::Custom {
            form_row(ui, "", |ui| {
                ui.checkbox(&mut s.capture, "Camera and capture info (EXIF)");
            });
            form_row(ui, "", |ui| {
                ui.add_space(space::XXL);
                ui.add_enabled(
                    s.capture,
                    egui::Checkbox::new(&mut s.location, "Include location info"),
                );
            });
            form_row(ui, "", |ui| {
                ui.checkbox(&mut s.develop, "Develop settings (Camera Raw XMP)");
            });
            form_row(ui, "", |ui| {
                ui.checkbox(
                    &mut s.descriptive,
                    "Title, caption, creator, copyright, rating, label and keywords",
                );
            });
            form_row(ui, "", |ui| {
                ui.checkbox(&mut s.remove_person, "Remove Person Info")
                    .on_hover_text(
                        "Leaves out the people named in the photo: their keywords and face regions",
                    );
            });
        } else {
            let forced = s.include.removes_location();
            let mut remove = s.remove_location || forced;
            form_row(ui, "", |ui| {
                ui.add_enabled(
                    !forced,
                    egui::Checkbox::new(&mut remove, "Remove Location Info"),
                );
            });
            if !forced {
                s.remove_location = remove;
            }
            form_row(ui, "", |ui| {
                ui.checkbox(&mut s.remove_person, "Remove Person Info")
                    .on_hover_text(
                        "Leaves out the people named in the photo: their keywords and face regions",
                    );
            });
            for _ in 0..3 {
                form_row(ui, "", |_| {});
            }
        }
        section(ui, "Post-Processing");
        form_row(ui, "After Export", |ui| {
            crate::app::ui::widgets::named_menu(
                crate::app::ui::widgets::dropdown(ui, "export-after")
                    .width(220.)
                    .selected_text(s.after_export.label())
                    .show_ui(ui, |ui| {
                        for after in AfterExport::ALL {
                            ui.selectable_value(&mut s.after_export, after, after.label());
                        }
                    }),
                "After Export",
            );
        });
        ui.add_space(space::M);
        if choose {
            self.choose_export_folder();
        }
    }

    /// Send To and the chosen destination's options, where the files go
    /// besides the folder: only with an extension's export destination to
    /// offer, or one chosen.
    fn send_to(&mut self, ui: &mut egui::Ui) {
        let destinations = self.core.extensions.export_destinations();
        let s = &mut self.exports.draft;
        let before = s.send_to.clone();
        if !destinations.is_empty() || s.send_to.is_some() {
            send_to_row(ui, &mut s.send_to, &destinations);
        }
        let left = before.filter(|b| s.send_to.as_ref() != Some(b));
        let chosen = s.send_to.as_ref().and_then(|key| {
            destinations
                .into_iter()
                .find(|d| d.key == *key && d.unavailable.is_none())
        });
        // What was typed for the destination left keeps, as a field losing
        // focus would: its field is no longer drawn to lose it.
        if let Some(left) = left {
            self.take_send_to_drafts(&left, true);
        }
        if let Some(destination) = chosen {
            self.send_to_options(ui, &destination);
        }
    }

    /// The chosen export destination's options, under Send To, drawn as its
    /// extension's settings are; a value changed is kept in the draft by
    /// destination, and left out once it is the option's default again.
    pub(super) fn send_to_options(
        &mut self,
        ui: &mut egui::Ui,
        destination: &crate::app::extensions::Destination,
    ) {
        let key = &destination.key;
        let values = crate::app::extensions::option_values(
            &destination.options,
            self.exports.draft.send_to_options.get(key),
        );
        for option in &destination.options {
            if !crate::app::extensions::setting_shown(&destination.options, &values, option) {
                continue;
            }
            let value = values.get(&option.id).cloned().unwrap_or_default();
            let label = option.name.clone().unwrap_or_else(|| option.id.clone());
            let mut set = None;
            // By its destination: another's options would share a field's Undo.
            ui.push_id((key, &option.id), |ui| {
                form_row(ui, &label, |ui| {
                    set = self.setting_control(ui, FormOf::Export, key, option, &value);
                });
            });
            if let Some(help) = &option.help {
                form_row(ui, "", |ui| crate::app::extensions::setting_help(ui, help));
            }
            if let Some(value) = set {
                self.exports.option_form.forget_draft(key, &option.id);
                choose_option(&mut self.exports.draft, key, option, value);
            }
        }
    }

    /// The text being typed into the chosen destination's options, taken
    /// into the draft before it exports, as a field losing focus would; or
    /// dropped when the dialog is cancelled.
    pub(super) fn take_send_to_drafts(&mut self, key: &str, keep: bool) {
        let drafts = self.exports.option_form.take_drafts(key);
        if !keep {
            return;
        }
        let Some(destination) = self
            .core
            .extensions
            .export_destinations()
            .into_iter()
            .find(|d| d.key == key)
        else {
            return;
        };
        for (id, text) in drafts {
            if let Some(option) = destination.options.iter().find(|o| o.id == id) {
                choose_option(&mut self.exports.draft, key, option, text.into());
            }
        }
    }

    /// Opens the host folder chooser for the export destination.
    pub(in crate::app) fn choose_export_folder(&mut self) {
        if self.exports.picking {
            return;
        }
        self.exports.picking = true;
        self.request_file_dialog(
            HostRequest::PickFolder {
                title: None,
                directory: None,
            },
            DialogPurpose::ExportFolder,
        );
    }

    /// Applies the host folder chooser result for the export destination.
    pub(in crate::app) fn finish_export_folder_pick(&mut self, folder: Option<PathBuf>) {
        self.exports.picking = false;
        if self.exports.dialog
            && let Some(folder) = folder
        {
            self.exports.draft.folder = Some(folder);
            self.exports.draft.destination = Destination::Folder;
        }
    }

    /// Ask's question for a batch, once for all its files that exist, in
    /// Lightroom's words; the answer applies to every one of them.
    fn conflict_window(&mut self, ctx: &egui::Context) {
        let Some(pending) = &self.exports.pending else {
            return;
        };
        if let Some(preflight) = &pending.filter_preflight {
            let shown = 6;
            let mut lines: Vec<String> = preflight
                .issues
                .iter()
                .take(shown)
                .map(|m| format!("• {m}"))
                .collect();
            if preflight.issues.len() > shown {
                lines.push(format!("• and {} more", preflight.issues.len() - shown));
            }
            let photos_word = if preflight.affected_photos == 1 {
                "1 photo uses"
            } else {
                "photos use"
            };
            let intro = if preflight.affected_photos == 1 {
                format!("{photos_word} extension filters that can't be applied:")
            } else {
                format!(
                    "{} {photos_word} extension filters that can't be applied:",
                    preflight.affected_photos
                )
            };
            let mut detail = format!("{intro}\n\n{}", lines.join("\n"));
            if !preflight.missing_extensions.is_empty() {
                detail.push_str(&format!(
                    "\n\nMissing extensions: {}",
                    preflight.missing_extensions.join(", ")
                ));
            }
            detail.push_str("\n\nAffected photos will export without those effects.");
            let Some(proceed) = confirm_modal(
                ctx,
                "export-filter-preflight",
                "Some extension filters won't be included.",
                &detail,
                false,
                &[("Cancel", false), ("Export Without Filters", true)],
                false,
            ) else {
                return;
            };
            self.resolve_filter_preflight(proceed);
            return;
        }
        let shown = 12;
        let mut files: Vec<String> = pending
            .conflicts
            .iter()
            .take(shown)
            .map(|p| pretty_path(p))
            .collect();
        if pending.conflicts.len() > shown {
            files.push(format!("and {} more", pending.conflicts.len() - shown));
        }
        let detail = format!(
            "{}\n\nDo you wish to overwrite the existing files, skip the existing files, or rename the exported files to avoid collision?",
            files.join("\n")
        );
        let Some(choice) = confirm_modal(
            ctx,
            "export-conflict",
            "The following files already exist.",
            &detail,
            false,
            &[
                ("Cancel", None),
                ("Skip", Some(Existing::Skip)),
                ("Use Unique Names", Some(Existing::Unique)),
                ("Overwrite", Some(Existing::Overwrite)),
            ],
            None,
        ) else {
            return;
        };
        let Some(pending) = self.exports.pending.take() else {
            return;
        };
        match choice {
            Some(answer) => self.plan_export(pending, Some(answer)),
            None => self.core.messages.note("Export cancelled"),
        }
    }
}

/// Send To: Nowhere, or an export destination of an enabled extension. One
/// that can't take the files now is listed, disabled, with why; chosen, it
/// is named with why under it, and the export runs without it.
pub(super) fn send_to_row(
    ui: &mut egui::Ui,
    send_to: &mut Option<String>,
    destinations: &[crate::app::extensions::Destination],
) {
    const NOWHERE: &str = "Nowhere";
    let chosen = send_to
        .as_ref()
        .map(|key| destinations.iter().find(|d| d.key == *key).ok_or(key));
    let (shown, why) = match chosen {
        None => (NOWHERE.to_string(), None),
        Some(Ok(d)) => (d.name.clone(), d.unavailable.clone()),
        Some(Err(key)) => (
            key.clone(),
            Some("its extension isn't installed, is disabled or no longer offers it".to_string()),
        ),
    };
    form_row(ui, "Send To", |ui| {
        crate::app::ui::widgets::named_menu(
            crate::app::ui::widgets::dropdown(ui, "export-send-to")
                .width(300.)
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    ui.selectable_value(send_to, None, NOWHERE);
                    for d in destinations {
                        let item = ui
                            .add_enabled(
                                d.unavailable.is_none(),
                                egui::Button::selectable(send_to.as_ref() == Some(&d.key), &d.name),
                            )
                            .on_disabled_hover_text(d.unavailable.clone().unwrap_or_default());
                        if item.clicked() {
                            *send_to = Some(d.key.clone());
                        }
                    }
                }),
            "Send To",
        );
    });
    // On a row of its own: beside the menu it is cut off.
    if let Some(why) = why {
        form_row(ui, "", |ui| {
            let why = egui::RichText::new(format!("Not sent: {why}"))
                .size(text::SMALL)
                .color(theme::palette(ui.ctx()).tone(Tone::SECONDARY));
            ui.add(egui::Label::new(why).wrap());
        });
    }
}

/// Keeps `value` as option `option`'s of destination `key` in `settings`,
/// or forgets it when it is the default, so the settings hold only what was
/// changed.
pub(super) fn choose_option(
    settings: &mut crate::export_settings::ExportSettings,
    key: &str,
    option: &rawmakase_extensions::protocol::manifest::Setting,
    value: serde_json::Value,
) {
    let chosen = settings.send_to_options.entry(key.to_string()).or_default();
    if crate::app::extensions::same_value(&value, &option.default) {
        chosen.remove(&option.id);
    } else {
        chosen.insert(option.id.clone(), value);
    }
    if chosen.is_empty() {
        settings.send_to_options.remove(key);
    }
}

/// A Lightroom section band.
pub(super) fn section(ui: &mut egui::Ui, title: &str) {
    let palette = theme::palette(ui.ctx());
    ui.add_space(space::S);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.), Sense::hover());
    ui.painter()
        .rect_filled(rect, radius::CONTROL, palette.tone(Tone::RAISED));
    ui.painter().text(
        rect.left_center() + Vec2::new(12., 0.),
        egui::Align2::LEFT_CENTER,
        title,
        egui::FontId::proportional(text::BODY),
        palette.tone(Tone::STRONG),
    );
}

/// HDR export: off (SDR, in the color space above), or the edit's HDR master, as HDR
/// pixels in a gamut and transfer (TIFF, JPEG XL) or as a gain map over the SDR
/// rendition (JPEG, JPEG XL). Edits with HDR off are refused when exported
/// (`export::job::prepare`), so the choice is the user's to make per export.
fn hdr_rows(ui: &mut egui::Ui, s: &mut crate::export_settings::ExportSettings) {
    use crate::color::hdr_output::{HdrGamut, HdrOutput, HdrTransfer};
    // A JPEG holds a gain map over its sRGB base, TIFF and JPEG XL HDR pixels.
    let jpeg = s.format == Format::Jpeg;
    form_row(ui, "HDR", |ui| {
        let mut on = s.hdr.is_some();
        let (label, tip) = if jpeg {
            (
                "Export HDR edits with a gain map",
                "Writes the SDR rendition with an ISO 21496-1 gain map to the HDR master: \
                 HDR displays show the master, others the SDR rendition. \
                 A watermark is drawn in both.",
            )
        } else {
            (
                "Export HDR edits in HDR",
                "Writes the HDR master of edits with High Dynamic Range on. \
                 Graphics white is 203 cd/m², and a watermark's white is graphics white.",
            )
        };
        if ui.checkbox(&mut on, label).on_hover_text(tip).changed() {
            s.choose_hdr(on.then(|| {
                if jpeg {
                    HdrOutput {
                        gamut: HdrGamut::Rec709,
                        gain_map: true,
                        ..Default::default()
                    }
                } else {
                    HdrOutput::default()
                }
            }));
        }
    });
    let Some(mut output) = s.hdr else {
        return;
    };
    if jpeg {
        // The gain map's base is sRGB; nothing else to choose.
        if !output.gain_map || output.gamut != HdrGamut::Rec709 {
            output.gain_map = true;
            output.gamut = HdrGamut::Rec709;
            s.choose_hdr(Some(output));
        }
        return;
    }
    if s.format == Format::Jxl {
        form_row(ui, "", |ui| {
            ui.checkbox(&mut output.gain_map, "As a gain map over the SDR rendition")
                .on_hover_text(
                    "An SDR JPEG XL that HDR displays show as the HDR master (ISO 21496-1), \
                     in place of HDR pixels",
                );
        });
    } else {
        output.gain_map = false;
    }
    if output.gain_map {
        output.gamut = HdrGamut::Rec709;
        if s.hdr != Some(output) {
            s.choose_hdr(Some(output));
        }
        return;
    }
    form_row(ui, "HDR Gamut", |ui| {
        crate::app::ui::widgets::named_menu(
            crate::app::ui::widgets::dropdown(ui, "export-hdr-gamut")
                .width(220.)
                .selected_text(output.gamut.label())
                .show_ui(ui, |ui| {
                    for gamut in HdrGamut::ALL {
                        ui.selectable_value(&mut output.gamut, gamut, gamut.label());
                    }
                }),
            "HDR Gamut",
        );
    });
    form_row(ui, "HDR Encoding", |ui| {
        crate::app::ui::widgets::named_menu(
            crate::app::ui::widgets::dropdown(ui, "export-hdr-transfer")
                .width(220.)
                .selected_text(output.transfer.label())
                .show_ui(ui, |ui| {
                    for transfer in HdrTransfer::ALL {
                        ui.selectable_value(&mut output.transfer, transfer, transfer.label());
                    }
                }),
            "HDR Encoding",
        );
    });
    if s.hdr != Some(output) {
        s.choose_hdr(Some(output));
    }
}

/// HDR-to-SDR rendition override for plain SDR exports and gain-map bases: follow the
/// application preference (`None`), or explicitly choose HDR-off or Camera Raw.
fn sdr_rendition_row(
    ui: &mut egui::Ui,
    s: &mut crate::export_settings::ExportSettings,
    preference: crate::model::hdr::SdrRenditionMode,
) {
    use crate::model::hdr::SdrRenditionMode;
    let later = s.later_sdr_rendition().is_some();
    let pref_label = format!("Use Preference ({})", preference.label());
    let shown = if later {
        "Not available in this version".to_string()
    } else {
        match s.sdr_rendition {
            None => pref_label.clone(),
            Some(mode) => mode.label().to_string(),
        }
    };
    form_row(ui, "SDR Rendition", |ui| {
        crate::app::ui::widgets::named_menu(
            crate::app::ui::widgets::dropdown(ui, "export-sdr-rendition")
                .width(220.)
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(!later && s.sdr_rendition.is_none(), &pref_label)
                        .clicked()
                    {
                        s.choose_sdr_rendition(None);
                    }
                    for mode in SdrRenditionMode::ALL {
                        if ui
                            .selectable_label(!later && s.sdr_rendition == Some(mode), mode.label())
                            .clicked()
                        {
                            s.choose_sdr_rendition(Some(mode));
                        }
                    }
                }),
            "SDR Rendition",
        )
        .response
        .on_hover_text(
            "How edits with High Dynamic Range on render in plain SDR exports and gain-map bases. \
             Camera Raw applies Lightroom Classic's local tone map; HDR-off renders with HDR switched off.",
        );
    });
}

/// Image Sizing: Resize to Fit's mode, the size it takes in its unit, and the
/// Resolution that turns inches and centimetres into pixels.
fn image_sizing_rows(
    ui: &mut egui::Ui,
    s: &mut crate::export_settings::ExportSettings,
    palette: &theme::Palette,
) {
    use crate::app::ui::widgets::{dropdown, named, named_menu};
    use crate::export_settings::{
        FitMode, MAX_EDGE, MEGAPIXELS_MAX, MEGAPIXELS_MIN, PERCENT_MAX, PERCENT_MIN,
        ResolutionUnit, SizeUnit,
    };
    let before = s.fit;
    let later = s.later_fit.is_later();
    let muted = |ui: &mut egui::Ui, text: &str| {
        ui.label(
            egui::RichText::new(text)
                .size(text::LABEL)
                .color(palette.tone(Tone::MUTED)),
        );
    };
    form_row(ui, "", |ui| {
        ui.checkbox(&mut s.resize, "Resize to Fit:");
        ui.add_enabled_ui(s.resize, |ui| {
            let shown = if later {
                "Not available in this version"
            } else {
                s.fit.mode.label()
            };
            named_menu(
                dropdown(ui, "export-fit-mode")
                    .width(150.)
                    .selected_text(shown)
                    .show_ui(ui, |ui| {
                        for mode in FitMode::ALL {
                            if ui
                                .add(egui::Button::selectable(
                                    !later && s.fit.mode == mode,
                                    mode.label(),
                                ))
                                .clicked()
                            {
                                s.fit.mode = mode;
                                s.clear_later_fit();
                            }
                        }
                    }),
                "Resize to Fit",
            );
        });
    });
    let ppi = s.ppi;
    form_row(ui, "", |ui| {
        ui.add_enabled_ui(s.resize && !later, |ui| {
            let fit = &mut s.fit;
            let unit = fit.unit;
            fn add_length(
                ui: &mut egui::Ui,
                value: &mut f64,
                unit: SizeUnit,
                ppi: u32,
                name: &str,
            ) {
                let mut draft = *value;
                let min = 1.0 / unit.pixels_per(ppi);
                let max = f64::from(MAX_EDGE) / unit.pixels_per(ppi);
                // Not clamped as drawn: a size that a higher Resolution takes past
                // the limit stays as typed, and the row below says why it can't export.
                let drag = egui::DragValue::new(&mut draft).clamp_existing_to_range(false);
                let decimals = if unit == SizeUnit::Pixels {
                    0
                } else if *value < 0.05 {
                    // Show extra precision for tiny print lengths (down to 1 px at
                    // 10,000 ppi) without cluttering ordinary print sizes.
                    4
                } else {
                    2
                };
                let drag = if unit == SizeUnit::Pixels {
                    drag.range(1.0..=max).speed(1.).fixed_decimals(0)
                } else {
                    drag.range(min..=max).speed(0.05).max_decimals(decimals)
                };
                let response = named(ui.add(drag), name);
                let edited_id = response.id.with("length-edited");
                if response.gained_focus() {
                    ui.data_mut(|d| d.insert_temp(edited_id, false));
                }
                let has_text_event = ui.input(|i| {
                    i.events.iter().any(|e| {
                        matches!(
                            e,
                            egui::Event::Text(_) | egui::Event::Paste(_) | egui::Event::Cut
                        )
                    })
                });
                if response.has_focus() && has_text_event {
                    ui.data_mut(|d| d.insert_temp(edited_id, true));
                }
                // Leaving a focused DragValue without editing re-parses the rounded
                // display text; ignore a blur whose parsed value matches the
                // unchanged rounded display unless text was edited during this focus
                // session (including same-frame Enter submission, which surrenders
                // focus without transferring it).
                let formatted_value = format!("{:.decimals$}", *value)
                    .parse::<f64>()
                    .unwrap_or(*value)
                    .clamp(min, max);
                let same_frame_text_submit = response.lost_focus()
                    && ui.memory(|m| m.focused().is_none())
                    && ui.input(|i| !i.pointer.any_pressed())
                    && has_text_event;
                let edited = ui.data(|d| d.get_temp::<bool>(edited_id).unwrap_or(false))
                    || same_frame_text_submit;
                let unchanged_blur =
                    response.lost_focus() && !edited && (draft - formatted_value).abs() <= 1e-12;
                if response.dragged() || (response.changed() && !unchanged_blur) {
                    *value = draft;
                }
                if response.lost_focus() {
                    ui.data_mut(|d| d.remove::<bool>(edited_id));
                }
            }
            let tone = palette.tone(if s.resize {
                Tone::SECONDARY
            } else {
                Tone::MUTED
            });
            let small = |ui: &mut egui::Ui, text: &str| {
                ui.label(egui::RichText::new(text).size(text::LABEL).color(tone));
            };
            match fit.mode {
                FitMode::WidthHeight | FitMode::Dimensions => {
                    small(ui, "W");
                    add_length(ui, &mut fit.width, unit, ppi, "Width");
                    ui.add_space(space::S);
                    small(ui, "H");
                    add_length(ui, &mut fit.height, unit, ppi, "Height");
                }
                FitMode::LongEdge => {
                    add_length(ui, &mut fit.long_edge, unit, ppi, "Long Edge");
                }
                FitMode::ShortEdge => {
                    add_length(ui, &mut fit.short_edge, unit, ppi, "Short Edge");
                }
                FitMode::Megapixels => {
                    named(
                        ui.add(
                            egui::DragValue::new(&mut fit.megapixels)
                                .range(MEGAPIXELS_MIN..=MEGAPIXELS_MAX)
                                .clamp_existing_to_range(false)
                                .speed(0.1)
                                .max_decimals(2)
                                .suffix(" megapixels"),
                        ),
                        "Megapixels",
                    );
                }
                FitMode::Percentage => {
                    named(
                        ui.add(
                            egui::DragValue::new(&mut fit.percent)
                                .range(PERCENT_MIN..=PERCENT_MAX)
                                .clamp_existing_to_range(false)
                                .speed(1.)
                                .fixed_decimals(0)
                                .suffix(" %"),
                        ),
                        "Percentage",
                    );
                }
            }
            if fit.mode.uses_unit() {
                named_menu(
                    dropdown(ui, "export-fit-unit")
                        .width(90.)
                        .selected_text(unit.label())
                        .show_ui(ui, |ui| {
                            for u in SizeUnit::ALL {
                                if ui.selectable_label(unit == u, u.label()).clicked() {
                                    fit.set_unit(u, ppi);
                                }
                            }
                        }),
                    "Size Unit",
                );
            }
        });
    });
    if s.resize {
        match s.check_size() {
            Err(e) => form_row(ui, "", |ui| {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(e.to_string())
                            .size(text::LABEL)
                            .color(Color32::from_rgb(230, 170, 100)),
                    )
                    .wrap(),
                );
            }),
            Ok(()) => form_row(ui, "", |ui| {
                muted(
                    ui,
                    "Never enlarged: a photo smaller than this is exported at its own size.",
                );
            }),
        }
    }
    form_row(ui, "Resolution", |ui| {
        let unit = s.resolution_unit;
        // The exact value, rounded only as shown, and never clamped as drawn: only
        // an edit writes pixels per inch back, so showing it per cm never changes it.
        let mut value = unit.from_ppi(s.ppi);
        let decimals = match unit {
            ResolutionUnit::PerInch => 0,
            ResolutionUnit::PerCentimeter => 1,
        };
        if named(
            ui.add(
                egui::DragValue::new(&mut value)
                    .range(unit.from_ppi(1)..=unit.from_ppi(10_000))
                    .clamp_existing_to_range(false)
                    .speed(1.)
                    .max_decimals(decimals),
            ),
            "Resolution",
        )
        .changed()
        {
            s.ppi = unit.to_ppi(value);
        }
        named_menu(
            dropdown(ui, "export-resolution-unit")
                .width(140.)
                .selected_text(unit.label())
                .show_ui(ui, |ui| {
                    for u in ResolutionUnit::ALL {
                        ui.selectable_value(&mut s.resolution_unit, u, u.label());
                    }
                }),
            "Resolution Unit",
        );
    });
    if s.fit != before {
        s.clear_later_fit();
    }
}

fn output_sharpening_rows(
    ui: &mut egui::Ui,
    s: &mut crate::export_settings::ExportSettings,
    palette: &theme::Palette,
) {
    use crate::export_settings::{
        CUSTOM_AMOUNT_MAX, CUSTOM_AMOUNT_MIN, CUSTOM_RADIUS_MAX, CUSTOM_RADIUS_MIN,
        CUSTOM_THRESHOLD_MAX, CUSTOM_THRESHOLD_MIN, SharpenAmount, SharpenMedia,
    };

    if s.hdr.is_some() {
        form_row(ui, "", |ui| {
            let mut off = false;
            ui.add_enabled(false, egui::Checkbox::new(&mut off, "Sharpen For:"));
            ui.label(
                egui::RichText::new("Not applied to HDR exports yet")
                    .size(text::LABEL)
                    .color(palette.tone(Tone::MUTED)),
            );
        });
        return;
    }

    let before = s.output_sharpening;
    let enabled = s.output_sharpening.enabled;
    let media = s.output_sharpening.media;

    form_row(ui, "", |ui| {
        ui.checkbox(&mut s.output_sharpening.enabled, "Sharpen For:");
        ui.add_enabled_ui(s.output_sharpening.enabled, |ui| {
            crate::app::ui::widgets::named_menu(
                crate::app::ui::widgets::dropdown(ui, "export-sharpen-media")
                    .width(124.)
                    .selected_text(s.output_sharpening.media.label())
                    .show_ui(ui, |ui| {
                        for m in SharpenMedia::ALL {
                            ui.selectable_value(&mut s.output_sharpening.media, m, m.label());
                        }
                    }),
                "Sharpen For",
            );
            if s.output_sharpening.media != SharpenMedia::Custom {
                ui.add_space(space::S);
                ui.label(
                    egui::RichText::new("Amount")
                        .size(text::LABEL)
                        .color(palette.tone(if s.output_sharpening.enabled {
                            Tone::SECONDARY
                        } else {
                            Tone::MUTED
                        })),
                );
                crate::app::ui::widgets::named_menu(
                    crate::app::ui::widgets::dropdown(ui, "export-sharpen-amount")
                        .width(96.)
                        .selected_text(s.output_sharpening.amount.label())
                        .show_ui(ui, |ui| {
                            for a in SharpenAmount::ALL {
                                ui.selectable_value(&mut s.output_sharpening.amount, a, a.label());
                            }
                        }),
                    "Sharpening Amount",
                );
            }
        });
    });

    if enabled && media == SharpenMedia::Custom {
        form_row(ui, "", |ui| {
            ui.label(
                egui::RichText::new("Amount")
                    .size(text::LABEL)
                    .color(palette.tone(Tone::SECONDARY)),
            );
            crate::app::ui::widgets::named(
                ui.add(
                    egui::DragValue::new(&mut s.output_sharpening.custom_amount)
                        .range(CUSTOM_AMOUNT_MIN..=CUSTOM_AMOUNT_MAX)
                        .speed(1.0)
                        .fixed_decimals(0),
                ),
                "Custom Sharpening Amount",
            );
            ui.add_space(space::M);
            ui.label(
                egui::RichText::new("Radius")
                    .size(text::LABEL)
                    .color(palette.tone(Tone::SECONDARY)),
            );
            crate::app::ui::widgets::named(
                ui.add(
                    egui::DragValue::new(&mut s.output_sharpening.custom_radius)
                        .range(CUSTOM_RADIUS_MIN..=CUSTOM_RADIUS_MAX)
                        .speed(0.05)
                        .fixed_decimals(1)
                        .suffix(" px"),
                ),
                "Custom Sharpening Radius",
            );
            ui.add_space(space::M);
            ui.label(
                egui::RichText::new("Threshold")
                    .size(text::LABEL)
                    .color(palette.tone(Tone::SECONDARY)),
            );
            crate::app::ui::widgets::named(
                ui.add(
                    egui::DragValue::new(&mut s.output_sharpening.custom_threshold)
                        .range(CUSTOM_THRESHOLD_MIN..=CUSTOM_THRESHOLD_MAX)
                        .speed(0.1)
                        .fixed_decimals(1),
                ),
                "Custom Sharpening Threshold",
            );
        });
    } else if enabled && media.uses_ppi() {
        form_row(ui, "", |ui| {
            ui.label(
                egui::RichText::new(format!("Radius scales with Resolution ({} ppi)", s.ppi))
                    .size(text::LABEL)
                    .color(palette.tone(Tone::MUTED)),
            );
        });
    }

    if s.output_sharpening != before {
        s.clear_later_output_sharpening();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export_settings::{ExportSettings, Fit, FitMode, SizeUnit};

    #[test]
    fn print_length_field_preserves_small_value_on_unmodified_focus_loss() {
        let ctx = egui::Context::default();
        let palette = theme::palette(&ctx);
        let mut s = ExportSettings {
            resize: true,
            ppi: 300,
            fit: Fit::long_edge(1),
            ..ExportSettings::default()
        };
        s.fit.mode = FitMode::LongEdge;
        s.fit.set_unit(SizeUnit::Inches, 300);
        let original = s.fit.long_edge;

        let mut field_rect = egui::Rect::NOTHING;
        let run = |ctx: &egui::Context,
                   s: &mut ExportSettings,
                   input: egui::RawInput,
                   rect: &mut egui::Rect| {
            let mut out = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    image_sizing_rows(ui, s, &palette);
                });
            });
            out.textures_delta.clear();
            // Locate the Long Edge DragValue via its AccessKit node label if not yet found.
            if *rect == egui::Rect::NOTHING {
                ctx.enable_accesskit();
                let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        image_sizing_rows(ui, s, &palette);
                    });
                });
                out.textures_delta.clear();
                if let Some(update) = out.platform_output.accesskit_update {
                    for (_, node) in update.nodes {
                        if node.label() == Some("Long Edge")
                            && let Some(b) = node.bounds()
                        {
                            *rect = egui::Rect::from_min_max(
                                egui::pos2(b.x0 as f32, b.y0 as f32),
                                egui::pos2(b.x1 as f32, b.y1 as f32),
                            );
                        }
                    }
                }
            }
        };

        run(&ctx, &mut s, egui::RawInput::default(), &mut field_rect);
        assert_ne!(field_rect, egui::Rect::NOTHING, "Long Edge field not found");

        // Click into the field to focus it in text-edit mode.
        let click_at = |pos: egui::Pos2| egui::RawInput {
            events: vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        };
        run(&ctx, &mut s, click_at(field_rect.center()), &mut field_rect);
        // Click outside without typing to blur the field.
        run(
            &ctx,
            &mut s,
            click_at(egui::pos2(
                field_rect.right() + 200.,
                field_rect.bottom() + 200.,
            )),
            &mut field_rect,
        );
        assert_eq!(
            s.fit.long_edge, original,
            "leaving a print length field without editing must keep 1/300 in intact"
        );
        assert_eq!(s.fit.long_edge_pixels(300), 1);

        // Now focus, type a new length, and press Enter: the edit must commit.
        run(&ctx, &mut s, click_at(field_rect.center()), &mut field_rect);
        let type_and_enter = egui::RawInput {
            events: vec![
                egui::Event::Text("2.5".into()),
                egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        };
        run(&ctx, &mut s, type_and_enter, &mut field_rect);
        assert!(
            (s.fit.long_edge - 2.5).abs() < 1e-9,
            "got {}",
            s.fit.long_edge
        );
    }

    #[test]
    fn print_length_field_ignores_text_delivered_with_tab_blur() {
        let ctx = egui::Context::default();
        let palette = theme::palette(&ctx);
        let mut s = ExportSettings {
            resize: true,
            ppi: 300,
            fit: Fit {
                mode: FitMode::WidthHeight,
                unit: SizeUnit::Inches,
                width: 1.2345,
                height: 2.0,
                ..Fit::default()
            },
            ..ExportSettings::default()
        };

        let mut width_rect = egui::Rect::NOTHING;
        let run = |ctx: &egui::Context,
                   s: &mut ExportSettings,
                   input: egui::RawInput,
                   rect: &mut egui::Rect| {
            let mut out = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    image_sizing_rows(ui, s, &palette);
                });
            });
            out.textures_delta.clear();
            if *rect == egui::Rect::NOTHING {
                ctx.enable_accesskit();
                let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        image_sizing_rows(ui, s, &palette);
                    });
                });
                out.textures_delta.clear();
                if let Some(update) = out.platform_output.accesskit_update {
                    for (_, node) in update.nodes {
                        if node.label() == Some("Width")
                            && let Some(b) = node.bounds()
                        {
                            *rect = egui::Rect::from_min_max(
                                egui::pos2(b.x0 as f32, b.y0 as f32),
                                egui::pos2(b.x1 as f32, b.y1 as f32),
                            );
                        }
                    }
                }
            }
        };

        run(&ctx, &mut s, egui::RawInput::default(), &mut width_rect);
        assert_ne!(width_rect, egui::Rect::NOTHING, "Width field not found");

        // Focus Width without editing.
        let pos = width_rect.center();
        run(
            &ctx,
            &mut s,
            egui::RawInput {
                events: vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            &mut width_rect,
        );

        // Deliver Tab and text for the next field in the same frame: Width must stay 1.2345.
        run(
            &ctx,
            &mut s,
            egui::RawInput {
                events: vec![
                    egui::Event::Key {
                        key: egui::Key::Tab,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                    egui::Event::Text("5".into()),
                ],
                ..Default::default()
            },
            &mut width_rect,
        );
        assert_eq!(
            s.fit.width, 1.2345,
            "Tab+Text in one frame must not commit Width's rounded display value"
        );

        // Refocus Width, type a new value, and Tab out in the next frame: must commit.
        run(
            &ctx,
            &mut s,
            egui::RawInput {
                events: vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            &mut width_rect,
        );
        run(
            &ctx,
            &mut s,
            egui::RawInput {
                events: vec![egui::Event::Text("3.5".into())],
                ..Default::default()
            },
            &mut width_rect,
        );
        run(
            &ctx,
            &mut s,
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key: egui::Key::Tab,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            &mut width_rect,
        );
        assert!((s.fit.width - 3.5).abs() < 1e-9, "got {}", s.fit.width);

        // Explicitly typing the rounded display value ("1.23") over 1.2345 and
        // pressing Enter in the same frame must commit 1.23.
        s.fit.width = 1.2345;
        run(&ctx, &mut s, egui::RawInput::default(), &mut width_rect);
        run(
            &ctx,
            &mut s,
            egui::RawInput {
                events: vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            &mut width_rect,
        );
        run(
            &ctx,
            &mut s,
            egui::RawInput {
                events: vec![
                    egui::Event::Text("1.23".into()),
                    egui::Event::Key {
                        key: egui::Key::Enter,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            &mut width_rect,
        );
        assert!(
            (s.fit.width - 1.23).abs() < 1e-9,
            "explicit edit matching rounded display must commit, got {}",
            s.fit.width
        );

        // Typing the rounded display value ("1.23") over 1.2345 on one frame and
        // tabbing out on a later frame must also commit 1.23.
        s.fit.width = 1.2345;
        run(&ctx, &mut s, egui::RawInput::default(), &mut width_rect);
        run(
            &ctx,
            &mut s,
            egui::RawInput {
                events: vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            &mut width_rect,
        );
        run(
            &ctx,
            &mut s,
            egui::RawInput {
                events: vec![egui::Event::Text("1.23".into())],
                ..Default::default()
            },
            &mut width_rect,
        );
        run(
            &ctx,
            &mut s,
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key: egui::Key::Tab,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            &mut width_rect,
        );
        assert!(
            (s.fit.width - 1.23).abs() < 1e-9,
            "separate-frame rounded edit followed by Tab must commit, got {}",
            s.fit.width
        );
    }
}
