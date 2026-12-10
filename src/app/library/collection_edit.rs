//! Collection creation, rename and delete dialogs.
pub(in crate::app) use super::collection_core::NewCollection;
use super::{LibraryCore, LibraryHost, LibraryUi};
use crate::app::formatting::plural;
use crate::app::ui::design::{self, Tone, button, inset, space, text};
use crate::app::ui::widgets;
use crate::catalog::{CollectionId, CollectionKind, PhotoId};
use eframe::egui;
use std::ops::DerefMut;

/// The collection window open, if any.
pub(super) enum CollectionDialog {
    /// Create Collection… (`set` false) or Create Collection Set….
    Create {
        set: bool,
        name: String,
        parent: Option<CollectionId>,
        /// The photos selected when it opened.
        photos: Vec<PhotoId>,
        /// Include selected photos (on by default, as in Lightroom).
        include: bool,
        /// Make new virtual copies: the copies go in, not the photos.
        copies: bool,
        /// Set as target collection.
        target: bool,
        focused: bool,
    },
    /// Save Quick Collection…: a name, and whether to empty it after.
    SaveQuick {
        name: String,
        clear: bool,
        focused: bool,
    },
    Rename {
        id: CollectionId,
        name: String,
        focused: bool,
    },
    /// Asks before deleting a collection or a set with what is in it.
    Delete { id: CollectionId },
}

impl<C: DerefMut<Target = LibraryCore>, U: DerefMut<Target = LibraryUi>> LibraryHost<C, U> {
    /// Opens Create Collection… or Create Collection Set… for a new one in
    /// `parent`. A collection is offered the selected photos, but not while the
    /// People view hides them.
    pub(in crate::app) fn ask_create_collection(
        &mut self,
        set: bool,
        parent: Option<CollectionId>,
    ) {
        let photos = if set || self.people_open() {
            Vec::new()
        } else {
            self.selected_ids()
        };
        self.ui.collection_dialog = Some(CollectionDialog::Create {
            set,
            name: String::new(),
            parent,
            include: !photos.is_empty(),
            photos,
            copies: false,
            target: false,
            focused: false,
        });
    }
    /// Save Quick Collection… (Cmd+Option+B), with Clear Quick Collection
    /// After Saving on, as in Lightroom.
    pub(in crate::app) fn ask_save_quick(&mut self) {
        if self.quick_count() == 0 {
            self.messages.warn("The Quick Collection is empty");
            return;
        }
        self.ui.collection_dialog = Some(CollectionDialog::SaveQuick {
            name: String::new(),
            clear: true,
            focused: false,
        });
    }
    pub(in crate::app) fn ask_rename_collection(&mut self, id: CollectionId) {
        if let Some(c) = self.session.collections().iter().find(|c| c.id == id) {
            self.ui.collection_dialog = Some(CollectionDialog::Rename {
                id,
                name: c.name.clone(),
                focused: false,
            });
        }
    }
    pub(in crate::app) fn ask_delete_collection(&mut self, id: CollectionId) {
        self.ui.collection_dialog = Some(CollectionDialog::Delete { id });
    }

    /// Draws the open collection window, and does what it was asked to.
    /// A Create Collection that makes new virtual copies isn't made here:
    /// it is returned, for the editor to save the open edit first
    /// ([`crate::app::Editor::create_collection_of_copies`]), as Create
    /// Virtual Copy does.
    pub(in crate::app) fn collection_dialog_window(
        &mut self,
        ctx: &egui::Context,
    ) -> Option<NewCollection> {
        let mut dialog = self.ui.collection_dialog.take()?;
        let palette = crate::app::ui::theme::palette(ctx);
        let mut done = false;
        let mut cancel = false;
        let mut refusal = None;
        let names = self.sibling_names(&dialog);
        let parents = self.set_choices();
        let response = egui::Modal::new(egui::Id::new("collection-dialog"))
            .frame(widgets::modal_frame(&palette).inner_margin(design::margin_same(inset::DIALOG)))
            .show(ctx, |ui| {
                ui.set_width(360.);
                let title = match &dialog {
                    CollectionDialog::Create { set: false, .. } => "Create Collection".into(),
                    CollectionDialog::Create { set: true, .. } => "Create Collection Set".into(),
                    CollectionDialog::SaveQuick { .. } => "Save Quick Collection".into(),
                    CollectionDialog::Rename { .. } => "Rename".into(),
                    CollectionDialog::Delete { id } => self.delete_title(*id),
                };
                crate::app::ui::widgets::name_dialog(ui, &title);
                ui.label(
                    egui::RichText::new(title)
                        .size(text::TITLE)
                        .color(palette.tone(Tone::STRONG)),
                );
                ui.add_space(space::M);
                let mut ready = true;
                match &mut dialog {
                    CollectionDialog::Create {
                        set,
                        name,
                        parent,
                        photos,
                        include,
                        copies,
                        target,
                        focused,
                    } => {
                        refusal = name_field(ui, name, focused, &names, &mut done);
                        ui.add_space(space::S);
                        crate::app::ui::widgets::dropdown_row(ui, |ui| {
                            ui.label("Inside a Collection Set");
                            let shown = parent
                                .and_then(|p| parents.iter().find(|(id, _)| *id == p))
                                .map_or("None", |(_, label)| label.as_str());
                            crate::app::ui::widgets::named_menu(
                                crate::app::ui::widgets::dropdown(ui, "collection-parent")
                                    .selected_text(shown)
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(parent, None, "None");
                                        for (id, label) in &parents {
                                            ui.selectable_value(parent, Some(*id), label);
                                        }
                                    }),
                                "Inside a Collection Set",
                            );
                        });
                        if !*set && !photos.is_empty() {
                            ui.add_space(space::S);
                            ui.checkbox(
                                include,
                                format!(
                                    "Include selected photos ({})",
                                    plural(photos.len(), "photo", "photos")
                                ),
                            );
                            ui.add_enabled_ui(*include, |ui| {
                                ui.checkbox(copies, "Make new virtual copies");
                            });
                        }
                        if !*set {
                            ui.add_space(space::S);
                            ui.checkbox(target, "Set as target collection");
                        }
                        ready = refusal.is_none();
                    }
                    CollectionDialog::SaveQuick {
                        name,
                        clear,
                        focused,
                    } => {
                        refusal = name_field(ui, name, focused, &names, &mut done);
                        ui.add_space(space::S);
                        ui.checkbox(clear, "Clear Quick Collection After Saving");
                        ready = refusal.is_none();
                    }
                    CollectionDialog::Rename { name, focused, .. } => {
                        refusal = name_field(ui, name, focused, &names, &mut done);
                        ready = refusal.is_none();
                    }
                    CollectionDialog::Delete { .. } => {
                        ui.label(
                            egui::RichText::new("Photos stay in the catalog. Undo puts it back.")
                                .size(text::LABEL)
                                .color(palette.tone(Tone::MUTED)),
                        );
                    }
                }
                if let Some(why) = refusal.as_ref().filter(|r| !r.is_empty()) {
                    ui.add_space(space::XS);
                    ui.label(
                        egui::RichText::new(why)
                            .size(text::SMALL)
                            .color(palette.tone(Tone::MUTED)),
                    );
                }
                ui.add_space(space::XL);
                ui.horizontal(|ui| {
                    ui.spacing_mut().button_padding = button::DIALOG;
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                    let label = match &dialog {
                        CollectionDialog::Create { .. } => "Create",
                        CollectionDialog::SaveQuick { .. } => "Save",
                        CollectionDialog::Rename { .. } => "Rename",
                        CollectionDialog::Delete { .. } => "Delete",
                    };
                    done |= ui
                        .add_enabled_ui(ready, |ui| widgets::primary_button(ui, label))
                        .inner
                        .clicked();
                    done &= ready;
                });
            });
        if cancel || response.should_close() {
            return None;
        }
        if !done {
            self.ui.collection_dialog = Some(dialog);
            return None;
        }
        let made = match dialog {
            CollectionDialog::Create {
                set,
                name,
                parent,
                photos,
                include,
                copies,
                target,
                ..
            } => {
                let photos = if include { photos } else { Vec::new() };
                if copies && !set && !photos.is_empty() {
                    return Some(NewCollection {
                        name,
                        parent,
                        photos,
                        target,
                    });
                }
                self.create_collection(set, &name, parent, &photos, false)
                    .map(|id| {
                        if !set {
                            if target {
                                self.set_target(Some(id));
                            }
                            self.select_collection(id);
                        }
                    })
            }
            CollectionDialog::SaveQuick { name, clear, .. } => {
                self.save_quick(&name, clear).map(|_| ())
            }
            CollectionDialog::Rename { id, name, .. } => self.rename_collection(id, &name),
            CollectionDialog::Delete { id } => self.delete_collection(id),
        };
        if let Err(e) = made {
            self.messages
                .fail(format!("Collections not changed: {e:#}"));
        }
        None
    }
    /// Delete's question, naming what goes with a set.
    fn delete_title(&self, id: CollectionId) -> String {
        let name = self.collection_name(id);
        if !self.is_set(id) {
            return format!("Delete the collection “{name}”?");
        }
        let mut inside = 0;
        let mut sets = vec![id];
        while let Some(set) = sets.pop() {
            for c in self
                .session
                .collections()
                .iter()
                .filter(|c| c.parent == Some(set))
            {
                inside += 1;
                if c.kind == CollectionKind::Set {
                    sets.push(c.id);
                }
            }
        }
        match inside {
            0 => format!("Delete the collection set “{name}”?"),
            n => format!(
                "Delete the collection set “{name}” and the {} in it?",
                plural(n, "collection or set", "collections and sets")
            ),
        }
    }
    /// The names a new or renamed collection can't take: its siblings'.
    fn sibling_names(&self, dialog: &CollectionDialog) -> Vec<String> {
        let (parent, except) = match dialog {
            CollectionDialog::Create { parent, .. } => (*parent, None),
            CollectionDialog::SaveQuick { .. } => (None, None),
            CollectionDialog::Rename { id, .. } => {
                (self.collection(*id).and_then(|c| c.parent), Some(*id))
            }
            CollectionDialog::Delete { .. } => return Vec::new(),
        };
        let mut names: Vec<String> = self
            .session
            .collections()
            .iter()
            .filter(|c| c.parent == parent && Some(c.id) != except)
            .map(|c| c.name.clone())
            .collect();
        names.push(crate::catalog::QUICK_COLLECTION.to_string());
        names
    }
    /// Every set, with its path, for Inside a Collection Set.
    fn set_choices(&self) -> Vec<(CollectionId, String)> {
        let collections = self.session.collections();
        let path = |mut id: CollectionId| {
            let mut parts = Vec::new();
            let mut seen = std::collections::HashSet::new();
            while seen.insert(id) {
                let Some(c) = collections.iter().find(|c| c.id == id) else {
                    break;
                };
                parts.push(c.name.clone());
                match c.parent {
                    Some(p) => id = p,
                    None => break,
                }
            }
            parts.reverse();
            parts.join(" › ")
        };
        let mut sets: Vec<(CollectionId, String)> = collections
            .iter()
            .filter(|c| c.kind == CollectionKind::Set)
            .map(|c| (c.id, path(c.id)))
            .collect();
        sets.sort_by_key(|(_, label)| label.to_lowercase());
        sets
    }
}

/// The Name field, focused when the window opens; Enter is `done`.
/// Returns why the name can't be used, as Lightroom says it.
fn name_field(
    ui: &mut egui::Ui,
    name: &mut String,
    focused: &mut bool,
    taken: &[String],
    done: &mut bool,
) -> Option<String> {
    let field = crate::app::ui::widgets::named(
        ui.add(
            egui::TextEdit::singleline(name)
                .hint_text("Name")
                .desired_width(f32::INFINITY),
        ),
        "Name",
    );
    if !*focused {
        field.request_focus();
        *focused = true;
    }
    let trimmed = name.trim();
    // Empty: nothing to say, but nothing to make either.
    let refusal = if trimmed.is_empty() {
        Some(String::new())
    } else if taken.iter().any(|n| n == trimmed) {
        Some("That name is already in use.".into())
    } else {
        None
    };
    if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
        *done = refusal.is_none();
    }
    refusal
}

impl<C: std::ops::Deref<Target = super::LibraryCore>, U: std::ops::Deref<Target = super::LibraryUi>>
    super::LibraryHost<C, U>
{
    /// Whether a collection window is open; it takes the keyboard.
    pub(in crate::app) fn collection_dialog_open(&self) -> bool {
        self.ui.collection_dialog.is_some()
    }
}
