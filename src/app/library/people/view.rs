//! The People view, as Lightroom Classic's: a page of round face tiles, named people
//! first by name, then the unnamed groups biggest first. Clicking an unnamed tile (or
//! Enter on it) puts a name field under it at once; a name a person has already joins
//! it to them. Clicking a named person opens their page: their name, edited where it
//! is by clicking it, their faces, the faces suggested for them to confirm or reject,
//! and their photos. Right-clicking a tile offers the same. An unnamed group has no
//! page: what a page holds (a person's faces, suggestions for them, their photos by
//! their keyword) is a person's, so a group gets one once named, which is one click and
//! a name away.
use super::super::{Action, LibraryCore, LibraryHost, LibraryUi};
use crate::app::shell::frame_keys::FrameKeys;
use crate::app::ui::design::{Tone, space, text};
use crate::app::ui::icons::{self, Icon};
use crate::app::ui::theme;
use crate::app::ui::widgets::plural;
use crate::catalog::{FaceId, FaceState, PersonId, PhotoId, StoredFace};
use crate::catalog_session::PeopleEdit;
use eframe::egui::{self, Color32, Sense, Vec2};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::DerefMut;

/// A tile's face, across, at 1x.
const TILE: f32 = 150.;
/// A face's on a person's page.
const SMALL: f32 = 96.;
/// Between tiles.
const GAP: f32 = 28.;

/// How named people are ordered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Sort {
    #[default]
    Name,
    Photos,
}

/// What the view shows and what is being typed.
#[derive(Default)]
pub(in crate::app::library) struct State {
    search: String,
    sort: Sort,
    show_hidden: bool,
    /// The person whose page is open.
    pub(super) person: Option<PersonId>,
    /// The unnamed group being named, the name typed, and the group's faces when
    /// the field was first drawn: the name goes to those still in it, not to a face
    /// grouping put in it meanwhile.
    naming: Option<(i64, String, Option<Vec<FaceId>>)>,
    /// The person being renamed, and the name typed.
    renaming: Option<(PersonId, String)>,
    /// The field naming or renaming was just opened: it takes the focus, its text
    /// selected.
    fresh: bool,
    /// Faces chosen on a person's page, or unnamed groups in the overview.
    selection: Selection,
    /// The name typed for the groups chosen, while its field is open, and their faces
    /// when it was first drawn, as for [`Self::naming`].
    naming_chosen: Option<(String, Option<Vec<FaceId>>)>,
    /// The photos of the import whose faces the view shows alone, from the offer to
    /// name them, until Show Everyone or the view is left.
    only: Option<HashSet<PhotoId>>,
}

impl State {
    /// Shows everyone again, not only the faces of an import.
    pub(in crate::app::library) fn show_everyone(&mut self) {
        self.only = None;
    }
}

#[cfg(test)]
impl State {
    /// `typed` in Search People.
    pub(super) fn search_for_tests(&mut self, typed: &str) {
        self.search = typed.to_string();
    }
    /// Group `group` being named, `typed` so far.
    pub(super) fn naming_for_shot(&mut self, group: i64, typed: &str) {
        self.naming = Some((group, typed.to_string(), None));
    }
    /// Person `person` being renamed, `typed` so far.
    pub(super) fn renaming_for_shot(&mut self, person: PersonId, typed: &str) {
        self.renaming = Some((person, typed.to_string()));
    }
    /// Faces `ids` chosen among the suggestions, or among the confirmed faces.
    pub(super) fn choose_faces_for_shot(&mut self, suggested: bool, ids: &[FaceId]) {
        let section = if suggested {
            Section::Suggested
        } else {
            Section::Confirmed
        };
        let ids: Vec<i64> = ids.iter().map(|f| f.0).collect();
        self.selection.all(section, &ids);
    }
    /// Groups `ids` chosen, and `typed` in their name field.
    pub(super) fn choose_groups_for_shot(&mut self, ids: &[i64], typed: &str) {
        self.selection.all(Section::Groups, ids);
        self.naming_chosen = Some((typed.to_string(), None));
    }
    /// What is typed in a group's name field, while one is open.
    pub(super) fn naming_text(&self) -> Option<&str> {
        self.naming.as_ref().map(|(_, n, _)| n.as_str())
    }
    /// What is typed in a person's name field on their page, while it is open.
    pub(super) fn renaming_text(&self) -> Option<&str> {
        self.renaming.as_ref().map(|(_, n)| n.as_str())
    }
}

/// The area a dragged tile's face follows the pointer in.
pub(super) fn dragging_id() -> egui::Id {
    egui::Id::new("people-dragging")
}

/// A dragged face's size, across: smaller than a tile, as a thumbnail held.
const DRAGGED: f32 = 96.;

/// The id of a tile's face, which takes clicks and the keyboard's focus.
pub(super) fn tile_id(person: Option<PersonId>, group: Option<i64>) -> egui::Id {
    egui::Id::new(("people-tile-face", person, group))
}

/// What a selection is of: the faces suggested for a person, those confirmed theirs,
/// or the overview's unnamed groups. One section's at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    Suggested,
    Confirmed,
    Groups,
}

/// Faces (by id) or groups chosen, as Library's grid chooses photos: a click chooses
/// one, Shift a range from the last chosen, Cmd adds or takes one away.
#[derive(Default)]
struct Selection {
    section: Option<Section>,
    ids: BTreeSet<i64>,
    anchor: Option<i64>,
}

impl Selection {
    /// A click on `id` of `section`, whose ids are `order`, with `modifiers` held.
    fn click(&mut self, section: Section, order: &[i64], id: i64, modifiers: egui::Modifiers) {
        if self.section != Some(section) {
            *self = Self {
                section: Some(section),
                ..Self::default()
            };
        }
        let at = |x: i64| order.iter().position(|o| *o == x);
        match (modifiers.shift, self.anchor.and_then(at), at(id)) {
            (true, Some(a), Some(b)) => {
                self.ids = order[a.min(b)..=a.max(b)].iter().copied().collect();
            }
            _ if modifiers.command => {
                if !self.ids.remove(&id) {
                    self.ids.insert(id);
                }
                self.anchor = Some(id);
            }
            _ => {
                self.ids = BTreeSet::from([id]);
                self.anchor = Some(id);
            }
        }
    }
    /// Every one of `section`.
    fn all(&mut self, section: Section, order: &[i64]) {
        *self = Self {
            section: Some(section),
            ids: order.iter().copied().collect(),
            anchor: order.first().copied(),
        };
    }
    /// What is chosen of `section`.
    fn of(&self, section: Section) -> Vec<i64> {
        if self.section == Some(section) {
            self.ids.iter().copied().collect()
        } else {
            Vec::new()
        }
    }
    fn has(&self, section: Section, id: i64) -> bool {
        self.section == Some(section) && self.ids.contains(&id)
    }
    /// Keeps of `section` only what is shown of it, `shown`: what a search, Undo or
    /// grouping took away is no longer chosen.
    fn keep(&mut self, section: Section, shown: &[i64]) {
        if self.section != Some(section) {
            return;
        }
        // Run twice a frame, over every face a person's page shows.
        let shown: HashSet<i64> = shown.iter().copied().collect();
        self.ids.retain(|id| shown.contains(id));
        if self.anchor.is_some_and(|a| !shown.contains(&a)) {
            self.anchor = None;
        }
        if self.ids.is_empty() {
            *self = Self::default();
        }
    }
}

/// One tile: a person or an unnamed group.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Tile {
    pub(super) person: Option<PersonId>,
    pub(super) group: Option<i64>,
    pub(super) name: String,
    pub(super) keyword: Option<i64>,
    pub(super) hidden: bool,
    pub(super) photos: usize,
    /// The face shown.
    pub(super) cover: Option<FaceId>,
    /// Every face it stands for: a person's confirmed ones, a group's.
    pub(super) faces: Vec<FaceId>,
}

/// Something dragged in the view: an unnamed group with its faces when the drag
/// started, as for [`State::naming`], or a person.
#[derive(Clone, Debug, PartialEq)]
enum Dragged {
    Group(i64, Vec<FaceId>),
    Person(PersonId),
}

/// The faces of `seen` that are still in `now`: what a name typed or a group dragged
/// goes to.
fn still_in(seen: &[FaceId], now: &[FaceId]) -> Vec<FaceId> {
    let now: std::collections::HashSet<&FaceId> = now.iter().collect();
    seen.iter().filter(|f| now.contains(f)).copied().collect()
}

/// What a click in the view asks for, carried out once it is drawn.
#[derive(Debug, PartialEq)]
enum Do {
    Edit(PeopleEdit, String),
    Open(Option<PersonId>),
    Rename(PersonId, i64, String),
    /// Opens a person's page with their name in a field.
    StartRename(PersonId, String),
    Hide(PersonId, bool),
    ShowPhotos(i64),
    /// Leaves the faces of an import alone for everyone's.
    ShowEveryone,
}

/// The tiles of the overview: named people (by name, or by photos), then the unnamed
/// groups by photos, the biggest first. `search` keeps the named ones whose name
/// holds it, ignoring case.
pub(super) fn tiles(
    faces: &[StoredFace],
    people: &[crate::catalog::Person],
    sort: Sort,
    show_hidden: bool,
    search: &str,
) -> Vec<Tile> {
    let key = search.trim().to_lowercase();
    // Each person's confirmed faces, in one pass over the faces.
    let mut confirmed: HashMap<PersonId, Vec<&StoredFace>> = HashMap::new();
    for f in faces.iter().filter(|f| f.state == FaceState::Confirmed) {
        if let Some(person) = f.person {
            confirmed.entry(person).or_default().push(f);
        }
    }
    let mut named: Vec<Tile> = people
        .iter()
        .filter(|p| show_hidden || !p.hidden)
        .filter(|p| key.is_empty() || p.name.to_lowercase().contains(&key))
        .map(|p| {
            let mine = confirmed.remove(&p.id).unwrap_or_default();
            let best = mine
                .iter()
                .max_by(|a, b| a.pixels.total_cmp(&b.pixels).then(b.id.cmp(&a.id)))
                .map(|f| f.id);
            Tile {
                person: Some(p.id),
                group: None,
                name: p.name.clone(),
                keyword: Some(p.keyword),
                hidden: p.hidden,
                photos: p.photos,
                cover: p.cover.or(best),
                faces: mine.iter().map(|f| f.id).collect(),
            }
        })
        .collect();
    match sort {
        Sort::Name => named.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then(a.person.cmp(&b.person))
        }),
        Sort::Photos => named.sort_by(|a, b| {
            b.photos
                .cmp(&a.photos)
                .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        }),
    }
    named.extend(group_tiles(faces, search));
    named
}

/// The tiles of the unnamed groups, the biggest first; none while `search` holds
/// anything, as it keeps named people alone.
fn group_tiles(faces: &[StoredFace], search: &str) -> Vec<Tile> {
    let mut groups: BTreeMap<i64, Vec<&StoredFace>> = BTreeMap::new();
    if search.trim().is_empty() {
        for f in faces.iter().filter(|f| f.state != FaceState::Confirmed) {
            if let Some(group) = f.cluster {
                groups.entry(group).or_default().push(f);
            }
        }
    }
    let mut unnamed: Vec<Tile> = groups
        .into_iter()
        .map(|(group, members)| {
            let photos: BTreeSet<_> = members.iter().map(|f| f.photo).collect();
            let cover = members
                .iter()
                .max_by(|a, b| a.pixels.total_cmp(&b.pixels).then(b.id.cmp(&a.id)))
                .map(|f| f.id);
            Tile {
                person: None,
                group: Some(group),
                name: String::new(),
                keyword: None,
                hidden: false,
                photos: photos.len(),
                cover,
                faces: members.iter().map(|f| f.id).collect(),
            }
        })
        .collect();
    unnamed.sort_by(|a, b| b.photos.cmp(&a.photos).then(a.group.cmp(&b.group)));
    unnamed
}

/// "1 Photo", "12 Photos".
fn photos(n: usize) -> String {
    plural(n, "Photo", "Photos")
}

impl<C: DerefMut<Target = LibraryCore>, U: DerefMut<Target = LibraryUi>> LibraryHost<C, U> {
    /// The People view in place of the grid. `chrome` is whether its bars are drawn.
    pub(in crate::app::library) fn people_view(
        &mut self,
        ui: &mut egui::Ui,
        chrome: bool,
    ) -> Action {
        let palette = theme::palette(ui.ctx());
        let mut todo = Vec::new();
        if chrome {
            egui::Panel::bottom("library-people-toolbar")
                .frame(egui::Frame::new().fill(palette.photo_backdrop()))
                .show_separator_line(false)
                .show(ui, |ui| {
                    egui::Frame::new()
                        .fill(palette.tone(Tone::FIELD))
                        .inner_margin(crate::app::ui::design::inset::BAR)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| self.view_buttons(ui));
                        });
                });
        }
        egui::Frame::new()
            .fill(palette.photo_backdrop())
            .inner_margin(egui::Margin::same(space::XXL as i8))
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                match self.ui.people.view.person {
                    Some(person) => self.person_page(ui, person, &mut todo),
                    None => self.overview(ui, &mut todo),
                }
            });
        for d in todo {
            self.people_do(d);
        }
        Action::None
    }

    /// Over the Library's photos once the faces of the last Import Photos are found
    /// and grouped, while naming after an import is on: how many of its photos have
    /// faces, Name People… (the People view with those faces alone) and Not Now.
    pub(in crate::app::library) fn people_offer_bar(&mut self, ui: &mut egui::Ui) {
        let Some(photos) = self.people_offer() else {
            return;
        };
        let palette = theme::palette(ui.ctx());
        let mut answer = None;
        // Flush with the bar under it, as the filter bar's own lines are.
        let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.);
        egui::Frame::new()
            .fill(palette.tone(Tone::FIELD))
            .inner_margin(crate::app::ui::design::inset::BAR)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().interact_size.y = crate::app::ui::design::size::CONTROL;
                let row = Vec2::new(ui.available_width(), crate::app::ui::design::size::CONTROL);
                let centred = egui::Layout::left_to_right(egui::Align::Center);
                ui.allocate_ui_with_layout(row, centred, |ui| {
                    let (icon, _) = ui.allocate_exact_size(Vec2::splat(18.), Sense::hover());
                    icons::paint_at(
                        ui.painter(),
                        Icon::People,
                        icon.center(),
                        16.,
                        palette.tone(Tone::STRONG),
                    );
                    ui.label(
                        egui::RichText::new(format!(
                            "Faces found in {} of the last import.",
                            plural(photos, "photo", "photos")
                        ))
                        .color(palette.tone(Tone::STRONG)),
                    );
                    ui.add_space(space::L);
                    if ui
                        .button("Name People…")
                        .on_hover_text("The People view, with the faces of this import alone")
                        .clicked()
                    {
                        answer = Some(true);
                    }
                    if ui.button("Not Now").clicked() {
                        answer = Some(false);
                    }
                });
            });
        ui.spacing_mut().item_spacing.y = gap;
        match answer {
            Some(true) => self.name_imported_people(),
            Some(false) => drop(self.take_people_offer()),
            None => {}
        }
    }

    /// The People view with the faces of the last import alone, from its offer.
    pub(in crate::app::library) fn name_imported_people(&mut self) {
        let Some(photos) = self.take_people_offer() else {
            return;
        };
        self.open_people();
        let view = &mut self.ui.people.view;
        view.person = None;
        view.selection = Selection::default();
        view.naming = None;
        // A search left typed would hide the import's groups.
        view.search.clear();
        view.only = Some(photos);
    }

    fn people_do(&mut self, d: Do) {
        match d {
            Do::Edit(edit, summary) => {
                self.change_people(edit, &summary);
                self.ui.people.view.selection = Selection::default();
            }
            Do::Open(person) => {
                self.ui.people.view.person = person;
                self.ui.people.view.selection = Selection::default();
                self.ui.people.view.naming = None;
            }
            Do::StartRename(person, name) => {
                self.ui.people.view.person = Some(person);
                self.ui.people.view.selection = Selection::default();
                self.ui.people.view.renaming = Some((person, name));
                self.ui.people.view.fresh = true;
            }
            Do::Rename(_, keyword, name) => {
                self.edit_keyword_list(
                    crate::catalog_session::KeywordListEdit::Rename { id: keyword, name },
                    "Rename Person",
                );
            }
            Do::Hide(person, hidden) => {
                if let Err(e) = self.hide_person(person, hidden) {
                    self.messages.fail(format!("Person not hidden: {e:#}"));
                }
            }
            Do::ShowEveryone => self.ui.people.view.show_everyone(),
            Do::ShowPhotos(keyword) => {
                self.close_people_view();
                self.show_keyword(keyword);
            }
        }
    }

    /// The overview's tiles: as sorted, searched and shown hidden, and only those of
    /// the import it shows alone, if any.
    fn shown_tiles(&mut self) -> Vec<Tile> {
        let view = &self.ui.people.view;
        let (sort, hidden, search) = (view.sort, view.show_hidden, view.search.clone());
        let only = view.only.clone();
        let data = self.people_data();
        let mut shown = tiles(&data.faces, &data.people, sort, hidden, &search);
        if let Some(photos) = &only {
            let import = Import::of(&data.faces, photos);
            shown.retain(|t| import.shows(t));
        }
        shown
    }

    /// The unnamed groups the overview shows, for the tests.
    #[cfg(test)]
    pub(in crate::app::library) fn overview_groups_for_tests(&mut self) -> Vec<i64> {
        self.shown_tiles().iter().filter_map(|t| t.group).collect()
    }

    /// The page of every person and unnamed group.
    fn overview(&mut self, ui: &mut egui::Ui, todo: &mut Vec<Do>) {
        let palette = theme::palette(ui.ctx());
        let on = self.finds_people();
        let progress = self.people_progress();
        let models = self.face_models_installed();
        let search = self.ui.people.view.search.clone();
        let only = self.ui.people.view.only.clone();
        let tiles = self.shown_tiles();
        let data = self.people_data();
        let faces: HashMap<FaceId, StoredFace> =
            data.faces.iter().map(|f| (f.id, f.clone())).collect();
        let named_people: Vec<(PersonId, String, usize)> = data
            .people
            .iter()
            .map(|p| (p.id, p.name.clone(), p.photos))
            .collect();
        let groups: Vec<i64> = tiles.iter().filter_map(|t| t.group).collect();
        self.ui.people.view.selection.keep(Section::Groups, &groups);
        // The title, the search and the menu.
        ui.horizontal(|ui| {
            let (icon, _) = ui.allocate_exact_size(Vec2::splat(26.), Sense::hover());
            icons::paint_at(
                ui.painter(),
                Icon::People,
                icon.center(),
                22.,
                palette.tone(Tone::STRONG),
            );
            ui.label(
                egui::RichText::new("People")
                    .size(text::TITLE)
                    .color(palette.tone(Tone::STRONG)),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let more = ui
                    .add(egui::Button::new("…").frame(false))
                    .on_hover_text("Sort and show");
                egui::Popup::menu(&more).show(|ui| {
                    ui.label(egui::RichText::new("Sort").small());
                    ui.radio_value(&mut self.ui.people.view.sort, Sort::Name, "By Name");
                    ui.radio_value(
                        &mut self.ui.people.view.sort,
                        Sort::Photos,
                        "By Number of Photos",
                    );
                    ui.separator();
                    ui.checkbox(&mut self.ui.people.view.show_hidden, "Show Hidden People");
                    ui.checkbox(
                        &mut self.ui.people.show_boxes,
                        "Always Show Faces in the Loupe",
                    );
                });
                ui.add_space(space::L);
                ui.allocate_ui(Vec2::new(240., 28.), |ui| {
                    crate::app::ui::widgets::search_field(
                        ui,
                        &mut self.ui.people.view.search,
                        "Search People",
                    );
                });
            });
        });
        if only.is_some() {
            import_line(ui, "The people in the last import.", todo);
        }
        ui.add_space(space::XL);
        if !on {
            ui.label(
                egui::RichText::new(
                    "Finding people is off for this catalog. Turn it on in Preferences › Catalog › People.",
                )
                .color(palette.tone(Tone::SECONDARY)),
            );
        } else if !models {
            ui.label(
                egui::RichText::new(
                    "The face models aren't downloaded yet: Preferences › Catalog › People.",
                )
                .color(palette.tone(Tone::SECONDARY)),
            );
        } else if let Some((done, total)) = progress {
            ui.label(
                egui::RichText::new(format!("Finding people · {} of {total}", done.min(total)))
                    .small()
                    .color(palette.tone(Tone::SECONDARY)),
            );
            ui.add_space(space::M);
        }
        if tiles.is_empty() {
            if on {
                ui.label(
                    egui::RichText::new(if !search.trim().is_empty() {
                        "No one of that name."
                    } else if only.is_some() {
                        "No one left to name in the last import."
                    } else if faces.is_empty() {
                        "No faces found yet."
                    } else if faces.values().all(|f| f.state == FaceState::Confirmed) {
                        "Everyone found is hidden. Show them with … › Show Hidden People."
                    } else {
                        // A face alone, or among few like it, is in no group; the
                        // Loupe still shows it.
                        "No groups yet. Faces are grouped once a few of one person are found."
                    })
                    .color(palette.tone(Tone::SECONDARY)),
                );
            }
            return;
        }
        self.chosen_groups_bar(ui, &tiles, todo);
        let ctx = ui.ctx().clone();
        egui::ScrollArea::vertical()
            .id_salt("people-overview")
            .auto_shrink(false)
            .show(ui, |ui| {
                let width = ui.available_width();
                let cell = TILE + GAP;
                let columns = ((width + GAP) / cell).floor().max(1.) as usize;
                for row in tiles.chunks(columns) {
                    let shown = row_shown(ui, TILE);
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = GAP;
                        for tile in row {
                            let cover = tile.cover.and_then(|id| faces.get(&id)).cloned();
                            let texture = cover
                                .as_ref()
                                .filter(|_| shown)
                                .and_then(|f| self.shown_crop(&ctx, f));
                            self.tile(ui, tile, texture, &named_people, &groups, todo);
                        }
                    });
                    ui.add_space(space::XL);
                }
            });
    }

    /// One round tile with its name and photo count; a person opens their page, a
    /// group's name is typed under it.
    fn tile(
        &mut self,
        ui: &mut egui::Ui,
        tile: &Tile,
        texture: Option<egui::TextureHandle>,
        named: &[(PersonId, String, usize)],
        groups: &[i64],
        todo: &mut Vec<Do>,
    ) {
        let palette = theme::palette(ui.ctx());
        ui.vertical(|ui| {
            ui.set_width(TILE);
            let dragged = match (tile.person, tile.group) {
                (Some(p), _) => Dragged::Person(p),
                (None, Some(g)) => Dragged::Group(g, tile.faces.clone()),
                _ => return,
            };
            // The face takes clicks, drags and the focus: one widget, so a click is
            // never taken by a drag area over it.
            let face = face_disc(
                ui,
                tile_id(tile.person, tile.group),
                texture.as_ref(),
                TILE,
                tile.hidden,
                Sense::click_and_drag(),
            );
            face.dnd_set_drag_payload(dragged.clone());
            // While dragged, a smaller face follows the pointer above everything.
            if face.dragged()
                && let Some(at) = ui.ctx().pointer_interact_pos()
            {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                egui::Area::new(dragging_id())
                    .order(egui::Order::Tooltip)
                    .fixed_pos(at - Vec2::splat(DRAGGED / 2.))
                    .interactable(false)
                    .show(ui.ctx(), |ui| {
                        face_disc(
                            ui,
                            dragging_id().with("face"),
                            texture.as_ref(),
                            DRAGGED,
                            tile.hidden,
                            Sense::hover(),
                        );
                    });
            }
            let label = match (tile.person, tile.hidden) {
                (Some(_), false) => format!("{}, {}", tile.name, photos(tile.photos)),
                (Some(_), true) => format!("{}, hidden, {}", tile.name, photos(tile.photos)),
                (None, _) => format!("Unnamed group, {}", photos(tile.photos)),
            };
            face.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label.clone())
            });
            let response = face.clone();
            // A group or another person dropped on a person is theirs.
            if let Some(person) = tile.person {
                let hovered = response
                    .dnd_hover_payload::<Dragged>()
                    .is_some_and(|d| *d != dragged);
                if hovered {
                    let rect = response.rect;
                    ui.painter().circle_stroke(
                        rect.center(),
                        TILE / 2. + 3.,
                        egui::Stroke::new(2., palette.accent()),
                    );
                }
                if let Some(payload) = response.dnd_release_payload::<Dragged>() {
                    match &*payload {
                        Dragged::Group(g, seen) if Some(*g) != tile.group => {
                            let faces = still_in(seen, &self.group_faces(*g));
                            if !faces.is_empty() {
                                todo.push(Do::Edit(
                                    PeopleEdit::Confirm(faces, person),
                                    format!("Name {}", tile.name),
                                ));
                            }
                        }
                        &Dragged::Person(from) if from != person => todo.push(Do::Edit(
                            PeopleEdit::Merge { from, into: person },
                            format!("Merge into {}", tile.name),
                        )),
                        _ => {}
                    }
                }
            }
            // A click, or Enter or Space with the face's focus, which egui counts as one.
            let clicked = face.clicked();
            // A hand that can take it: clicked, it is named; dragged, it is given.
            let face = face.on_hover_cursor(egui::CursorIcon::Grab);
            let mut name_it = false;
            face.context_menu(|ui| match tile.person {
                Some(person) => {
                    if ui.button("Rename…").clicked() {
                        todo.push(Do::StartRename(person, tile.name.clone()));
                        ui.close();
                    }
                }
                None => {
                    if ui.button("Name…").clicked() {
                        name_it = true;
                        ui.close();
                    }
                }
            });
            match tile.person {
                Some(person) => {
                    if clicked {
                        todo.push(Do::Open(Some(person)));
                    }
                    ui.vertical_centered(|ui| {
                        ui.label(
                            egui::RichText::new(&tile.name)
                                .size(text::LABEL)
                                .color(palette.tone(Tone::STRONG)),
                        );
                        ui.label(
                            egui::RichText::new(photos(tile.photos))
                                .small()
                                .color(palette.tone(Tone::SECONDARY)),
                        );
                    });
                }
                None => {
                    let group = tile.group.unwrap_or_default();
                    // With Shift or Cmd a click chooses groups, to name together.
                    let modifiers = ui.input(|i| i.modifiers);
                    if clicked && (modifiers.shift || modifiers.command) {
                        self.ui.people.view.selection.click(
                            Section::Groups,
                            groups,
                            group,
                            modifiers,
                        );
                        self.ui.people.view.naming = None;
                    }
                    if self.ui.people.view.selection.has(Section::Groups, group) {
                        ui.painter().circle_stroke(
                            face.rect.center(),
                            TILE / 2. + 3.,
                            egui::Stroke::new(2.5, palette.accent()),
                        );
                    }
                    let clicked = (clicked && !modifiers.shift && !modifiers.command) || name_it;
                    if clicked {
                        self.ui.people.view.selection = Selection::default();
                        self.ui.people.view.naming = Some((group, String::new(), None));
                        self.ui.people.view.fresh = true;
                    }
                    let view = &mut self.ui.people.view;
                    let naming = view.naming.as_mut().filter(|(g, _, _)| *g == group);
                    match naming {
                        Some((_, name, seen)) => {
                            let faces = still_in(
                                seen.get_or_insert_with(|| tile.faces.clone()),
                                &tile.faces,
                            );
                            let field = ui.add(
                                egui::TextEdit::singleline(name)
                                    .id(egui::Id::new(("people-name", group)))
                                    .hint_text("Who is this?")
                                    .desired_width(TILE),
                            );
                            if std::mem::take(&mut view.fresh) {
                                field.request_focus();
                            }
                            // People whose name starts as typed, to choose from: two of
                            // one name are told apart by their photos.
                            let typed = name.trim().to_lowercase();
                            let mut chosen = None;
                            let mut on_suggestion = false;
                            if !typed.is_empty() {
                                for (person, known, count) in named
                                    .iter()
                                    .filter(|(_, n, _)| n.to_lowercase().starts_with(&typed))
                                    .take(4)
                                {
                                    let button =
                                        ui.small_button(format!("{known} · {}", photos(*count)));
                                    // Pressed, it takes the focus from the field, and
                                    // is clicked only once let go.
                                    on_suggestion |= button.is_pointer_button_down_on();
                                    if button.clicked() {
                                        chosen = Some((*person, known.clone()));
                                    }
                                }
                            }
                            if let Some((person, known)) = chosen {
                                if !faces.is_empty() {
                                    todo.push(Do::Edit(
                                        PeopleEdit::Confirm(faces, person),
                                        format!("Name {known}"),
                                    ));
                                }
                                view.naming = None;
                                return;
                            }
                            // Enter names the group; Enter on no name, Escape or a
                            // click anywhere but on a suggestion closes the field.
                            if field.lost_focus() {
                                let entered = ui.input(|i| i.key_pressed(egui::Key::Enter));
                                let name = name.trim().to_string();
                                if entered && !name.is_empty() && !faces.is_empty() {
                                    todo.push(Do::Edit(
                                        PeopleEdit::Name(faces, name.clone()),
                                        format!("Name {name}"),
                                    ));
                                }
                                if entered || !on_suggestion {
                                    view.naming = None;
                                }
                            }
                        }
                        None => {
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    egui::RichText::new(photos(tile.photos))
                                        .small()
                                        .color(palette.tone(Tone::SECONDARY)),
                                );
                            });
                        }
                    }
                    let _ = face.on_hover_text("Click to name");
                }
            }
        });
    }

    /// Over the overview while unnamed groups are chosen: how many, and the field that
    /// names them together (Return opens it), as one step for Undo.
    fn chosen_groups_bar(&mut self, ui: &mut egui::Ui, tiles: &[Tile], todo: &mut Vec<Do>) {
        let chosen = self.ui.people.view.selection.of(Section::Groups);
        if chosen.is_empty() {
            self.ui.people.view.naming_chosen = None;
            return;
        }
        let faces: Vec<FaceId> = tiles
            .iter()
            .filter(|t| t.group.is_some_and(|g| chosen.contains(&g)))
            .flat_map(|t| t.faces.iter().copied())
            .collect();
        let palette = theme::palette(ui.ctx());
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(format!("{} groups chosen", chosen.len()))
                    .color(palette.tone(Tone::STRONG)),
            );
            let view = &mut self.ui.people.view;
            match &mut view.naming_chosen {
                Some((name, seen)) => {
                    let faces = still_in(seen.get_or_insert_with(|| faces.clone()), &faces);
                    let field = ui.add(
                        egui::TextEdit::singleline(name)
                            .id(egui::Id::new("people-name-chosen"))
                            .hint_text("Who are they?")
                            .desired_width(TILE * 1.5),
                    );
                    if std::mem::take(&mut view.fresh) {
                        field.request_focus();
                    }
                    if field.lost_focus() {
                        let typed = name.trim().to_string();
                        if ui.input(|i| i.key_pressed(egui::Key::Enter))
                            && !typed.is_empty()
                            && !faces.is_empty()
                        {
                            todo.push(Do::Edit(
                                PeopleEdit::Name(faces, typed.clone()),
                                format!("Name {typed}"),
                            ));
                        }
                        view.naming_chosen = None;
                    }
                }
                None => {
                    if ui.button("Name…").on_hover_text("Return").clicked() {
                        view.naming_chosen = Some((String::new(), Some(faces.clone())));
                        view.fresh = true;
                    }
                }
            }
            if ui.button("Clear").clicked() {
                self.ui.people.view.selection = Selection::default();
            }
        });
        ui.add_space(space::M);
    }

    /// The People view's keys (`Context::People`): Cmd+A chooses every face of a
    /// person's section (the suggestions first) or every unnamed group; Return
    /// confirms the faces chosen, or names the groups chosen; Delete says the faces
    /// chosen are not the person.
    pub(in crate::app::library) fn people_keys(&mut self, keys: &FrameKeys) {
        use crate::app::shell::commands::registry::bindings as b;
        let person = self.ui.people.view.person;
        let only = self.ui.people.view.only.clone();
        let (sections, name) = match person {
            Some(person) => {
                let data = self.people_data();
                // As the page shows them: an import's alone, when it shows one.
                let of = |state| -> Vec<i64> {
                    data.faces
                        .iter()
                        .filter(|f| f.person == Some(person) && f.state == state)
                        .filter(|f| only.as_ref().is_none_or(|p| p.contains(&f.photo)))
                        .map(|f| f.id.0)
                        .collect()
                };
                let name = data
                    .people
                    .iter()
                    .find(|p| p.id == person)
                    .map(|p| p.name.clone())
                    .unwrap_or_default();
                (
                    vec![
                        (Section::Suggested, of(FaceState::Suggested)),
                        (Section::Confirmed, of(FaceState::Confirmed)),
                    ],
                    name,
                )
            }
            None => {
                let search = self.ui.people.view.search.clone();
                let data = self.people_data();
                let import = only.as_ref().map(|p| Import::of(&data.faces, p));
                let groups = group_tiles(&data.faces, &search)
                    .iter()
                    .filter(|t| import.as_ref().is_none_or(|i| i.shows(t)))
                    .filter_map(|t| t.group)
                    .collect();
                (vec![(Section::Groups, groups)], String::new())
            }
        };
        for (section, shown) in &sections {
            self.ui.people.view.selection.keep(*section, shown);
        }
        if keys.take(&b::PEOPLE_SELECT_ALL).is_some() {
            let current = self.ui.people.view.selection.section;
            let pick = sections
                .iter()
                .find(|(s, ids)| Some(*s) == current && !ids.is_empty())
                .or_else(|| sections.iter().find(|(_, ids)| !ids.is_empty()));
            if let Some((section, ids)) = pick {
                self.ui.people.view.selection.all(*section, ids);
            }
        }
        let selection = &self.ui.people.view.selection;
        let chosen: Vec<FaceId> = selection
            .section
            .filter(|s| *s != Section::Groups)
            .map(|s| selection.of(s).into_iter().map(FaceId).collect())
            .unwrap_or_default();
        if keys.take(&b::PEOPLE_CONFIRM).is_some() {
            match (person, selection.section) {
                (Some(person), Some(Section::Suggested)) if !chosen.is_empty() => {
                    self.people_do(Do::Edit(
                        PeopleEdit::Confirm(chosen.clone(), person),
                        format!("Confirm {name}"),
                    ));
                }
                (None, Some(Section::Groups)) if !selection.ids.is_empty() => {
                    self.ui.people.view.naming_chosen = Some((String::new(), None));
                    self.ui.people.view.fresh = true;
                }
                _ => {}
            }
        }
        if keys.take(&b::PEOPLE_NOT_THEM).is_some()
            && let Some(person) = person
            && !chosen.is_empty()
        {
            self.people_do(Do::Edit(
                PeopleEdit::Reject(chosen, person),
                format!("Not {name}"),
            ));
        }
    }

    /// The faces of unnamed group `group`.
    fn group_faces(&mut self, group: i64) -> Vec<FaceId> {
        self.people_data()
            .faces
            .iter()
            .filter(|f| f.cluster == Some(group) && f.state != FaceState::Confirmed)
            .map(|f| f.id)
            .collect()
    }

    /// A person's page: their name, their faces and those suggested for them.
    fn person_page(&mut self, ui: &mut egui::Ui, person: PersonId, todo: &mut Vec<Do>) {
        let palette = theme::palette(ui.ctx());
        let ctx = ui.ctx().clone();
        let only = self.ui.people.view.only.clone();
        let data = self.people_data();
        let Some(who) = data.people.iter().find(|p| p.id == person).cloned() else {
            todo.push(Do::Open(None));
            return;
        };
        let mine: Vec<StoredFace> = data
            .faces
            .iter()
            .filter(|f| f.person == Some(person) && f.state == FaceState::Confirmed)
            .filter(|f| only.as_ref().is_none_or(|p| p.contains(&f.photo)))
            .cloned()
            .collect();
        let suggested: Vec<StoredFace> = data
            .faces
            .iter()
            .filter(|f| f.person == Some(person) && f.state == FaceState::Suggested)
            .filter(|f| only.as_ref().is_none_or(|p| p.contains(&f.photo)))
            .cloned()
            .collect();
        let ids = |faces: &[StoredFace]| faces.iter().map(|f| f.id.0).collect::<Vec<_>>();
        let selection = &mut self.ui.people.view.selection;
        selection.keep(Section::Suggested, &ids(&suggested));
        selection.keep(Section::Confirmed, &ids(&mine));
        ui.horizontal(|ui| {
            if ui
                .add(egui::Button::new("‹ People").frame(false))
                .on_hover_text("Back to everyone")
                .clicked()
            {
                todo.push(Do::Open(None));
            }
            ui.add_space(space::L);
            let fresh = std::mem::take(&mut self.ui.people.view.fresh);
            match &mut self.ui.people.view.renaming {
                Some((p, name)) if *p == person => {
                    let id = egui::Id::new(("people-rename", person));
                    let output = egui::TextEdit::singleline(name)
                        .id(id)
                        .font(egui::FontId::proportional(text::TITLE))
                        .desired_width(260.)
                        .show(ui);
                    let field = output.response;
                    if fresh {
                        // The name selected: what is typed takes its place.
                        field.request_focus();
                        let mut state = output.state;
                        state
                            .cursor
                            .set_char_range(Some(egui::text::CCursorRange::two(
                                egui::text::CCursor::new(0),
                                egui::text::CCursor::new(name.chars().count()),
                            )));
                        state.store(ui.ctx(), id);
                    }
                    if field.lost_focus() {
                        let typed = name.trim().to_string();
                        if ui.input(|i| i.key_pressed(egui::Key::Enter))
                            && !typed.is_empty()
                            && typed != who.name
                        {
                            todo.push(Do::Rename(person, who.keyword, typed));
                        }
                        self.ui.people.view.renaming = None;
                    }
                }
                _ => {
                    // The name is edited where it is.
                    let title = ui
                        .add(
                            egui::Label::new(
                                egui::RichText::new(&who.name)
                                    .size(text::TITLE)
                                    .color(palette.tone(Tone::STRONG)),
                            )
                            .sense(Sense::click()),
                        )
                        .on_hover_cursor(egui::CursorIcon::Text)
                        .on_hover_text("Click to rename");
                    if title.clicked() {
                        todo.push(Do::StartRename(person, who.name.clone()));
                    }
                }
            }
            ui.label(egui::RichText::new(photos(who.photos)).color(palette.tone(Tone::SECONDARY)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let more = ui.add(egui::Button::new("…").frame(false));
                egui::Popup::menu(&more).show(|ui| {
                    if ui.button("Rename…").clicked() {
                        todo.push(Do::StartRename(person, who.name.clone()));
                    }
                    if ui
                        .button(if who.hidden {
                            "Show Person"
                        } else {
                            "Hide Person"
                        })
                        .clicked()
                    {
                        todo.push(Do::Hide(person, !who.hidden));
                    }
                    if ui.button("Remove Person").clicked() {
                        todo.push(Do::Edit(
                            PeopleEdit::Delete(person),
                            format!("Remove {}", who.name),
                        ));
                        todo.push(Do::Open(None));
                    }
                });
                if ui.button("Show Photos").clicked() {
                    todo.push(Do::ShowPhotos(who.keyword));
                }
                // What is chosen, one section's: confirmed or taken back together.
                let selection = &self.ui.people.view.selection;
                let section = selection.section.filter(|s| *s != Section::Groups);
                let chosen: Vec<FaceId> = section
                    .map(|s| selection.of(s).into_iter().map(FaceId).collect())
                    .unwrap_or_default();
                if !chosen.is_empty() {
                    if ui
                        .button(format!("Not {} ({})", who.name, chosen.len()))
                        .on_hover_text("These faces are not this person (Delete)")
                        .clicked()
                    {
                        todo.push(Do::Edit(
                            PeopleEdit::Reject(chosen.clone(), person),
                            format!("Not {}", who.name),
                        ));
                    }
                    if section == Some(Section::Suggested)
                        && ui
                            .button(format!("Confirm ({})", chosen.len()))
                            .on_hover_text("These faces are this person (Return)")
                            .clicked()
                    {
                        todo.push(Do::Edit(
                            PeopleEdit::Confirm(chosen, person),
                            format!("Confirm {}", who.name),
                        ));
                    }
                }
            });
        });
        if only.is_some() {
            import_line(
                ui,
                &format!("{}'s faces in the last import.", who.name),
                todo,
            );
        }
        ui.add_space(space::XL);
        egui::ScrollArea::vertical()
            .id_salt("people-person")
            .auto_shrink(false)
            .show(ui, |ui| {
                if !suggested.is_empty() {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!("Is this {}?", who.name))
                                .size(text::LABEL)
                                .color(palette.tone(Tone::STRONG)),
                        );
                        if ui.small_button("Confirm All").clicked() {
                            todo.push(Do::Edit(
                                PeopleEdit::Confirm(
                                    suggested.iter().map(|f| f.id).collect(),
                                    person,
                                ),
                                format!("Confirm {}", who.name),
                            ));
                        }
                    });
                    ui.add_space(space::M);
                    self.face_row(
                        ui,
                        &ctx,
                        &suggested,
                        Section::Suggested,
                        |ui, face, todo| {
                            ui.horizontal(|ui| {
                                if ui.small_button("✓").on_hover_text("Confirm").clicked() {
                                    todo.push(Do::Edit(
                                        PeopleEdit::Confirm(vec![face.id], person),
                                        format!("Confirm {}", who.name),
                                    ));
                                }
                                not_them(ui, face.id, person, &who.name, todo);
                            });
                        },
                        todo,
                    );
                    ui.add_space(space::XXL);
                }
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("Confirmed")
                            .size(text::LABEL)
                            .color(palette.tone(Tone::STRONG)),
                    );
                    ui.label(
                        egui::RichText::new(format!(
                            "✗ under a face if it isn't {}; click faces to choose several (Shift, Cmd)",
                            who.name
                        ))
                        .small()
                        .color(palette.tone(Tone::SECONDARY)),
                    );
                });
                ui.add_space(space::M);
                // A face named wrongly is taken back where it is: nobody's, never
                // suggested for them again, the keyword naming gave its photo taken back.
                self.face_row(
                    ui,
                    &ctx,
                    &mine,
                    Section::Confirmed,
                    |ui, face, todo| {
                        not_them(ui, face.id, person, &who.name, todo);
                    },
                    todo,
                );
            });
    }

    /// Faces in rows, each with `under` below it: a click chooses one of `section`
    /// (with Shift a range, with Cmd one more or one less), and those chosen are ringed.
    fn face_row(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        faces: &[StoredFace],
        section: Section,
        mut under: impl FnMut(&mut egui::Ui, &StoredFace, &mut Vec<Do>),
        todo: &mut Vec<Do>,
    ) {
        let accent = theme::palette(ctx).accent();
        let order: Vec<i64> = faces.iter().map(|f| f.id.0).collect();
        let columns = ((ui.available_width() + GAP) / (SMALL + GAP))
            .floor()
            .max(1.) as usize;
        let what = match section {
            Section::Suggested => "Suggested face",
            _ => "Confirmed face",
        };
        for (r, row) in faces.chunks(columns).enumerate() {
            let shown = row_shown(ui, SMALL);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                for (c, face) in row.iter().enumerate() {
                    let texture = shown.then(|| self.shown_crop(ctx, face)).flatten();
                    let chosen = self.ui.people.view.selection.has(section, face.id.0);
                    ui.vertical(|ui| {
                        ui.set_width(SMALL);
                        let disc = face_disc(
                            ui,
                            egui::Id::new(("people-face", face.id)),
                            texture.as_ref(),
                            SMALL,
                            false,
                            Sense::click(),
                        );
                        let n = r * columns + c + 1;
                        disc.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::WidgetType::Button,
                                true,
                                chosen,
                                format!("{what} {n}"),
                            )
                        });
                        if chosen {
                            ui.painter().circle_stroke(
                                disc.rect.center(),
                                SMALL / 2. + 3.,
                                egui::Stroke::new(2.5, accent),
                            );
                        }
                        let disc = disc.on_hover_cursor(egui::CursorIcon::PointingHand);
                        if disc.clicked() {
                            let modifiers = ui.input(|i| i.modifiers);
                            self.ui
                                .people
                                .view
                                .selection
                                .click(section, &order, face.id.0, modifiers);
                        }
                        under(ui, face, todo);
                    });
                }
            });
            ui.add_space(space::L);
        }
    }
}

impl<C: DerefMut<Target = LibraryCore>, U: DerefMut<Target = LibraryUi>> LibraryHost<C, U> {
    /// The cut-out of `face`, for a face about to be drawn: asked for only while its
    /// photo is online, as reading it otherwise only fails (or hangs on a network
    /// share). A face that couldn't be cut out is tried again by [`LibraryCore::retry_people`].
    fn shown_crop(
        &mut self,
        ctx: &egui::Context,
        face: &StoredFace,
    ) -> Option<egui::TextureHandle> {
        let online = self
            .photo(face.photo)
            .is_some_and(|p| self.is_available(&p.path));
        if !online {
            return None;
        }
        self.face_crop(ctx, face)
    }
}

/// Whether a row of faces `side` across, about to be laid out at `ui`'s cursor, is on
/// screen or a row from it: its faces are cut out only then, so a long page doesn't
/// ask for every face at once.
fn row_shown(ui: &egui::Ui, side: f32) -> bool {
    let row = egui::Rect::from_min_size(ui.cursor().min, Vec2::new(ui.available_width(), side));
    ui.is_rect_visible(row.expand2(Vec2::new(0., side + GAP)))
}

/// The people and groups with a face in an import, which the view shows alone: a
/// person with a face confirmed or suggested there, a group with one of its faces
/// not confirmed. Worked out in one pass over the faces, not one per tile.
struct Import {
    people: HashSet<PersonId>,
    groups: HashSet<i64>,
}

impl Import {
    fn of(faces: &[StoredFace], photos: &HashSet<PhotoId>) -> Self {
        let mut import = Self {
            people: HashSet::new(),
            groups: HashSet::new(),
        };
        for face in faces.iter().filter(|f| photos.contains(&f.photo)) {
            if let Some(person) = face.person {
                import.people.insert(person);
            }
            if let (Some(group), false) = (face.cluster, face.state == FaceState::Confirmed) {
                import.groups.insert(group);
            }
        }
        import
    }

    /// Whether tile `tile` is one of them.
    fn shows(&self, tile: &Tile) -> bool {
        match (tile.person, tile.group) {
            (Some(person), _) => self.people.contains(&person),
            (None, Some(group)) => self.groups.contains(&group),
            (None, None) => false,
        }
    }
}

/// Under the title while the view shows an import's faces alone: what it shows, and
/// Show Everyone.
fn import_line(ui: &mut egui::Ui, what: &str, todo: &mut Vec<Do>) {
    let palette = theme::palette(ui.ctx());
    ui.add_space(space::M);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(what).color(palette.tone(Tone::SECONDARY)));
        if ui
            .link("Show Everyone")
            .on_hover_text("Everyone in the catalog, not only the last import")
            .clicked()
        {
            todo.push(Do::ShowEveryone);
        }
    });
}

/// The ✗ under a face that isn't `name` (person `person`): it is said not to be them.
fn not_them(ui: &mut egui::Ui, face: FaceId, person: PersonId, name: &str, todo: &mut Vec<Do>) {
    let not = format!("Not {name}");
    let button = ui.small_button("✗").on_hover_text(&not);
    button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &not));
    if button.clicked() {
        todo.push(Do::Edit(PeopleEdit::Reject(vec![face], person), not));
    }
}

/// A face in a disc `side` across, or a placeholder until its cut-out is in.
fn face_disc(
    ui: &mut egui::Ui,
    id: egui::Id,
    texture: Option<&egui::TextureHandle>,
    side: f32,
    hidden: bool,
    sense: Sense,
) -> egui::Response {
    let palette = theme::palette(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(side), Sense::hover());
    let response = ui.interact(rect, id, sense);
    let tint = if hidden {
        Color32::from_white_alpha(110)
    } else {
        Color32::WHITE
    };
    match texture {
        Some(texture) => {
            egui::Image::new((texture.id(), rect.size()))
                .corner_radius(egui::CornerRadius::same((side / 2.) as u8))
                .tint(tint)
                .paint_at(ui, rect);
        }
        None => {
            ui.painter()
                .circle_filled(rect.center(), side / 2., palette.tone(Tone::FIELD));
            icons::paint_at(
                ui.painter(),
                Icon::Person,
                rect.center(),
                side * 0.4,
                palette.tone(Tone::FAINT),
            );
        }
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Person;

    fn face(
        id: i64,
        photo: i64,
        person: Option<i64>,
        state: FaceState,
        cluster: Option<i64>,
        pixels: f32,
    ) -> StoredFace {
        StoredFace {
            id: FaceId(id),
            photo: crate::catalog::PhotoId(photo),
            model: "m".into(),
            bbox: [0.; 4],
            score: 1.,
            pixels,
            landmarks: [[0.; 2]; 5],
            embedding: vec![],
            person: person.map(PersonId),
            state,
            cluster,
        }
    }

    fn person(id: i64, name: &str, photos: usize, hidden: bool) -> Person {
        Person {
            id: PersonId(id),
            keyword: 100 + id,
            name: name.into(),
            cover: None,
            hidden,
            faces: photos,
            photos,
        }
    }

    /// Named people first by name (two of one name both shown), then unnamed groups by
    /// photos, the biggest first; hidden people and searches as asked.
    #[test]
    fn named_people_come_first_by_name_then_the_biggest_groups() {
        let faces = vec![
            face(1, 1, Some(1), FaceState::Confirmed, None, 80.),
            face(2, 2, Some(1), FaceState::Confirmed, None, 120.),
            face(3, 3, None, FaceState::Unnamed, Some(7), 90.),
            face(4, 4, None, FaceState::Unnamed, Some(9), 90.),
            face(5, 5, Some(2), FaceState::Suggested, Some(9), 95.),
            face(6, 5, None, FaceState::Unnamed, Some(9), 70.),
        ];
        let people = vec![
            person(1, "henrik", 2, false),
            person(2, "Ann", 0, false),
            person(3, "Henrik", 0, false),
            person(4, "Zed", 0, true),
        ];
        let all = tiles(&faces, &people, Sort::Name, false, "");
        let names: Vec<(&str, usize)> = all.iter().map(|t| (t.name.as_str(), t.photos)).collect();
        assert_eq!(
            names,
            [("Ann", 0), ("henrik", 2), ("Henrik", 0), ("", 2), ("", 1)]
        );
        // The biggest face is a person's cover; a group's too.
        assert_eq!(all[1].cover, Some(FaceId(2)));
        assert_eq!(all[3].group, Some(9));
        assert_eq!(all[3].cover, Some(FaceId(5)));
        // Hidden people when asked; a search keeps the names that hold it.
        assert_eq!(tiles(&faces, &people, Sort::Name, true, "").len(), 6);
        let found = tiles(&faces, &people, Sort::Name, false, "enr");
        assert_eq!(found.len(), 2);
        // By photos.
        let by_photos = tiles(&faces, &people, Sort::Photos, false, "");
        assert_eq!(by_photos[0].name, "henrik");
    }
}
