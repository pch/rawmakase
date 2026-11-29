//! The Keywording panel's Keyword Set, as Lightroom's: a menu of Recent
//! Keywords and the keyword sets, and nine buttons, laid out as a numeric
//! keypad (7 8 9 on top). A button shows whether the photos the panel edits
//! have its keyword; clicking it removes the keyword when all of them have
//! it, else adds it to all. ⌥1–⌥9 click them and ⌥0 / ⌥⇧0 go to the next or
//! previous set. A set's slots are typed keywords, found as typed ones are;
//! Recent Keywords' are the keywords themselves.
use super::Library;
use super::descriptive::{DescriptiveEdit, parse_keyword};
use crate::app::ui::design::{self, Tone, button, inset, size, space, text};
use crate::app::ui::theme;
use crate::app::ui::widgets::{modal_frame, primary_button};
use crate::catalog::ListedKeyword;
use crate::keyword_sets::{KeywordSet, KeywordSetList, KeywordSets, Origin, SLOTS};
use crate::metadata::keyword_key;
use eframe::egui::{self, Color32, Vec2};
use std::collections::HashMap;

/// The slots, top row first, as a numeric keypad lays them out.
pub(super) const KEYPAD: [usize; SLOTS] = [6, 7, 8, 3, 4, 5, 0, 1, 2];

/// What the buttons hold.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum Shown {
    /// The catalog's latest keywords.
    #[default]
    Recent,
    /// The set of this name, as saved.
    Set(String),
    /// Slots changed in Edit Set, from the set named if there was one.
    Edited {
        from: Option<String>,
        slots: Box<[String; SLOTS]>,
    },
}

/// The section's state, kept while RAWmakase runs; what it shows is kept
/// with the Library layout.
#[derive(Default)]
pub(super) struct KeywordSetPanel {
    store: KeywordSets,
    /// The sets, read when first needed and after each change.
    list: Option<KeywordSetList>,
    pub(super) shown: Shown,
    dialog: Option<Dialog>,
}

/// A window the section opened.
enum Dialog {
    /// Save Current Settings as New Preset, with the name typed.
    SaveAs {
        name: String,
        focused: bool,
    },
    Rename {
        from: String,
        name: String,
        focused: bool,
    },
    Delete(String),
    Edit([String; SLOTS]),
    /// New Keyword Set: a name and nine keywords typed together.
    New {
        name: String,
        focused: bool,
        slots: Box<[String; SLOTS]>,
    },
}

/// What a slot is, to show and to click.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Slot {
    Empty,
    /// A typed keyword: its path, top first, and the keyword it names now.
    Typed {
        label: String,
        path: Vec<String>,
        found: Option<i64>,
    },
    /// One of Recent Keywords; `typeable` when its label, typed, finds it.
    Keyword {
        label: String,
        id: i64,
        typeable: bool,
    },
}

/// The shortest path naming keyword `id` alone, as Recent Keywords shows
/// it: its name, else `Name < Parent`, and so on up; longer still where a
/// keyword typed so would be found as another, so a set saved from it keeps
/// it. A top-level keyword whose name an older one in the same case has
/// can't be typed apart from it, as in Lightroom, nor can one whose name
/// has "<", ">" or "|": for those, the whole path and false, as a set can't
/// keep them.
pub(super) fn shortest_label(keywords: &[ListedKeyword], id: i64) -> (String, bool) {
    let by_id: HashMap<i64, &ListedKeyword> = keywords.iter().map(|k| (k.id, k)).collect();
    // Each keyword's names, its own first, ignoring case.
    let path_of = |id: i64| {
        let mut names = Vec::new();
        let mut next = Some(id);
        while let Some(k) = next.and_then(|n| by_id.get(&n))
            && names.len() < 64
        {
            names.push(&k.name);
            next = k.parent;
        }
        names
    };
    let own = path_of(id);
    if own.is_empty() {
        return (String::new(), false);
    }
    let key = |names: &[&String]| -> Vec<String> { names.iter().map(|n| keyword_key(n)).collect() };
    let others: Vec<Vec<String>> = keywords
        .iter()
        .filter(|o| o.id != id && keyword_key(&o.name) == keyword_key(own[0]))
        .map(|o| key(&path_of(o.id)))
        .collect();
    let own_key = key(&own);
    let unique = (1..=own.len())
        .find(|&depth| {
            !others
                .iter()
                .any(|o| o.len() >= depth && o[..depth] == own_key[..depth])
        })
        .unwrap_or(own.len());
    let label = |depth: usize| {
        own[..depth]
            .iter()
            .map(|n| n.as_str())
            .collect::<Vec<_>>()
            .join(" < ")
    };
    // Read back as a set's slot is: a name with "<", ">" or "|" (from
    // Lightroom or a file) reads as a hierarchy, and finds another keyword.
    let found = (unique..=own.len()).find(|&depth| {
        parse_keyword(&label(depth))
            .is_ok_and(|typed| crate::catalog::find_typed_keyword(keywords, &typed) == Some(id))
    });
    match found {
        Some(depth) => (label(depth), true),
        None => (label(own.len()), false),
    }
}

impl KeywordSetPanel {
    /// Lists the sets of `store` from now on, read again when next needed.
    pub(super) fn set_store(&mut self, store: KeywordSets) {
        if self.store != store {
            self.store = store;
            self.list = None;
        }
    }
    /// The sets, read from their folders the first time.
    pub(super) fn sets(&mut self) -> &KeywordSetList {
        self.list.get_or_insert_with(|| self.store.list())
    }
    /// What the section shows, as the layout keeps it: the set's name, or
    /// none for Recent Keywords; and the slots when they were edited.
    pub(super) fn kept(&self) -> (Option<String>, Vec<String>) {
        match &self.shown {
            Shown::Recent => (None, Vec::new()),
            Shown::Set(name) => (Some(name.clone()), Vec::new()),
            Shown::Edited { from, slots } => (from.clone(), slots.to_vec()),
        }
    }
    /// Shows what a layout kept.
    pub(super) fn restore(&mut self, set: Option<String>, slots: &[String]) {
        self.shown = match (set, <[String; SLOTS]>::try_from(slots.to_vec())) {
            (from, Ok(slots)) => Shown::Edited {
                from,
                slots: Box::new(slots),
            },
            (Some(name), Err(_)) => Shown::Set(name),
            (None, Err(_)) => Shown::Recent,
        };
    }
    /// The set shown or edited from, when it is listed.
    fn set(&mut self) -> Option<KeywordSet> {
        let name = match &self.shown {
            Shown::Set(name) => name.clone(),
            Shown::Edited {
                from: Some(name), ..
            } => name.clone(),
            _ => return None,
        };
        self.sets().get(&name).cloned()
    }
    /// The slots' typed keywords, for a set or edited slots.
    fn typed_slots(&mut self) -> Option<[String; SLOTS]> {
        match self.shown.clone() {
            Shown::Recent => None,
            Shown::Set(_) => Some(self.set().map(|s| s.keywords).unwrap_or_default()),
            Shown::Edited { slots, .. } => Some(*slots),
        }
    }
    /// The name the menu shows.
    fn title(&self) -> String {
        match &self.shown {
            Shown::Recent => "Recent Keywords".into(),
            Shown::Set(name) => name.clone(),
            Shown::Edited {
                from: Some(name), ..
            } => format!("{name} (edited)"),
            Shown::Edited { from: None, .. } => "Custom".into(),
        }
    }
    /// The next set after the one shown, or the one before; from Recent
    /// Keywords the first or the last, as Lightroom's ⌥0 and ⌥⇧0.
    pub(super) fn step(&mut self, forward: bool) {
        let names: Vec<String> = self.sets().sets.iter().map(|s| s.name.clone()).collect();
        if names.is_empty() {
            return;
        }
        let current = match &self.shown {
            Shown::Set(name)
            | Shown::Edited {
                from: Some(name), ..
            } => names.iter().position(|n| n.eq_ignore_ascii_case(name)),
            _ => None,
        };
        let n = names.len();
        let next = match (current, forward) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
        };
        self.shown = Shown::Set(names[next].clone());
    }
}

impl Library {
    /// The nine slots as they are now.
    pub(super) fn keyword_slots(&mut self) -> [Slot; SLOTS] {
        let mut slots: [Slot; SLOTS] = std::array::from_fn(|_| Slot::Empty);
        match self.keyword_sets.typed_slots() {
            None => {
                let keywords = self.session.keywords();
                // The latest three on the top row, as Lightroom lays them.
                for (i, id) in self.session.recent_keywords().iter().enumerate() {
                    if let Some(&slot) = KEYPAD.get(i) {
                        let (label, typeable) = shortest_label(keywords, *id);
                        slots[slot] = Slot::Keyword {
                            label,
                            id: *id,
                            typeable,
                        };
                    }
                }
            }
            Some(typed) => {
                for (slot, text) in slots.iter_mut().zip(typed) {
                    let text = text.trim();
                    if text.is_empty() {
                        continue;
                    }
                    let Ok(path) = parse_keyword(text) else {
                        continue;
                    };
                    // From the keywords read, not the catalog: this runs each frame.
                    let found = crate::catalog::find_typed_keyword(self.session.keywords(), &path);
                    *slot = Slot::Typed {
                        label: text.to_string(),
                        path,
                        found,
                    };
                }
            }
        }
        slots
    }
    /// Clicks slot `slot` (0 to 8) for the photos the Keywording panel edits.
    pub(in crate::app) fn click_keyword_slot(&mut self, slot: usize) {
        self.sync_fields();
        let targets = self.fields.targets.clone();
        if targets.is_empty() {
            return;
        }
        let Some(chosen) = self.keyword_slots().get(slot).cloned() else {
            return;
        };
        let (label, id) = match &chosen {
            Slot::Empty => return,
            Slot::Typed { label, found, .. } => (label.clone(), *found),
            Slot::Keyword { label, id, .. } => (label.clone(), Some(*id)),
        };
        let all = id.and_then(|id| self.fields.keyword_state(id)) == Some(true);
        let edit = match (all, chosen) {
            (true, _) => DescriptiveEdit::RemoveKeyword(id.expect("a keyword all have")),
            (false, Slot::Keyword { id, .. }) => DescriptiveEdit::AddKeyword(id),
            // Found again as typed, and made when missing, as Lightroom's.
            (false, Slot::Typed { path, .. }) => DescriptiveEdit::AddKeywords(vec![path]),
            (false, Slot::Empty) => return,
        };
        let verb = if all { "removed" } else { "added" };
        match self.edit_descriptive(&targets, edit) {
            Ok(()) => self.messages.note(format!("Keyword {verb}: {label}")),
            Err(e) => self.messages.fail(format!("Keyword not {verb}: {e:#}")),
        }
    }
    /// Shows the next keyword set, or the one before.
    pub(in crate::app) fn step_keyword_set(&mut self, forward: bool) {
        self.keyword_sets.step(forward);
        let title = self.keyword_sets.title();
        self.messages.note(format!("Keyword Set: {title}"));
    }
    /// Whether one of the section's windows is open.
    pub(in crate::app) fn keyword_set_dialog_open(&self) -> bool {
        self.keyword_sets.dialog.is_some()
    }
    /// The Keyword Set section, under the keyword field: the set's menu,
    /// then its nine keywords as a keypad of even tiles.
    pub(super) fn keyword_set_section(&mut self, ui: &mut egui::Ui) {
        let ui_language = crate::app::ui::i18n::language(ui.ctx());

        let palette = theme::palette(ui.ctx());
        ui.add_space(space::M);
        ui.label(
            egui::RichText::new(ui_language.text("Keyword Set"))
                .size(text::SMALL)
                .color(palette.tone(Tone::SOFT)),
        );
        ui.add_space(space::XS);
        ui.horizontal(|ui| self.keyword_set_menu(ui));
        ui.add_space(space::S);
        let slots = self.keyword_slots();
        let enabled = !self.fields.targets.is_empty();
        let (grid, _) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), 3. * TILE_HEIGHT + 2. * TILE_GAP),
            egui::Sense::hover(),
        );
        let width = (grid.width() - 2. * TILE_GAP) / 3.;
        let mut clicked = None;
        for (i, &slot) in KEYPAD.iter().enumerate() {
            let (row, column) = ((i / 3) as f32, (i % 3) as f32);
            let rect = egui::Rect::from_min_size(
                grid.min + Vec2::new(column * (width + TILE_GAP), row * (TILE_HEIGHT + TILE_GAP)),
                Vec2::new(width, TILE_HEIGHT),
            );
            let (label, id) = match &slots[slot] {
                Slot::Empty => (String::new(), None),
                Slot::Typed { label, found, .. } => (label.clone(), *found),
                Slot::Keyword { label, id, .. } => (label.clone(), Some(*id)),
            };
            let state = id.and_then(|id| self.fields.keyword_state(id));
            if keyword_tile(ui, rect, slot, &label, state, enabled).is_some_and(|r| r.clicked()) {
                clicked = Some(slot);
            }
        }
        ui.add_space(space::M);
        if let Some(slot) = clicked {
            self.click_keyword_slot(slot);
        }
    }
    /// The section's menu: Recent Keywords, the sets, and what can be done
    /// with them, in Lightroom's order.
    fn keyword_set_menu(&mut self, ui: &mut egui::Ui) {
        let ui_language = crate::app::ui::i18n::language(ui.ctx());

        let title = self.keyword_sets.title();
        let sets: Vec<KeywordSet> = self.keyword_sets.sets().sets.clone();
        let current = self.keyword_sets.set();
        let edited = matches!(self.keyword_sets.shown, Shown::Edited { .. });
        let slots = self.keyword_slots();
        crate::app::ui::widgets::named_menu(
            crate::app::ui::widgets::dropdown(ui, "keyword-set")
                .width(ui.available_width())
                .height(size::MENU * 16.)
                .selected_text(&title)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(
                            self.keyword_sets.shown == Shown::Recent,
                            ui_language.text("Recent Keywords"),
                        )
                        .clicked()
                    {
                        self.keyword_sets.shown = Shown::Recent;
                    }
                    ui.separator();
                    if edited {
                        ui.add_enabled(false, egui::Button::selectable(true, &title));
                        ui.separator();
                    }
                    for set in &sets {
                        let on = self.keyword_sets.shown == Shown::Set(set.name.clone());
                        if ui.selectable_label(on, &set.name).clicked() {
                            self.keyword_sets.shown = Shown::Set(set.name.clone());
                        }
                    }
                    ui.separator();
                    if ui.button(ui_language.text("New Keyword Set…")).clicked() {
                        self.keyword_sets.dialog = Some(Dialog::New {
                            name: String::new(),
                            focused: false,
                            slots: Box::default(),
                        });
                    }
                    if ui
                        .button(ui_language.text("Save Current Settings as New Preset…"))
                        .clicked()
                    {
                        self.keyword_sets.dialog = Some(Dialog::SaveAs {
                            name: String::new(),
                            focused: false,
                        });
                    }
                    if let Some(set) = &current {
                        let lightroom = "Lightroom's own set: RAWmakase never changes it";
                        if edited {
                            if ui
                                .button(ui_language.format(
                                    "Update Preset “{0}”",
                                    &[("{0}", set.name.to_string())],
                                ))
                                .clicked()
                            {
                                let typed = slot_texts(&slots);
                                self.save_keyword_set(&set.name, &typed, true);
                            }
                        } else {
                            let own = set.origin == Origin::Own;
                            if ui
                                .add_enabled(
                                    own,
                                    egui::Button::new(ui_language.format(
                                        "Delete preset “{0}”…",
                                        &[("{0}", set.name.to_string())],
                                    )),
                                )
                                .on_disabled_hover_text(ui_language.text(lightroom))
                                .clicked()
                            {
                                self.keyword_sets.dialog = Some(Dialog::Delete(set.name.clone()));
                            }
                            if ui
                                .add_enabled(
                                    own,
                                    egui::Button::new(ui_language.format(
                                        "Rename preset “{0}”…",
                                        &[("{0}", set.name.to_string())],
                                    )),
                                )
                                .on_disabled_hover_text(ui_language.text(lightroom))
                                .clicked()
                            {
                                self.keyword_sets.dialog = Some(Dialog::Rename {
                                    from: set.name.clone(),
                                    name: set.name.clone(),
                                    focused: false,
                                });
                            }
                        }
                    }
                    ui.separator();
                    if ui.button(ui_language.text("Edit Set…")).clicked() {
                        self.keyword_sets.dialog = Some(Dialog::Edit(slot_texts(&slots)));
                    }
                }),
            "Keyword Set",
        );
    }
    /// Saves `slots` as set `name`, replacing RAWmakase's own of that name
    /// when `replace`, and shows it.
    fn save_keyword_set(&mut self, name: &str, slots: &[String; SLOTS], replace: bool) {
        match self.keyword_sets.store.save(name, slots, replace) {
            Ok(_) => {
                self.keyword_sets.list = None;
                self.keyword_sets.shown = Shown::Set(name.trim().to_string());
                self.messages
                    .done(format!("Keyword set {} saved", name.trim()));
            }
            Err(e) => self.messages.fail(format!("Keyword set not saved: {e:#}")),
        }
    }
    /// The section's window, while one is open.
    pub(in crate::app) fn keyword_set_window(&mut self, ctx: &egui::Context) {
        let ui_language = crate::app::ui::i18n::language(ctx);

        let palette = theme::palette(ctx);
        let Some(dialog) = &mut self.keyword_sets.dialog else {
            return;
        };
        let mut done: Option<bool> = None;
        let response = egui::Modal::new(egui::Id::new("keyword-set-dialog"))
            .backdrop_color(Color32::from_black_alpha(140))
            .frame(modal_frame(&palette).inner_margin(design::margin_same(inset::DIALOG)))
            .show(ctx, |ui| {
                ui.set_width(if matches!(dialog, Dialog::Edit(_) | Dialog::New { .. }) {
                    480.
                } else {
                    420.
                });
                let (title, action) = match dialog {
                    Dialog::SaveAs { .. } => ("New Keyword Set", "Create"),
                    Dialog::Rename { .. } => ("Rename Keyword Set", "Rename"),
                    Dialog::Delete(_) => ("Delete Keyword Set", "Delete"),
                    Dialog::Edit(_) => ("Edit Keyword Set", "Change"),
                    Dialog::New { .. } => ("New Keyword Set", "Create"),
                };
                crate::app::ui::widgets::name_dialog(ui, title);
                ui.label(
                    egui::RichText::new(title)
                        .size(text::TITLE)
                        .color(palette.tone(Tone::STRONG)),
                );
                ui.add_space(space::L);
                let mut ready = true;
                match dialog {
                    Dialog::SaveAs { name, focused } | Dialog::Rename { name, focused, .. } => {
                        let field = ui.add(dialog_edit(&palette, name, "Keyword set name"));
                        if !*focused {
                            field.request_focus();
                            *focused = true;
                        }
                        ready = !name.trim().is_empty();
                        if ready
                            && field.lost_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter))
                        {
                            done = Some(true);
                        }
                    }
                    Dialog::Delete(name) => {
                        ui.label(ui_language.format(
                            "Delete the preset named “{name}”?",
                            &[("{name}", name.to_string())],
                        ));
                        ui.label(
                            egui::RichText::new(
                                ui_language.text("This operation cannot be undone."),
                            )
                            .size(text::SMALL)
                            .color(palette.tone(Tone::SECONDARY)),
                        );
                    }
                    Dialog::Edit(slots) => {
                        slot_fields(ui, &palette, slots);
                    }
                    Dialog::New {
                        name,
                        focused,
                        slots,
                    } => {
                        let field = ui.add(dialog_edit(&palette, name, "Keyword set name"));
                        if !*focused {
                            field.request_focus();
                            *focused = true;
                        }
                        ready = !name.trim().is_empty();
                        ui.add_space(space::L);
                        slot_fields(ui, &palette, slots);
                    }
                }
                ui.add_space(space::XL);
                ui.horizontal(|ui| {
                    ui.spacing_mut().button_padding = button::DIALOG;
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled_ui(ready, |ui| primary_button(ui, action))
                            .inner
                            .clicked()
                        {
                            done = Some(true);
                        }
                        if ui.button(ui_language.text("Cancel")).clicked() {
                            done = Some(false);
                        }
                    });
                });
            });
        if response.should_close() {
            done = Some(false);
        }
        if done == Some(true) {
            let dialog = self.keyword_sets.dialog.take();
            self.finish_keyword_set_dialog(dialog);
        } else if done == Some(false) {
            self.keyword_sets.dialog = None;
        }
    }
    fn finish_keyword_set_dialog(&mut self, dialog: Option<Dialog>) {
        match dialog {
            Some(Dialog::SaveAs { name, .. }) => {
                let slots = slot_texts(&self.keyword_slots());
                self.save_keyword_set(&name, &slots, false);
            }
            Some(Dialog::Rename { from, name, .. }) => {
                match self.keyword_sets.store.rename(&from, &name) {
                    Ok(()) => {
                        self.keyword_sets.list = None;
                        self.keyword_sets.shown = Shown::Set(name.trim().to_string());
                    }
                    Err(e) => self
                        .messages
                        .fail(format!("Keyword set not renamed: {e:#}")),
                }
            }
            Some(Dialog::Delete(name)) => match self.keyword_sets.store.delete(&name) {
                Ok(()) => {
                    self.keyword_sets.list = None;
                    // Lightroom's or the built-in set of that name, if any, or
                    // Recent Keywords.
                    let left = self.keyword_sets.sets().get(&name).is_some();
                    self.keyword_sets.shown = if left {
                        Shown::Set(name)
                    } else {
                        Shown::Recent
                    };
                }
                Err(e) => self
                    .messages
                    .fail(format!("Keyword set not deleted: {e:#}")),
            },
            Some(Dialog::New { name, slots, .. }) => {
                let slots = slots.map(|s| s.trim().to_string());
                self.save_keyword_set(&name, &slots, false);
            }
            Some(Dialog::Edit(slots)) => {
                let slots = slots.map(|s| s.trim().to_string());
                let set = self.keyword_sets.set();
                self.keyword_sets.shown = match set {
                    Some(set) if set.keywords == slots => Shown::Set(set.name),
                    set => Shown::Edited {
                        from: set.map(|s| s.name),
                        slots: Box::new(slots),
                    },
                };
            }
            None => {}
        }
    }
}

/// The slots as text, as a set saves them: Recent Keywords' as their
/// shortest paths, and empty for one no text finds again.
fn slot_texts(slots: &[Slot; SLOTS]) -> [String; SLOTS] {
    std::array::from_fn(|i| match &slots[i] {
        Slot::Empty
        | Slot::Keyword {
            typeable: false, ..
        } => String::new(),
        Slot::Typed { label, .. } | Slot::Keyword { label, .. } => label.clone(),
    })
}

/// A dialog's text field: filled, rounded and roomy, as the panels' drop-downs.
fn dialog_edit<'t>(
    palette: &theme::Palette,
    text: &'t mut String,
    hint: &str,
) -> egui::TextEdit<'t> {
    egui::TextEdit::singleline(text)
        .hint_text(hint)
        .font(egui::FontId::proportional(text::BODY))
        .background_color(palette.tone(Tone::FIELD))
        .margin(design::margin(space::M, space::S))
        .min_size(Vec2::new(0., size::FIELD))
        .vertical_align(egui::Align::Center)
        .desired_width(f32::INFINITY)
}

/// The nine slots of a keyword set to type in, laid out as the keypad that
/// gives them (⌥7 ⌥8 ⌥9 on top), each captioned with its shortcut. Returns
/// each slot's field, by slot.
fn slot_fields(
    ui: &mut egui::Ui,
    palette: &theme::Palette,
    slots: &mut [String; SLOTS],
) -> [egui::Rect; SLOTS] {
    let ui_language = crate::app::ui::i18n::language(ui.ctx());

    ui.label(
        egui::RichText::new(
            ui_language.text(
                "One keyword in each slot, typed as in the Keywording panel: Child < Parent.",
            ),
        )
        .size(text::SMALL)
        .color(palette.tone(Tone::SECONDARY)),
    );
    ui.add_space(space::M);
    // Every cell is placed in its row's rect, so the three line up
    // whatever each one's contents measure.
    const CAPTION: f32 = 14.;
    let gap = space::M;
    let width = (ui.available_width() - 2. * gap) / 3.;
    let mut fields = [egui::Rect::NOTHING; SLOTS];
    for row in KEYPAD.chunks(3) {
        let (rect, _) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), CAPTION + space::XXS + size::FIELD),
            egui::Sense::hover(),
        );
        for (column, &slot) in row.iter().enumerate() {
            let left = rect.left() + column as f32 * (width + gap);
            ui.painter().text(
                egui::pos2(left, rect.top()),
                egui::Align2::LEFT_TOP,
                format!("⌥{}", slot + 1),
                egui::FontId::proportional(text::MICRO),
                palette.tone(Tone::MUTED),
            );
            let field = egui::Rect::from_min_size(
                egui::pos2(left, rect.top() + CAPTION + space::XXS),
                Vec2::new(width, size::FIELD),
            );
            fields[slot] = ui
                .put(field, dialog_edit(palette, &mut slots[slot], ""))
                .rect;
        }
        ui.add_space(space::M);
    }
    fields
}

/// The height of a keyword tile.
const TILE_HEIGHT: f32 = size::CONTROL;
/// The space between keyword tiles.
const TILE_GAP: f32 = space::XS;

/// Keyword `slot`'s tile at `rect`: filled with the accent when the photos
/// edited all have its keyword, outlined in it when only some do. An empty
/// slot is only a faint outline, with no response.
fn keyword_tile(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    slot: usize,
    label: &str,
    state: Option<bool>,
    enabled: bool,
) -> Option<egui::Response> {
    let ui_language = crate::app::ui::i18n::language(ui.ctx());

    let palette = theme::palette(ui.ctx());
    let radius = crate::app::ui::design::radius::CONTROL;
    if label.is_empty() {
        ui.painter().rect_stroke(
            rect.shrink(0.5),
            radius,
            egui::Stroke::new(1., palette.tone(Tone::RAISED)),
            egui::StrokeKind::Inside,
        );
        return None;
    }
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let response = ui.interact(rect, ui.id().with(("keyword-tile", slot)), sense);
    let hovered = enabled && response.hovered();
    let (fill, stroke, color) = match state {
        Some(true) => (
            if hovered {
                palette.accent_hover()
            } else {
                palette.accent()
            },
            egui::Stroke::NONE,
            palette.on_accent_text(Tone::BRIGHT),
        ),
        Some(false) => (
            palette.tone(if hovered { Tone::HOVER } else { Tone::FIELD }),
            egui::Stroke::new(1., palette.accent()),
            palette.tone(Tone::TEXT),
        ),
        None => (
            palette.tone(if hovered { Tone::HOVER } else { Tone::FIELD }),
            egui::Stroke::NONE,
            palette.tone(if enabled { Tone::SOFT } else { Tone::DISABLED }),
        ),
    };
    ui.painter().rect_filled(rect, radius, fill);
    if stroke != egui::Stroke::NONE {
        ui.painter()
            .rect_stroke(rect.shrink(0.5), radius, stroke, egui::StrokeKind::Inside);
    }
    let galley = egui::WidgetText::from(label).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        rect.width() - 2. * space::S,
        egui::FontId::proportional(text::SMALL),
    );
    ui.painter()
        .galley(rect.center() - galley.size() / 2., galley, color);
    Some(
        response.on_hover_text(
            ui_language.format(
                "{label}{0} · ⌥{1}",
                &[
                    ("{label}", label.to_string()),
                    (
                        "{0}",
                        (match state {
                            Some(true) => ": remove it from the selected photos",
                            Some(false) => ": some selected photos have it; add it to all",
                            None if enabled => "",
                            None => " (select photos to add it)",
                        })
                        .to_string(),
                    ),
                    ("{1}", format!("{}", slot + 1)),
                ],
            ),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keyword(id: i64, name: &str, parent: Option<i64>) -> ListedKeyword {
        ListedKeyword {
            id,
            name: name.into(),
            parent,
            photos: 0,
        }
    }

    #[test]
    fn a_recent_keyword_s_label_finds_it_again_when_typed() {
        // "Dup" typed finds the older, nested one, in the same case.
        let list = [
            keyword(1, "A", None),
            keyword(2, "Dup", Some(1)),
            keyword(3, "dup", None),
            keyword(4, "B", None),
            keyword(5, "Dup", Some(4)),
        ];
        for id in [2, 3, 5] {
            let (label, typeable) = shortest_label(&list, id);
            assert!(typeable, "{label}");
            let path = crate::app::library::descriptive::parse_keyword(&label).unwrap();
            assert_eq!(
                crate::catalog::find_typed_keyword(&list, &path),
                Some(id),
                "{label}"
            );
        }
        assert_eq!(shortest_label(&list, 3).0, "dup");
        // A name that reads as a hierarchy is never saved as one that finds
        // another keyword.
        let list = [
            keyword(1, "A > B", None),
            keyword(2, "A", None),
            keyword(3, "B", Some(2)),
        ];
        assert_eq!(shortest_label(&list, 1), ("A > B".to_string(), false));
        let slots: [Slot; SLOTS] = std::array::from_fn(|i| match i {
            0 => Slot::Keyword {
                label: "A > B".into(),
                id: 1,
                typeable: false,
            },
            _ => Slot::Empty,
        });
        assert_eq!(slot_texts(&slots)[0], "");
    }

    #[test]
    fn recent_keywords_show_the_shortest_path_naming_them_alone() {
        let list = [
            keyword(1, "France", None),
            keyword(2, "Paris", Some(1)),
            keyword(3, "Texas", None),
            keyword(4, "Paris", Some(3)),
            keyword(5, "Rome", None),
        ];
        assert_eq!(shortest_label(&list, 2).0, "Paris < France");
        assert_eq!(shortest_label(&list, 4).0, "Paris < Texas");
        assert_eq!(shortest_label(&list, 5).0, "Rome");
        assert_eq!(shortest_label(&list, 1).0, "France");
    }

    #[test]
    fn sets_step_round_and_start_from_recent_keywords_at_either_end() {
        let d = tempfile::tempdir().unwrap();
        let mut panel = KeywordSetPanel {
            store: KeywordSets {
                dir: Some(d.path().join("own")),
                lightroom: None,
            },
            ..Default::default()
        };
        panel.step(true);
        assert_eq!(panel.shown, Shown::Set("Outdoor Photography".into()));
        panel.step(false);
        assert_eq!(panel.shown, Shown::Set("Wedding Photography".into()));
        panel.step(true);
        assert_eq!(panel.shown, Shown::Set("Outdoor Photography".into()));
        panel.shown = Shown::Recent;
        panel.step(false);
        assert_eq!(panel.shown, Shown::Set("Wedding Photography".into()));
    }

    #[test]
    fn the_library_lists_the_keyword_sets_it_is_given() -> anyhow::Result<()> {
        let (d, mut e, _) = crate::app::testing::editor_with_catalog(&["a.RAF"])?;
        let data = crate::storage::data_dir();
        let keyword_sets = e.keyword_sets.clone();
        let library = e.library.as_mut().unwrap();
        // A list read before the catalog's libraries arrive is read again.
        library.keyword_sets.store = KeywordSets::default();
        let built_in = library.keyword_sets.sets().sets.len();
        let own = KeywordSets {
            dir: Some(d.path().join("own")),
            lightroom: None,
        };
        own.save("Studio", &Default::default(), false)?;
        library.keyword_sets.set_store(own);
        assert_eq!(library.keyword_sets.sets().sets.len(), built_in + 1);
        // The editor's own, in its data folder.
        library.keyword_sets.set_store(keyword_sets);
        assert_eq!(
            library.keyword_sets.store.dir,
            Some(data.join("Keyword Sets"))
        );
        Ok(())
    }

    #[test]
    fn a_new_keyword_set_is_saved_as_typed_and_shown() -> anyhow::Result<()> {
        let (d, mut e, _) = crate::app::testing::editor_with_catalog(&["a.RAF"])?;
        let library = e.library.as_mut().unwrap();
        library.keyword_sets.store = KeywordSets {
            dir: Some(d.path().join("own")),
            lightroom: None,
        };
        let mut slots: Box<[String; SLOTS]> = Box::default();
        slots[6] = " Studio < Places ".into();
        library.keyword_sets.dialog = Some(Dialog::New {
            name: " Studio ".into(),
            focused: true,
            slots,
        });
        let dialog = library.keyword_sets.dialog.take();
        library.finish_keyword_set_dialog(dialog);
        assert_eq!(library.keyword_sets.shown, Shown::Set("Studio".into()));
        let set = library.keyword_sets.set().unwrap();
        assert_eq!(
            (set.origin, set.keywords[6].as_str()),
            (Origin::Own, "Studio < Places")
        );
        assert!(
            set.keywords
                .iter()
                .enumerate()
                .all(|(i, k)| i == 6 || k.is_empty())
        );
        Ok(())
    }

    #[test]
    fn the_slot_fields_line_up_in_three_even_columns() {
        let ctx = egui::Context::default();
        let mut fields = [egui::Rect::NOTHING; SLOTS];
        let mut output = ctx.run_ui(Default::default(), |ui| {
            ui.set_width(480.);
            let palette = theme::palette(ui.ctx());
            let mut slots: [String; SLOTS] = Default::default();
            slots[KEYPAD[1]] = "A long keyword < Parent".into();
            fields = slot_fields(ui, &palette, &mut slots);
        });
        output.textures_delta.clear();
        for row in KEYPAD.chunks(3) {
            let rects: Vec<egui::Rect> = row.iter().map(|&s| fields[s]).collect();
            for r in &rects {
                assert_eq!(r.top(), rects[0].top(), "{rects:?}");
                assert_eq!(r.height(), rects[0].height(), "{rects:?}");
                assert!((r.width() - rects[0].width()).abs() < 0.5, "{rects:?}");
            }
            assert!(rects[0].right() < rects[1].left() && rects[1].right() < rects[2].left());
        }
        // Columns line up from row to row, ⌥7 above ⌥4 above ⌥1.
        assert_eq!(fields[6].left(), fields[3].left());
        assert_eq!(fields[3].left(), fields[0].left());
        assert!(fields[6].bottom() < fields[3].top() && fields[3].bottom() < fields[0].top());
    }

    #[test]
    fn a_kept_layout_comes_back() {
        let mut panel = KeywordSetPanel::default();
        let slots: Box<[String; SLOTS]> = Box::new(std::array::from_fn(|i| format!("k{i}")));
        for shown in [
            Shown::Recent,
            Shown::Set("Festival".into()),
            Shown::Edited {
                from: Some("Festival".into()),
                slots: slots.clone(),
            },
            Shown::Edited { from: None, slots },
        ] {
            panel.shown = shown.clone();
            let (set, kept) = panel.kept();
            let mut other = KeywordSetPanel::default();
            other.restore(set, &kept);
            assert_eq!(other.shown, shown);
        }
    }
}
