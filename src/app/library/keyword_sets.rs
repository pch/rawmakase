//! The Keywording panel's Keyword Set, as Lightroom's: a menu of Recent
//! Keywords and the keyword sets, and nine buttons, laid out as a numeric
//! keypad (7 8 9 on top). A button shows whether the photos the panel edits
//! have its keyword; clicking it removes the keyword when all of them have
//! it, else adds it to all. ⌥1–⌥9 click them and ⌥0 / ⌥⇧0 go to the next or
//! previous set. A set's slots are typed keywords, found as typed ones are;
//! Recent Keywords' are the keywords themselves.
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
    /// Incremented whenever `list` is invalidated or reloaded, so `slots_cache`
    /// picks up updated set definitions even when the shown set keeps its name.
    list_version: u64,
    pub(super) shown: Shown,
    dialog: Option<Dialog>,
    /// Cached nine slots, rebuilt only when the catalog's keywords/recents,
    /// loaded sets, or shown selection change.
    slots_cache: Option<SlotsCache>,
    #[cfg(test)]
    slots_rebuilds: usize,
}

struct SlotsCache {
    instance_id: u64,
    keywords_revision: u64,
    /// Set list version when `shown` is [`Shown::Set`], else `None`.
    list_version: Option<u64>,
    shown: Shown,
    slots: [Slot; SLOTS],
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
fn shortest_label_with_index(
    keywords: &[ListedKeyword],
    by_id: &HashMap<i64, &ListedKeyword>,
    id: i64,
) -> (String, bool) {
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
    let own_key = key(&own);
    let others: Vec<Vec<String>> = keywords
        .iter()
        .filter(|o| o.id != id && keyword_key(&o.name) == own_key[0])
        .map(|o| key(&path_of(o.id)))
        .collect();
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
    fn invalidate_sets(&mut self) {
        self.list = None;
        self.list_version = self.list_version.wrapping_add(1);
    }
    /// Lists the sets of `store` from now on, read again when next needed.
    pub(super) fn set_store(&mut self, store: KeywordSets) {
        if self.store != store {
            self.store = store;
            self.invalidate_sets();
        }
    }
    /// The sets, read from their folders the first time.
    pub(super) fn sets(&mut self) -> &KeywordSetList {
        if self.list.is_none() {
            self.list = Some(self.store.list());
            self.list_version = self.list_version.wrapping_add(1);
        }
        self.list.as_ref().expect("keyword sets loaded")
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
    fn cached_slots(
        &mut self,
        instance_id: u64,
        keywords_revision: u64,
        keywords: &[ListedKeyword],
        recent: &[i64],
    ) -> &[Slot; SLOTS] {
        let is_named_set = matches!(self.shown, Shown::Set(_));
        let needs_set_load = is_named_set && self.list.is_none();
        let expected_list_version = is_named_set.then_some(self.list_version);
        let valid = !needs_set_load
            && self.slots_cache.as_ref().is_some_and(|c| {
                c.instance_id == instance_id
                    && c.keywords_revision == keywords_revision
                    && c.list_version == expected_list_version
                    && c.shown == self.shown
            });
        if !valid {
            let slots = self.compute_slots(keywords, recent);
            self.slots_cache = Some(SlotsCache {
                instance_id,
                keywords_revision,
                list_version: is_named_set.then_some(self.list_version),
                shown: self.shown.clone(),
                slots,
            });
            #[cfg(test)]
            {
                self.slots_rebuilds += 1;
            }
        }
        &self
            .slots_cache
            .as_ref()
            .expect("slots cache populated")
            .slots
    }
    fn compute_slots(&mut self, keywords: &[ListedKeyword], recent: &[i64]) -> [Slot; SLOTS] {
        let mut slots: [Slot; SLOTS] = std::array::from_fn(|_| Slot::Empty);
        match self.typed_slots() {
            None => {
                if !recent.is_empty() {
                    let by_id: HashMap<i64, &ListedKeyword> =
                        keywords.iter().map(|k| (k.id, k)).collect();
                    // The latest three on the top row, as Lightroom lays them.
                    for (i, id) in recent.iter().enumerate() {
                        if let Some(&slot) = KEYPAD.get(i) {
                            let (label, typeable) =
                                shortest_label_with_index(keywords, &by_id, *id);
                            slots[slot] = Slot::Keyword {
                                label,
                                id: *id,
                                typeable,
                            };
                        }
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
                    // From the keywords read, not the catalog.
                    let found = crate::catalog::find_typed_keyword(keywords, &path);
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
}

impl<
    C: std::ops::DerefMut<Target = super::LibraryCore>,
    U: std::ops::DerefMut<Target = super::LibraryUi>,
> super::LibraryHost<C, U>
{
    /// The nine slots as they are now.
    pub(super) fn keyword_slots(&mut self) -> &[Slot; SLOTS] {
        let instance_id = self.core.instance_id;
        let keywords_revision = self.core.session.keywords_revision();
        let keywords = self.core.session.keywords();
        let recent = self.core.session.recent_keywords();
        self.ui
            .keyword_sets
            .cached_slots(instance_id, keywords_revision, keywords, recent)
    }
    /// Clicks slot `slot` (0 to 8) for the photos the Keywording panel edits.
    pub(in crate::app) fn click_keyword_slot(&mut self, slot: usize) {
        self.sync_fields();
        let targets = self.ui.fields.targets.clone();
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
        let all = id.and_then(|id| self.ui.fields.keyword_state(id)) == Some(true);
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
        self.ui.keyword_sets.step(forward);
        let title = self.ui.keyword_sets.title();
        self.messages.note(format!("Keyword Set: {title}"));
    }
    /// The Keyword Set section, under the keyword field: the set's menu,
    /// then its nine keywords as a keypad of even tiles.
    pub(super) fn keyword_set_section(&mut self, ui: &mut egui::Ui) {
        let palette = theme::palette(ui.ctx());
        ui.add_space(space::M);
        ui.label(
            egui::RichText::new("Keyword Set")
                .size(text::SMALL)
                .color(palette.tone(Tone::SOFT)),
        );
        ui.add_space(space::XS);
        ui.horizontal(|ui| self.keyword_set_menu(ui));
        ui.add_space(space::S);
        let instance_id = self.core.instance_id;
        let keywords_revision = self.core.session.keywords_revision();
        let keywords = self.core.session.keywords();
        let recent = self.core.session.recent_keywords();
        let lib_ui = &mut *self.ui;
        let slots =
            lib_ui
                .keyword_sets
                .cached_slots(instance_id, keywords_revision, keywords, recent);
        let enabled = !lib_ui.fields.targets.is_empty();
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
                Slot::Empty => ("", None),
                Slot::Typed { label, found, .. } => (label.as_str(), *found),
                Slot::Keyword { label, id, .. } => (label.as_str(), Some(*id)),
            };
            let state = id.and_then(|id| lib_ui.fields.keyword_state(id));
            if keyword_tile(ui, rect, slot, label, state, enabled).is_some_and(|r| r.clicked()) {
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
        let title = self.ui.keyword_sets.title();
        crate::app::ui::widgets::named_menu(
            crate::app::ui::widgets::dropdown(ui, "keyword-set")
                .width(ui.available_width())
                .height(size::MENU * 16.)
                .selected_text(&title)
                .show_ui(ui, |ui| {
                    let sets: Vec<KeywordSet> = self.ui.keyword_sets.sets().sets.clone();
                    let current = self.ui.keyword_sets.set();
                    let edited = matches!(self.ui.keyword_sets.shown, Shown::Edited { .. });
                    if ui
                        .selectable_label(
                            self.ui.keyword_sets.shown == Shown::Recent,
                            "Recent Keywords",
                        )
                        .clicked()
                    {
                        self.ui.keyword_sets.shown = Shown::Recent;
                    }
                    ui.separator();
                    if edited {
                        ui.add_enabled(false, egui::Button::selectable(true, &title));
                        ui.separator();
                    }
                    for set in &sets {
                        let on = self.ui.keyword_sets.shown == Shown::Set(set.name.clone());
                        if ui.selectable_label(on, &set.name).clicked() {
                            self.ui.keyword_sets.shown = Shown::Set(set.name.clone());
                        }
                    }
                    ui.separator();
                    if ui.button("New Keyword Set…").clicked() {
                        self.ui.keyword_sets.dialog = Some(Dialog::New {
                            name: String::new(),
                            focused: false,
                            slots: Box::default(),
                        });
                    }
                    if ui.button("Save Current Settings as New Preset…").clicked() {
                        self.ui.keyword_sets.dialog = Some(Dialog::SaveAs {
                            name: String::new(),
                            focused: false,
                        });
                    }
                    if let Some(set) = &current {
                        let lightroom = "Lightroom's own set: RAWmakase never changes it";
                        if edited {
                            if ui.button(format!("Update Preset “{}”", set.name)).clicked() {
                                let typed = slot_texts(self.keyword_slots());
                                self.save_keyword_set(&set.name, &typed, true);
                            }
                        } else {
                            let own = set.origin == Origin::Own;
                            if ui
                                .add_enabled(
                                    own,
                                    egui::Button::new(format!("Delete preset “{}”…", set.name)),
                                )
                                .on_disabled_hover_text(lightroom)
                                .clicked()
                            {
                                self.ui.keyword_sets.dialog =
                                    Some(Dialog::Delete(set.name.clone()));
                            }
                            if ui
                                .add_enabled(
                                    own,
                                    egui::Button::new(format!("Rename preset “{}”…", set.name)),
                                )
                                .on_disabled_hover_text(lightroom)
                                .clicked()
                            {
                                self.ui.keyword_sets.dialog = Some(Dialog::Rename {
                                    from: set.name.clone(),
                                    name: set.name.clone(),
                                    focused: false,
                                });
                            }
                        }
                    }
                    ui.separator();
                    if ui.button("Edit Set…").clicked() {
                        let typed = slot_texts(self.keyword_slots());
                        self.ui.keyword_sets.dialog = Some(Dialog::Edit(typed));
                    }
                }),
            "Keyword Set",
        );
    }
    /// Saves `slots` as set `name`, replacing RAWmakase's own of that name
    /// when `replace`, and shows it.
    fn save_keyword_set(&mut self, name: &str, slots: &[String; SLOTS], replace: bool) {
        match self.ui.keyword_sets.store.save(name, slots, replace) {
            Ok(_) => {
                self.ui.keyword_sets.invalidate_sets();
                self.ui.keyword_sets.shown = Shown::Set(name.trim().to_string());
                self.messages
                    .done(format!("Keyword set {} saved", name.trim()));
            }
            Err(e) => self.messages.fail(format!("Keyword set not saved: {e:#}")),
        }
    }
    /// The section's window, while one is open.
    pub(in crate::app) fn keyword_set_window(&mut self, ctx: &egui::Context) {
        let palette = theme::palette(ctx);
        let Some(dialog) = &mut self.ui.keyword_sets.dialog else {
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
                        ui.label(format!("Delete the preset named “{name}”?"));
                        ui.label(
                            egui::RichText::new("This operation cannot be undone.")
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
                        if ui.button("Cancel").clicked() {
                            done = Some(false);
                        }
                    });
                });
            });
        if response.should_close() {
            done = Some(false);
        }
        if done == Some(true) {
            let dialog = self.ui.keyword_sets.dialog.take();
            self.finish_keyword_set_dialog(dialog);
        } else if done == Some(false) {
            self.ui.keyword_sets.dialog = None;
        }
    }
    fn finish_keyword_set_dialog(&mut self, dialog: Option<Dialog>) {
        match dialog {
            Some(Dialog::SaveAs { name, .. }) => {
                let slots = slot_texts(self.keyword_slots());
                self.save_keyword_set(&name, &slots, false);
            }
            Some(Dialog::Rename { from, name, .. }) => {
                match self.ui.keyword_sets.store.rename(&from, &name) {
                    Ok(()) => {
                        self.ui.keyword_sets.invalidate_sets();
                        self.ui.keyword_sets.shown = Shown::Set(name.trim().to_string());
                    }
                    Err(e) => self
                        .messages
                        .fail(format!("Keyword set not renamed: {e:#}")),
                }
            }
            Some(Dialog::Delete(name)) => match self.ui.keyword_sets.store.delete(&name) {
                Ok(()) => {
                    self.ui.keyword_sets.invalidate_sets();
                    // Lightroom's or the built-in set of that name, if any, or
                    // Recent Keywords.
                    let left = self.ui.keyword_sets.sets().get(&name).is_some();
                    self.ui.keyword_sets.shown = if left {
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
                let set = self.ui.keyword_sets.set();
                self.ui.keyword_sets.shown = match set {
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
    ui.label(
        egui::RichText::new(
            "One keyword in each slot, typed as in the Keywording panel: Child < Parent.",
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
    Some(response.on_hover_text(format!(
        "{label}{} · ⌥{}",
        match state {
            Some(true) => ": remove it from the selected photos",
            Some(false) => ": some selected photos have it; add it to all",
            None if enabled => "",
            None => " (select photos to add it)",
        },
        slot + 1
    )))
}

impl<C: std::ops::Deref<Target = super::LibraryCore>, U: std::ops::Deref<Target = super::LibraryUi>>
    super::LibraryHost<C, U>
{
    /// Whether one of the section's windows is open.
    pub(in crate::app) fn keyword_set_dialog_open(&self) -> bool {
        self.ui.keyword_sets.dialog.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shortest_label(keywords: &[ListedKeyword], id: i64) -> (String, bool) {
        let by_id: HashMap<i64, &ListedKeyword> = keywords.iter().map(|k| (k.id, k)).collect();
        shortest_label_with_index(keywords, &by_id, id)
    }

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
        let data = crate::environment::data_dir();
        let keyword_sets = e.core.keyword_sets().clone();
        let library = e.library_host().unwrap();
        // A list read before the catalog's libraries arrive is read again.
        library.ui.keyword_sets.store = KeywordSets::default();
        let built_in = library.ui.keyword_sets.sets().sets.len();
        let own = KeywordSets {
            dir: Some(d.path().join("own")),
            lightroom: None,
        };
        own.save("Studio", &Default::default(), false)?;
        library.ui.keyword_sets.set_store(own);
        assert_eq!(library.ui.keyword_sets.sets().sets.len(), built_in + 1);
        // The editor's own, in its data folder.
        library.ui.keyword_sets.set_store(keyword_sets);
        assert_eq!(
            library.ui.keyword_sets.store.dir,
            Some(data.join("Keyword Sets"))
        );
        Ok(())
    }

    #[test]
    fn a_new_keyword_set_is_saved_as_typed_and_shown() -> anyhow::Result<()> {
        let (d, mut e, _) = crate::app::testing::editor_with_catalog(&["a.RAF"])?;
        let mut library = e.library_host().unwrap();
        library.ui.keyword_sets.store = KeywordSets {
            dir: Some(d.path().join("own")),
            lightroom: None,
        };
        let mut slots: Box<[String; SLOTS]> = Box::default();
        slots[6] = " Studio < Places ".into();
        library.ui.keyword_sets.dialog = Some(Dialog::New {
            name: " Studio ".into(),
            focused: true,
            slots,
        });
        let dialog = library.ui.keyword_sets.dialog.take();
        library.finish_keyword_set_dialog(dialog);
        assert_eq!(library.ui.keyword_sets.shown, Shown::Set("Studio".into()));
        let set = library.ui.keyword_sets.set().unwrap();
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

    #[test]
    fn drawing_keyword_set_section_across_frames_reuses_cached_slots() -> anyhow::Result<()> {
        let (_d, mut e, ids) = crate::app::testing::editor_with_catalog(&["a.RAF"])?;
        let mut library = e.library_host().unwrap();
        library.edit_descriptive(
            &ids,
            DescriptiveEdit::AddKeywords(vec![
                vec!["France".into(), "Paris".into()],
                vec!["Texas".into(), "Paris".into()],
            ]),
        )?;
        library.select(Some(ids[0]));
        library.sync_fields();
        let ctx = egui::Context::default();
        for _ in 0..3 {
            let mut output = ctx.run_ui(Default::default(), |ui| {
                ui.set_width(260.);
                library.keyword_set_section(ui);
            });
            output.textures_delta.clear();
        }
        assert_eq!(library.ui.keyword_sets.slots_rebuilds, 1);

        // Non-keyword catalog writes advance query_revision without rebuilding slots.
        library
            .session
            .set_ratings(&[(ids[0], 5, 1, String::new())])?;
        let mut output = ctx.run_ui(Default::default(), |ui| {
            ui.set_width(260.);
            library.keyword_set_section(ui);
        });
        output.textures_delta.clear();
        assert_eq!(library.ui.keyword_sets.slots_rebuilds, 1);

        // Adding a keyword advances keywords_revision and rebuilds once.
        library.edit_descriptive(
            &ids,
            DescriptiveEdit::AddKeywords(vec![vec!["Rome".into()]]),
        )?;
        for _ in 0..2 {
            let mut output = ctx.run_ui(Default::default(), |ui| {
                ui.set_width(260.);
                library.keyword_set_section(ui);
            });
            output.textures_delta.clear();
        }
        assert_eq!(library.ui.keyword_sets.slots_rebuilds, 2);
        assert!(matches!(
            &library.keyword_slots()[KEYPAD[0]],
            Slot::Keyword { label, typeable: true, .. } if label == "Rome"
        ));
        Ok(())
    }

    #[test]
    fn cached_slots_reuse_and_invalidate_on_state_changes() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let own = KeywordSets {
            dir: Some(dir.path().join("own")),
            lightroom: None,
        };
        let mut panel = KeywordSetPanel::default();
        panel.set_store(own.clone());

        let mut list = vec![
            keyword(1, "France", None),
            keyword(2, "Paris", Some(1)),
            keyword(3, "Rome", None),
        ];
        let recent = vec![2, 3];

        // Recent Keywords builds once and reuses across repeated calls.
        let first = panel.cached_slots(1, 1, &list, &recent).clone();
        assert_eq!(panel.slots_rebuilds, 1);
        assert_eq!(panel.cached_slots(1, 1, &list, &recent), &first);
        assert_eq!(panel.slots_rebuilds, 1);
        assert!(matches!(
            &first[KEYPAD[0]],
            Slot::Keyword { label, id: 2, typeable: true } if label == "Paris"
        ));

        // Lazily loading the set list while on Recent does not invalidate Recent slots.
        let _ = panel.sets();
        assert_eq!(panel.cached_slots(1, 1, &list, &recent), &first);
        assert_eq!(panel.slots_rebuilds, 1);

        // Bumping keywords_revision reflects a new duplicate disambiguating "Paris".
        list.push(keyword(4, "Texas", None));
        list.push(keyword(5, "Paris", Some(4)));
        let updated = panel.cached_slots(1, 2, &list, &recent).clone();
        assert_eq!(panel.slots_rebuilds, 2);
        assert!(matches!(
            &updated[KEYPAD[0]],
            Slot::Keyword { label, id: 2, typeable: true } if label == "Paris < France"
        ));

        // Switching library instance invalidates even when keywords_revision matches.
        let other = vec![keyword(9, "Solo", None)];
        let switched = panel.cached_slots(2, 2, &other, &[9]).clone();
        assert_eq!(panel.slots_rebuilds, 3);
        assert!(matches!(
            &switched[KEYPAD[0]],
            Slot::Keyword { label, id: 9, typeable: true } if label == "Solo"
        ));

        // Switching to a named set resolves typed keywords and caches them.
        let mut custom: [String; SLOTS] = Default::default();
        custom[0] = "Rome".into();
        own.save("Trip", &custom, false)?;
        panel.invalidate_sets();
        panel.shown = Shown::Set("Trip".into());
        let set_slots = panel.cached_slots(1, 2, &list, &recent).clone();
        assert_eq!(panel.slots_rebuilds, 4);
        assert!(matches!(
            &set_slots[0],
            Slot::Typed { label, found: Some(3), .. } if label == "Rome"
        ));
        assert_eq!(panel.cached_slots(1, 2, &list, &recent), &set_slots);
        assert_eq!(panel.slots_rebuilds, 4);

        // Updating the set under the same name invalidates and reflects new slots.
        custom[0] = "France".into();
        own.save("Trip", &custom, true)?;
        panel.invalidate_sets();
        let replaced = panel.cached_slots(1, 2, &list, &recent).clone();
        assert_eq!(panel.slots_rebuilds, 5);
        assert!(matches!(
            &replaced[0],
            Slot::Typed { label, found: Some(1), .. } if label == "France"
        ));

        // Switching to Edited invalidates and picks up the edited slot text.
        let mut edited: [String; SLOTS] = Default::default();
        edited[0] = "Missing".into();
        panel.shown = Shown::Edited {
            from: Some("Trip".into()),
            slots: Box::new(edited),
        };
        let edited_slots = panel.cached_slots(1, 2, &list, &recent).clone();
        assert_eq!(panel.slots_rebuilds, 6);
        assert!(matches!(
            &edited_slots[0],
            Slot::Typed { label, found: None, .. } if label == "Missing"
        ));
        // Creating the missing keyword (bumping keywords_revision) resolves `found`.
        list.push(keyword(6, "Missing", None));
        let resolved = panel.cached_slots(1, 3, &list, &recent).clone();
        assert_eq!(panel.slots_rebuilds, 7);
        assert!(matches!(
            &resolved[0],
            Slot::Typed { label, found: Some(6), .. } if label == "Missing"
        ));

        // Changing store invalidates a named set even if shown stays the same name.
        panel.shown = Shown::Set("Outdoor Photography".into());
        let built_in_slots = panel.cached_slots(1, 3, &list, &recent).clone();
        assert_eq!(panel.slots_rebuilds, 8);
        let dir2 = tempfile::tempdir()?;
        let own2 = KeywordSets {
            dir: Some(dir2.path().join("own")),
            lightroom: None,
        };
        let mut override_slots: [String; SLOTS] = Default::default();
        override_slots[0] = "Rome".into();
        own2.save("Outdoor Photography", &override_slots, false)?;
        panel.set_store(own2);
        let overridden = panel.cached_slots(1, 3, &list, &recent).clone();
        assert_eq!(panel.slots_rebuilds, 9);
        assert_ne!(overridden, built_in_slots);
        assert!(matches!(
            &overridden[0],
            Slot::Typed { label, found: Some(3), .. } if label == "Rome"
        ));
        Ok(())
    }
}
