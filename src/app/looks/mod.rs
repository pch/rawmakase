//! Develop's Looks tab: every profile and look the Profile menu offers, as a tile
//! of the open photo rendered with it, grouped as the menu groups them
//! (docs/looks-browser-plan.md). Resting on a tile previews it on the photo, a
//! click chooses it as the menu does, and its star keeps it as a favorite. The
//! tiles render as the Presets tab's do ([`crate::app::presets::thumbnails`]).
use crate::app::Editor;
use crate::app::develop::panels::inspector::profile_menu;
use crate::app::presets::thumbnails::{self, Inputs};
use crate::app::presets::{EmptyAction, EmptyList, PresetView, TileLayout, TileLook};
use crate::app::ui::design::{self, Tone, inset, radius, space};
use crate::app::ui::icons::{self, Icon};
use crate::app::ui::theme;
use crate::app::ui::widgets::named;
use crate::camera_data::Metadata;
use crate::camera_profiles::CameraProfile;
use crate::model::recipe::Recipe;
use eframe::egui::{self, Sense, Vec2};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The camera matrix's tile, named as the Profile menu names it.
pub(in crate::app) const MATRIX: &str = "Default (camera matrix)";

/// A tile's key. The favorites key alone is not enough: two DCPs of one name for
/// one camera share it, and the listing tells them apart only by their titles.
pub(in crate::app) fn tile_key(profile: Option<&Arc<CameraProfile>>, title: &str) -> String {
    match profile {
        None => "camera-matrix".into(),
        Some(p) => format!("{}\u{1f}{title}", favorite_key(p)),
    }
}

/// The key Manage Profiles stars a profile by.
fn favorite_key(p: &CameraProfile) -> String {
    crate::camera_profiles::manage::key(&p.name, p.enhanced.as_ref().map(|l| l.uuid.as_str()))
}

/// Whether two profile choices are one. The pointers first: comparing a LUT's
/// table would read megabytes each frame.
pub(in crate::app) fn same(a: Option<&Arc<CameraProfile>>, b: Option<&Arc<CameraProfile>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a == b,
        (a, b) => a.is_none() && b.is_none(),
    }
}

/// `recipe` with `profile` chosen as the Profile menu chooses it, the Treatment
/// following: what a tile renders and a hover previews.
pub(in crate::app) fn chosen(
    recipe: &Recipe,
    profile: Option<&Arc<CameraProfile>>,
    m: &Metadata,
) -> Recipe {
    // The photo's own look is the edit as it is, its Amount included, as a
    // click on it changes nothing.
    if same(recipe.profile.as_ref(), profile) {
        return recipe.clone();
    }
    let mut r = recipe.clone();
    let old = r.choose_profile(profile.cloned(), Some(m));
    // A click's first black & white conversion also mixes the gray from the
    // photo's colors; a tile or a preview skips that measure, so its gray may
    // differ a little from the photo's once clicked.
    crate::develop::black_white::TreatmentChoice::follow_profile_treatment(
        &mut r,
        old.as_deref(),
        None,
    );
    r
}

/// Distinguishes the built-in Favorites and Profiles sections from a user
/// group that happens to share a name with them.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(in crate::app) enum SectionId {
    Favorites,
    Profiles,
    Group(String),
}

struct Tile {
    title: String,
    profile: Option<Arc<CameraProfile>>,
    key: String,
}
struct Section {
    id: SectionId,
    name: String,
    tiles: Vec<Tile>,
    /// Open until the user closes it.
    open: bool,
}

/// Cached built sections and active tile key for the Looks tab, reused across
/// frames while its inputs are unchanged.
pub(in crate::app) struct SectionCache {
    profiles: Vec<Arc<CameraProfile>>,
    groups: crate::camera_profiles::Groups,
    choices: crate::app::presets::profile_manager::MenuChoices,
    matrix: bool,
    current: Option<Arc<CameraProfile>>,
    filter: String,
    sections: Arc<Vec<Section>>,
    selected_key: Option<String>,
}

impl SectionCache {
    fn matches(
        &self,
        profiles: &[Arc<CameraProfile>],
        groups: &crate::camera_profiles::Groups,
        choices: &crate::app::presets::profile_manager::MenuChoices,
        matrix: bool,
        current: Option<&Arc<CameraProfile>>,
        filter: &str,
    ) -> bool {
        self.matrix == matrix
            && self.filter == filter
            && match (&self.current, current) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
            && self.profiles.len() == profiles.len()
            && self
                .profiles
                .iter()
                .zip(profiles)
                .all(|(a, b)| Arc::ptr_eq(a, b))
            && self.choices == *choices
            && self.groups == *groups
    }
    fn build(
        profiles: &[Arc<CameraProfile>],
        groups: &crate::camera_profiles::Groups,
        choices: &crate::app::presets::profile_manager::MenuChoices,
        matrix: bool,
        current: Option<&Arc<CameraProfile>>,
        filter: &str,
    ) -> Self {
        let built = sections(profiles, groups, choices, matrix, current, filter);
        let selected_key = built.iter().find_map(|s| {
            s.tiles
                .iter()
                .find(|t| same(t.profile.as_ref(), current))
                .map(|t| t.key.clone())
        });
        Self {
            profiles: profiles.to_vec(),
            groups: groups.clone(),
            choices: choices.clone(),
            matrix,
            current: current.cloned(),
            filter: filter.to_owned(),
            sections: Arc::new(built),
            selected_key,
        }
    }
}

/// The tab's sections in the Profile menu's order: Favorites, the top level
/// ("Profiles", the camera matrix first where the menu offers it), then each
/// group shown. A search keeps the tiles whose title or section has it; a section
/// left empty goes.
fn sections(
    profiles: &[Arc<CameraProfile>],
    groups: &crate::camera_profiles::Groups,
    choices: &crate::app::presets::profile_manager::MenuChoices,
    matrix: bool,
    current: Option<&Arc<CameraProfile>>,
    filter: &str,
) -> Vec<Section> {
    let layout = profile_menu::layout(profiles, groups, choices);
    let tiles = |items: Vec<(String, &Arc<CameraProfile>)>| -> Vec<Tile> {
        items
            .into_iter()
            .map(|(title, p)| Tile {
                key: tile_key(Some(p), &title),
                title,
                profile: Some(p.clone()),
            })
            .collect()
    };
    let mut top = Vec::new();
    if matrix {
        top.push(Tile {
            title: MATRIX.into(),
            profile: None,
            key: tile_key(None, MATRIX),
        });
    }
    top.extend(tiles(layout.top));
    let mut out = vec![
        Section {
            id: SectionId::Favorites,
            name: "Favorites".into(),
            tiles: tiles(layout.favorites),
            open: true,
        },
        Section {
            id: SectionId::Profiles,
            name: "Profiles".into(),
            tiles: top,
            open: true,
        },
    ];
    for (name, group) in layout.groups {
        let tiles = tiles(group.into_iter().flat_map(|(_, items)| items).collect());
        // The group holding the photo's look starts open.
        let open = tiles.iter().any(|t| same(t.profile.as_ref(), current));
        let id = SectionId::Group(name.clone());
        out.push(Section {
            id,
            name,
            tiles,
            open,
        });
    }
    let query = filter.trim().to_lowercase();
    for section in &mut out {
        if !query.is_empty() && !section.name.to_lowercase().contains(&query) {
            section
                .tiles
                .retain(|t| t.title.to_lowercase().contains(&query));
        }
    }
    out.retain(|s| !s.tiles.is_empty());
    out
}

fn group_open_id(id: &SectionId) -> egui::Id {
    egui::Id::new(("look-group", id))
}

/// What a tile or row was asked this frame.
#[derive(Default)]
struct Asked {
    clicked: Option<Option<Arc<CameraProfile>>>,
    hovered: Option<(String, Option<Arc<CameraProfile>>)>,
    /// A favorite star clicked, by its favorites key.
    starred: Option<String>,
}

impl Editor {
    pub(in crate::app) fn looks_ui(&mut self, ui: &mut egui::Ui) {
        let matrix = self
            .document
            .metadata
            .as_ref()
            .is_some_and(|m| !m.is_rendered());
        let enabled = self.document.full().is_some() && self.document.metadata.is_some();
        let mut asked = Asked::default();
        let mut manage = false;
        let mut view_chosen = None;
        ui.spacing_mut().item_spacing.y = 0.;
        egui::ScrollArea::vertical()
            .id_salt("look-list")
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(space::XS, space::M);
                    let caption = crate::app::ui::widgets::panel_caption(ui, "Looks");
                    let gear = egui::Rect::from_center_size(
                        egui::pos2(caption.right() - 14., caption.center().y),
                        Vec2::splat(22.),
                    );
                    if header_icon(ui, gear, Icon::Settings, false, "Manage Profiles")
                        .on_hover_text(
                            "Rename, regroup or remove imported profiles and LUTs, hide groups and choose favorites",
                        )
                        .clicked()
                    {
                        manage = true;
                    }
                    // Grid or List, left of the manage icon and apart from it, as
                    // the Presets tab's.
                    for (k, view, icon, tip, hover) in [
                        (1., PresetView::List, Icon::ListView, "List", "Show looks as a list"),
                        (
                            2.,
                            PresetView::Grid,
                            Icon::GridView,
                            "Grid",
                            "Show looks as thumbnails of this photo",
                        ),
                    ] {
                        let rect = gear.translate(Vec2::new(-(k * 24. + space::M), 0.));
                        let on = self.looks.view == view;
                        if header_icon(ui, rect, icon, on, tip)
                            .on_hover_text(hover)
                            .clicked()
                            && !on
                        {
                            view_chosen = Some(view);
                        }
                    }
                    egui::Frame::new()
                        .inner_margin(design::margin(inset::ADJUSTMENT_CONTENT, 0.))
                        .show(ui, |ui| {
                            crate::app::ui::widgets::search_field(
                                ui,
                                &mut self.looks.filter,
                                "Search looks",
                            );
                            let (sections, selected_key) = self.cached_look_sections(matrix);
                            let query = self.looks.filter.trim().to_owned();
                            if sections.is_empty() && !query.is_empty() {
                                let empty = EmptyList {
                                    title: format!("No looks match \u{201c}{query}\u{201d}"),
                                    detail: "Try another name or group.",
                                    action: EmptyAction::ClearSearch,
                                };
                                if crate::app::presets::empty_state(ui, &empty) {
                                    self.looks.filter.clear();
                                }
                            }
                            ui.spacing_mut().item_spacing.y = 0.;
                            self.look_sections(
                                ui,
                                &sections,
                                selected_key.as_deref(),
                                enabled,
                                &mut asked,
                            );
                        });
                });
            });
        if manage {
            self.open_profile_manager(&ui.ctx().clone());
        }
        if let Some(view) = view_chosen {
            self.looks.view = view;
            if let Err(e) = self.save_session() {
                self.messages.fail(format!("Look view not saved: {e:#}"));
            }
        }
        if let Some(key) = asked.starred {
            self.toggle_favorite(key);
        } else if let Some(profile) = asked.clicked {
            self.apply_look(profile);
        } else if let Some((key, profile)) = asked.hovered {
            self.hover_look(ui.ctx(), key, profile);
        } else {
            self.end_look_hover();
        }
    }

    /// Reuses the cached sections and active tile key while the photo's
    /// profiles, groups, favorites, current profile and filter are unchanged.
    fn cached_look_sections(&mut self, matrix: bool) -> (Arc<Vec<Section>>, Option<String>) {
        let current = self.document.edit.recipe().profile.as_ref();
        let hit = self.looks.cache.as_ref().is_some_and(|c| {
            c.matches(
                &self.document.profiles,
                &self.document.profile_groups,
                &self.profile_menu,
                matrix,
                current,
                &self.looks.filter,
            )
        });
        if !hit {
            self.looks.cache = Some(SectionCache::build(
                &self.document.profiles,
                &self.document.profile_groups,
                &self.profile_menu,
                matrix,
                current,
                &self.looks.filter,
            ));
        }
        let cache = self.looks.cache.as_ref().expect("populated above");
        (cache.sections.clone(), cache.selected_key.clone())
    }

    /// The sections' rows and tiles, recording in `asked` what was clicked,
    /// hovered or starred.
    fn look_sections(
        &mut self,
        ui: &mut egui::Ui,
        sections: &[Section],
        selected_key: Option<&str>,
        enabled: bool,
        asked: &mut Asked,
    ) {
        let force_open = !self.looks.filter.trim().is_empty();
        let grid = self.looks.view == PresetView::Grid;
        let layout = TileLayout::of(ui);
        let now = ui.input(|i| i.time);
        let inputs = grid
            .then(|| {
                look_inputs(
                    &self.document,
                    &self.libraries.lensfun,
                    self.view.display_profile(),
                )
            })
            .flatten();
        if grid {
            self.look_thumbnails
                .begin(ui.ctx(), now, layout.edge, inputs.as_ref());
        }
        // Tiles this far above or below the scrolled view are rendered too, so a
        // short scroll finds them there.
        let ahead = ui
            .clip_rect()
            .expand2(Vec2::new(0., layout.side + layout.gap));
        let reveal = self.looks.reveal.take();
        for section in sections {
            let id = group_open_id(&section.id);
            let reveal = reveal
                .as_ref()
                .filter(|(target, _)| *target == section.id)
                .map(|(_, key)| key);
            if reveal.is_some() {
                ui.ctx().data_mut(|d| d.insert_temp(id, true));
            }
            let open = force_open
                || ui
                    .ctx()
                    .data(|d| d.get_temp::<bool>(id))
                    .unwrap_or(section.open);
            let row = crate::app::presets::list_row(
                ui,
                &section.name,
                Some(section.tiles.len()),
                0,
                Some(open),
                false,
                true,
            );
            if named(row, &section.name).clicked() && !force_open {
                ui.ctx().data_mut(|d| d.insert_temp(id, !open));
            }
            if !open {
                continue;
            }
            if !grid {
                for tile in &section.tiles {
                    let response = crate::app::presets::list_row(
                        ui,
                        &tile.title,
                        None,
                        1,
                        None,
                        selected_key == Some(tile.key.as_str()),
                        enabled,
                    );
                    let response = named(response, &tile.title);
                    if reveal == Some(&tile.key) {
                        response.scroll_to_me(Some(egui::Align::Center));
                    }
                    if !ui.is_rect_visible(response.rect) {
                        continue;
                    }
                    let star = egui::Rect::from_center_size(
                        egui::pos2(response.rect.right() - 12., response.rect.center().y),
                        Vec2::splat(16.),
                    );
                    let star_id = ui.id().with(("look-favorite", &section.id, &tile.key));
                    tile_item(
                        ui,
                        response,
                        (star, star_id),
                        tile,
                        false,
                        None,
                        enabled,
                        &self.profile_menu,
                        asked,
                    );
                }
                continue;
            }
            ui.add_space(layout.gap);
            for pair in section.tiles.chunks(2) {
                let (row, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), layout.side),
                    Sense::hover(),
                );
                for (k, tile) in pair.iter().enumerate() {
                    let rect = layout.tile(row, k);
                    if ahead.intersects(rect) {
                        self.look_thumbnails
                            .want_profile(tile.profile.as_ref(), &tile.key);
                    }
                    // A favorite is listed twice: the section id tells the two apart.
                    let id = ui.id().with(("look-tile", &section.id, &tile.key));
                    let response = ui.interact(rect, id, Sense::click());
                    let response = named(response, &tile.title);
                    if reveal == Some(&tile.key) {
                        response.scroll_to_me(Some(egui::Align::Center));
                    }
                    if !ui.is_rect_visible(rect) {
                        continue;
                    }
                    let shown = self.look_thumbnails.tile(&tile.key);
                    crate::app::presets::paint_tile(
                        ui,
                        rect,
                        &shown,
                        TileLook {
                            name: &tile.title,
                            enabled,
                            selected: selected_key == Some(tile.key.as_str()),
                            hovered: enabled && response.hovered(),
                        },
                    );
                    let failed = match &shown {
                        thumbnails::Tile::Failed(why) => Some(why.to_string()),
                        _ => None,
                    };
                    let star = egui::Rect::from_center_size(
                        egui::pos2(rect.right() - 12., rect.top() + 12.),
                        Vec2::splat(18.),
                    );
                    let star_id = ui.id().with(("look-favorite", &section.id, &tile.key));
                    tile_item(
                        ui,
                        response,
                        (star, star_id),
                        tile,
                        true,
                        failed.as_deref(),
                        enabled,
                        &self.profile_menu,
                        asked,
                    );
                }
                ui.add_space(layout.gap);
            }
        }
        if grid {
            let idle = !self.preview.task.is_running();
            self.look_thumbnails
                .end(ui.ctx(), now, idle, inputs.as_ref());
        }
    }

    /// Chooses `profile` for the photo as the Profile menu does, in the edit
    /// frame drawing the tab: one History step, the Treatment following.
    pub(in crate::app) fn apply_look(&mut self, profile: Option<Arc<CameraProfile>>) {
        let previewed = self.looks.hover.take().is_some() && self.presets.preview.take().is_some();
        // The photo's own look again changes nothing, its Amount included, as
        // choosing it again in the menu does.
        if same(
            self.document.edit.recipe().profile.as_ref(),
            profile.as_ref(),
        ) {
            if previewed {
                self.schedule();
            }
            return;
        }
        let m = self.document.metadata.clone();
        let old = self
            .document
            .edit
            .recipe_mut()
            .choose_profile(profile, m.as_ref());
        if m.is_some() {
            self.follow_profile_treatment(old.as_deref());
        }
        // The edit frame renders the edit once it ends.
    }

    /// The pointer rests on tile `key`: once it has for [`HOVER_PREVIEW`], the
    /// photo shows `profile` chosen.
    ///
    /// [`HOVER_PREVIEW`]: crate::app::presets::HOVER_PREVIEW
    fn hover_look(
        &mut self,
        ctx: &egui::Context,
        key: String,
        profile: Option<Arc<CameraProfile>>,
    ) {
        // The photo already shows its own look: previewing it would schedule a
        // redundant render and block Library/filmstrip thumbnail updates while
        // the pointer rests on the tile that was just clicked. Read the cached
        // `selected_key` populated for this frame so hovering a saved edit's
        // deserialized LUT does not compare its table on every repaint.
        let active = match &self.looks.cache {
            Some(cache) => cache.selected_key.as_deref() == Some(key.as_str()),
            None => same(
                self.document.edit.recipe().profile.as_ref(),
                profile.as_ref(),
            ),
        };
        if active {
            self.end_look_hover();
            return;
        }
        if self.looks.hover.as_ref().is_none_or(|(old, _)| *old != key) {
            if self.presets.preview.take().is_some() {
                self.schedule();
            }
            self.looks.hover = Some((key, Instant::now()));
        }
        let Some((_, since)) = &self.looks.hover else {
            return;
        };
        match crate::app::presets::HOVER_PREVIEW.checked_sub(since.elapsed()) {
            // Woken when the hover has lasted long enough to preview.
            Some(left) => ctx.request_repaint_after(left + Duration::from_millis(10)),
            None if self.presets.preview.is_none() => {
                if let Some(m) = &self.document.metadata {
                    self.presets.preview =
                        Some(chosen(self.document.edit.recipe(), profile.as_ref(), m));
                    self.schedule();
                }
            }
            None => {}
        }
    }

    /// Opens the Looks tab on the photo's look: its group opens and it is
    /// scrolled into view.
    pub(in crate::app) fn browse_looks(&mut self) {
        self.set_develop_tab(crate::app::shell::panels::DevelopTab::Looks);
        self.open_develop_tabs();
        // The tab panel was laid out before this click; draw it now.
        self.context.request_repaint();
        let profile = self.document.edit.recipe().profile.clone();
        let matrix = self
            .document
            .metadata
            .as_ref()
            .is_some_and(|m| !m.is_rendered());
        self.looks.filter.clear();
        // From the last section: a favorite is in its group too, and only in
        // Favorites when its group is hidden.
        self.looks.reveal = sections(
            &self.document.profiles,
            &self.document.profile_groups,
            &self.profile_menu,
            matrix,
            profile.as_ref(),
            "",
        )
        .into_iter()
        .rev()
        .find_map(|s| {
            let key = s
                .tiles
                .into_iter()
                .find(|t| same(t.profile.as_ref(), profile.as_ref()))?
                .key;
            Some((s.id, key))
        });
    }

    /// The pointer rests on `profile` in Basic's open Profile menu: once it has
    /// for [`HOVER_PREVIEW`], the photo shows it chosen, as a Looks tile does.
    ///
    /// [`HOVER_PREVIEW`]: crate::app::presets::HOVER_PREVIEW
    pub(in crate::app) fn hover_menu_profile(
        &mut self,
        ctx: &egui::Context,
        profile: Option<Arc<CameraProfile>>,
    ) {
        // The photo's own profile previews as the edit already shows it.
        if same(
            self.document.edit.recipe().profile.as_ref(),
            profile.as_ref(),
        ) {
            self.end_menu_profile_hover();
            return;
        }
        let moved = self
            .looks
            .menu_hover
            .as_ref()
            .is_none_or(|(old, _)| !same(old.as_ref(), profile.as_ref()));
        if moved {
            if self.presets.preview.take().is_some() {
                self.schedule();
            }
            self.looks.menu_hover = Some((profile, Instant::now()));
        }
        let Some((profile, since)) = &self.looks.menu_hover else {
            return;
        };
        match crate::app::presets::HOVER_PREVIEW.checked_sub(since.elapsed()) {
            // Woken when the hover has lasted long enough to preview.
            Some(left) => ctx.request_repaint_after(left + Duration::from_millis(10)),
            None if self.presets.preview.is_none() => {
                if let Some(m) = &self.document.metadata {
                    self.presets.preview =
                        Some(chosen(self.document.edit.recipe(), profile.as_ref(), m));
                    self.schedule();
                }
            }
            None => {}
        }
    }

    /// Ends a hover in the Profile menu, rendering the edit again if it was
    /// previewed.
    pub(in crate::app) fn end_menu_profile_hover(&mut self) {
        if self.looks.menu_hover.take().is_some() && self.presets.preview.take().is_some() {
            self.schedule();
        }
    }

    /// After each frame of the window: ends the Profile menu's preview when
    /// Basic's panel wasn't drawn, since the menu went with it.
    pub(in crate::app) fn end_menu_profile_hover_not_drawn(&mut self) {
        if !std::mem::take(&mut self.looks.menu_drawn) {
            self.end_menu_profile_hover();
        }
    }

    /// Ends a hover over a look, rendering the edit again if it was previewed.
    pub(in crate::app) fn end_look_hover(&mut self) {
        if self.looks.hover.take().is_some() && self.presets.preview.take().is_some() {
            self.schedule();
        }
    }
}

/// A header icon button of the tab, as the Presets tab draws its own.
fn header_icon(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    icon: Icon,
    on: bool,
    name: &str,
) -> egui::Response {
    let palette = theme::palette(ui.ctx());
    let response = ui.interact(rect, ui.id().with(("look-header", name)), Sense::click());
    if on || response.hovered() {
        ui.painter()
            .rect_filled(rect, radius::CONTROL, palette.tone(Tone::RAISED));
    }
    let tint = palette.tone(if on || response.hovered() {
        Tone::STRONG
    } else {
        Tone::SECONDARY
    });
    icons::paint_at(ui.painter(), icon, rect.center(), 14., tint);
    named(response, name).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A tile's or row's star (none for the camera matrix, which can't be a
/// favorite), its click and its hover, into `asked`.
#[allow(clippy::too_many_arguments)]
fn tile_item(
    ui: &mut egui::Ui,
    response: egui::Response,
    (star, star_id): (egui::Rect, egui::Id),
    tile: &Tile,
    on_photo: bool,
    failed: Option<&str>,
    enabled: bool,
    choices: &crate::app::presets::profile_manager::MenuChoices,
    asked: &mut Asked,
) {
    // The whole title, which a narrow tile may cut, the copyright, then why the
    // thumbnail failed, as a preset tile's.
    let mut tip = tile.title.clone();
    if let Some(p) = tile.profile.as_ref().filter(|p| !p.copyright.is_empty()) {
        tip = format!("{tip}\n{}", p.copyright);
    }
    if let Some(why) = failed {
        tip = format!("{tip}\nThumbnail not rendered: {why}");
    }
    let response = response.on_hover_text(tip);
    if let Some(p) = &tile.profile {
        let key = favorite_key(p);
        let favorite = choices.favorites.contains(&key);
        if crate::app::presets::favorite_star(
            ui,
            star,
            star_id,
            favorite,
            response.hovered(),
            on_photo,
        ) {
            asked.starred = Some(key);
            return;
        }
    }
    if !enabled {
        return;
    }
    if response.clicked() {
        asked.clicked = Some(tile.profile.clone());
    }
    if response.hovered() {
        asked.hovered = Some((tile.key.clone(), tile.profile.clone()));
    }
}

/// What the tiles are rendered from: the decoded photo and its edit, `None`
/// while no photo is decoded.
fn look_inputs<'a>(
    document: &'a crate::app::develop::state::Document,
    lensfun: &'a crate::lens::lensfun::installed::Handle,
    monitor: Option<std::path::PathBuf>,
) -> Option<Inputs<'a>> {
    Some(Inputs {
        image: document.full()?,
        recipe: document.edit.recipe(),
        metadata: document.metadata.as_ref()?,
        profiles: &document.profiles,
        lensfun,
        monitor,
        library: None,
        photo: (document.path.clone(), document.catalog_photo),
    })
}

#[cfg(test)]
mod editor_tests;
