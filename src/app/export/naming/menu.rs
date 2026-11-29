//! The naming templates a dialog offers (Export's Rename To, Rename
//! Photos' File Naming): Lightroom's presets, RAWmakase's own templates, the
//! user's saved ones, the template made in the editor, and Edit… to make
//! one.
use super::presets::{Library, Preset};
use crate::export_settings::{BUILTIN, IMPORT_BUILTIN, Naming};
use eframe::egui;

/// What was picked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) enum Choice {
    Preset(Naming),
    /// A template in Lightroom's form.
    Tokens(String),
    Edit,
}

/// The menu in `combo`, for `naming`, or for `custom` (Lightroom's form)
/// when a template names files in its place: what was picked, if anything.
/// The caller gives the combo box its id, width and look, and its `name` for
/// screen readers. Import Photos' (`import`) offers Lightroom's Shoot Name
/// templates too.
pub(in crate::app) fn combo(
    ui: &mut egui::Ui,
    combo: egui::ComboBox,
    name: &str,
    naming: Naming,
    custom: Option<&str>,
    library: &Library,
    import: bool,
) -> Option<Choice> {
    let ui_language = crate::app::ui::i18n::language(ui.ctx());

    let current = Preset::of(naming, custom, library);
    let mut picked = None;
    crate::app::ui::widgets::named_menu(
        combo
            .selected_text(current.localized_label(ui_language))
            .show_ui(ui, |ui| {
                for n in Naming::ALL {
                    if ui
                        .selectable_label(current == Preset::Naming(n), ui_language.text(n.label()))
                        .clicked()
                    {
                        picked = Some(Choice::Preset(n));
                    }
                }
                if import {
                    for b in &IMPORT_BUILTIN {
                        if ui
                            .selectable_label(
                                current == Preset::Builtin(b),
                                ui_language.text(b.name),
                            )
                            .clicked()
                        {
                            picked = Some(Choice::Tokens(b.tokens.into()));
                        }
                    }
                }
                ui.separator();
                for b in &BUILTIN {
                    if ui
                        .selectable_label(current == Preset::Builtin(b), ui_language.text(b.name))
                        .clicked()
                    {
                        picked = Some(Choice::Tokens(b.tokens.into()));
                    }
                }
                let saved = library.list();
                if !saved.is_empty() {
                    ui.separator();
                    for t in saved {
                        let on = current == Preset::Saved(t.name.clone());
                        if ui.selectable_label(on, &t.name).clicked() {
                            picked = Some(Choice::Tokens(t.tokens));
                        }
                    }
                }
                if current == Preset::Custom {
                    let _ = ui.selectable_label(true, ui_language.text("Custom Settings"));
                }
                ui.separator();
                if ui
                    .selectable_label(false, ui_language.text("Edit…"))
                    .clicked()
                {
                    picked = Some(Choice::Edit);
                }
            }),
        name,
    );
    picked
}
