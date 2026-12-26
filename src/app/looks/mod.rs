//! Develop's Looks tab: every profile and look the Profile menu offers, as a tile
//! of the open photo rendered with it, grouped as the menu groups them
//! (docs/looks-browser-plan.md). Resting on a tile previews it on the photo, a
//! click chooses it as the menu does, and its star keeps it as a favorite. The
//! tiles render as the Presets tab's do ([`crate::app::presets::thumbnails`]).
use crate::app::Editor;
use crate::app::presets::thumbnails::{self, Inputs};
use crate::app::presets::{EmptyAction, EmptyList, PresetView, TileLayout, TileLook};
use crate::app::ui::design::{self, Tone, inset, radius, space};
use crate::app::ui::icons::{self, Icon};
use crate::app::ui::theme;
use crate::app::ui::widgets::named;
use crate::camera_profiles::CameraProfile;
use eframe::egui::{self, Sense, Vec2};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(in crate::app) use choice::{chosen, same};
#[cfg(test)]
pub(in crate::app) use data::{MATRIX, tile_key};
pub(in crate::app) use data::{Section, SectionCache, SectionId, Tile, favorite_key, sections};
pub(in crate::app) use rawmakase_app::app::looks::choice;
pub(in crate::app) use rawmakase_app::app::looks::data;
pub(in crate::app) use rawmakase_app::app::looks::profile_layout;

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
            .core
            .document
            .metadata
            .as_ref()
            .is_some_and(|m| !m.is_rendered());
        let enabled = self.core.document.full().is_some() && self.core.document.metadata.is_some();
        let mut asked = Asked::default();
        let mut manage = false;
        let mut view_chosen = None;
        ui.spacing_mut().item_spacing.y = 0.;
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
        for (k, view, icon, tip, hover) in [
            (
                1.,
                PresetView::List,
                Icon::ListView,
                "List",
                "Show looks as a list",
            ),
            (
                2.,
                PresetView::Grid,
                Icon::GridView,
                "Grid",
                "Show looks as thumbnails of this photo",
            ),
        ] {
            let rect = gear.translate(Vec2::new(-(k * 24. + space::M), 0.));
            let on = self.core.looks.view == view;
            if header_icon(ui, rect, icon, on, tip)
                .on_hover_text(hover)
                .clicked()
                && !on
            {
                view_chosen = Some(view);
            }
        }
        ui.add_space(space::M);
        egui::Frame::new()
            .inner_margin(design::margin(inset::ADJUSTMENT_CONTENT, 0.))
            .show(ui, |ui| {
                crate::app::ui::widgets::search_field(
                    ui,
                    &mut self.core.looks.filter,
                    "Search looks",
                );
            });
        ui.add_space(space::M);
        egui::ScrollArea::vertical()
            .id_salt("look-list")
            .max_height(ui.available_height())
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(space::XS, space::M);
                    egui::Frame::new()
                        .inner_margin(design::margin(inset::ADJUSTMENT_CONTENT, 0.))
                        .show(ui, |ui| {
                            let (sections, selected_key) = self.cached_look_sections(matrix);
                            let query = self.core.looks.filter.trim().to_owned();
                            if sections.is_empty() && !query.is_empty() {
                                let empty = EmptyList {
                                    title: format!("No looks match \u{201c}{query}\u{201d}"),
                                    detail: "Try another name or group.",
                                    action: EmptyAction::ClearSearch,
                                };
                                if crate::app::presets::empty_state(ui, &empty) {
                                    self.core.looks.filter.clear();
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
            self.core.looks.view = view;
            if let Err(e) = self.save_session() {
                self.core
                    .messages
                    .fail(format!("Look view not saved: {e:#}"));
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
        let current = self.core.document.edit.recipe().profile.as_ref();
        let hit = self.core.looks.cache.as_ref().is_some_and(|c| {
            c.matches(
                &self.core.document.profiles,
                &self.core.document.profile_groups,
                &self.core.profile_menu,
                matrix,
                current,
                &self.core.looks.filter,
            )
        });
        if !hit {
            self.core.looks.cache = Some(SectionCache::build(
                &self.core.document.profiles,
                &self.core.document.profile_groups,
                &self.core.profile_menu,
                matrix,
                current,
                &self.core.looks.filter,
            ));
        }
        let cache = self.core.looks.cache.as_ref().expect("populated above");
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
        let force_open = !self.core.looks.filter.trim().is_empty();
        let grid = self.core.looks.view == PresetView::Grid;
        let layout = TileLayout::of(ui);
        let now = ui.input(|i| i.time);
        let inputs = grid
            .then(|| {
                look_inputs(
                    &self.core.document,
                    &self.core.libraries.lensfun,
                    self.view.display_profile(),
                    Some(&self.core.extensions.filters),
                )
            })
            .flatten();
        if grid {
            self.egui_views.look_thumbnails = true;
            self.core
                .look_thumbnails
                .begin(now, layout.edge, inputs.as_ref());
            self.look_thumbnail_textures
                .prune(&self.core.look_thumbnails);
        } else {
            self.core.look_thumbnails.set_shown(false);
        }
        // Tiles this far above or below the scrolled view are rendered too, so a
        // short scroll finds them there.
        let ahead = ui
            .clip_rect()
            .expand2(Vec2::new(0., layout.side + layout.gap));
        let reveal = self.core.looks.reveal.take();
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
                        &self.core.profile_menu,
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
                        self.core
                            .look_thumbnails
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
                    let mut shown = self.core.look_thumbnails.tile(&tile.key);
                    crate::app::presets::paint_tile(
                        ui,
                        rect,
                        &tile.key,
                        &mut shown,
                        &mut self.look_thumbnail_textures,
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
                        &self.core.profile_menu,
                        asked,
                    );
                }
                ui.add_space(layout.gap);
            }
        }
        if grid {
            let idle = !self.preview.task.is_running();
            if let Some(delay) = self.core.look_thumbnails.end(now, idle, inputs.as_ref()) {
                ui.ctx().request_repaint_after(delay);
            }
            self.look_thumbnail_textures
                .prune(&self.core.look_thumbnails);
        }
    }

    /// Chooses `profile` for the photo as the Profile menu does, in the edit
    /// frame drawing the tab: one History step, the Treatment following.
    pub(in crate::app) fn apply_look(&mut self, profile: Option<Arc<CameraProfile>>) {
        let _ = self.apply_look_with_amount(profile, None);
    }

    /// Chooses `profile` (and optional Profile Amount `0.0..=2.0`) as one
    /// History step, with Treatment following. Returns whether the recipe
    /// changed, or an error message if `amount` is given for a profile that
    /// does not support Profile Amount.
    pub(in crate::app) fn apply_look_with_amount(
        &mut self,
        profile: Option<Arc<CameraProfile>>,
        amount: Option<f32>,
    ) -> Result<bool, &'static str> {
        if amount.is_some() && !profile.as_ref().is_some_and(|p| p.supports_amount()) {
            return Err("This profile does not support Profile Amount");
        }
        let previewed =
            self.core.looks.hover.take().is_some() && self.core.presets.preview.take().is_some();
        // The photo's own look again changes nothing when no amount is given,
        // keeping its Amount as choosing it again in the menu does.
        if same(
            self.core.document.edit.recipe().profile.as_ref(),
            profile.as_ref(),
        ) {
            if let Some(amount) = amount
                && self.core.document.edit.recipe().profile_amount != amount
            {
                self.change_edit(None, |r| r.profile_amount = amount);
                return Ok(true);
            }
            if previewed {
                self.schedule();
            }
            return Ok(false);
        }
        let m = self.core.document.metadata.clone();
        let mut draft = self.core.document.edit.recipe().clone();
        let old = draft.choose_profile(profile, m.as_ref());
        if let Some(amount) = amount {
            draft.profile_amount = amount;
        }
        if m.is_some() {
            self.apply_profile_treatment(&mut draft, old.as_deref());
        }
        self.change_edit(None, |r| *r = draft);
        Ok(true)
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
        let active = match &self.core.looks.cache {
            Some(cache) => cache.selected_key.as_deref() == Some(key.as_str()),
            None => same(
                self.core.document.edit.recipe().profile.as_ref(),
                profile.as_ref(),
            ),
        };
        if active {
            self.end_look_hover();
            return;
        }
        if self
            .core
            .looks
            .hover
            .as_ref()
            .is_none_or(|(old, _)| *old != key)
        {
            if self.core.presets.preview.take().is_some() {
                self.schedule();
            }
            self.core.looks.hover = Some((key, Instant::now()));
        }
        let Some((_, since)) = &self.core.looks.hover else {
            return;
        };
        match crate::app::presets::HOVER_PREVIEW.checked_sub(since.elapsed()) {
            // Woken when the hover has lasted long enough to preview.
            Some(left) => ctx.request_repaint_after(left + Duration::from_millis(10)),
            None if self.core.presets.preview.is_none() => {
                if let Some(m) = &self.core.document.metadata {
                    self.core.presets.preview = Some(chosen(
                        self.core.document.edit.recipe(),
                        profile.as_ref(),
                        m,
                    ));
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
        self.core.wake_now();
        let profile = self.core.document.edit.recipe().profile.clone();
        let matrix = self
            .core
            .document
            .metadata
            .as_ref()
            .is_some_and(|m| !m.is_rendered());
        self.core.looks.filter.clear();
        // From the last section: a favorite is in its group too, and only in
        // Favorites when its group is hidden.
        self.core.looks.reveal = sections(
            &self.core.document.profiles,
            &self.core.document.profile_groups,
            &self.core.profile_menu,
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
            self.core.document.edit.recipe().profile.as_ref(),
            profile.as_ref(),
        ) {
            self.end_menu_profile_hover();
            return;
        }
        let moved = self
            .core
            .looks
            .menu_hover
            .as_ref()
            .is_none_or(|(old, _)| !same(old.as_ref(), profile.as_ref()));
        if moved {
            if self.core.presets.preview.take().is_some() {
                self.schedule();
            }
            self.core.looks.menu_hover = Some((profile, Instant::now()));
        }
        let Some((profile, since)) = &self.core.looks.menu_hover else {
            return;
        };
        match crate::app::presets::HOVER_PREVIEW.checked_sub(since.elapsed()) {
            // Woken when the hover has lasted long enough to preview.
            Some(left) => ctx.request_repaint_after(left + Duration::from_millis(10)),
            None if self.core.presets.preview.is_none() => {
                if let Some(m) = &self.core.document.metadata {
                    self.core.presets.preview = Some(chosen(
                        self.core.document.edit.recipe(),
                        profile.as_ref(),
                        m,
                    ));
                    self.schedule();
                }
            }
            None => {}
        }
    }

    /// Ends a hover in the Profile menu, rendering the edit again if it was
    /// previewed.
    pub(in crate::app) fn end_menu_profile_hover(&mut self) {
        if self.core.looks.menu_hover.take().is_some() && self.core.presets.preview.take().is_some()
        {
            self.schedule();
        }
    }

    /// Ends a hover over a look, rendering the edit again if it was previewed.
    pub(in crate::app) fn end_look_hover(&mut self) {
        if self.core.looks.hover.take().is_some() && self.core.presets.preview.take().is_some() {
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
    filter_host: Option<&'a crate::app::extensions::filters::FilterHost>,
) -> Option<Inputs<'a>> {
    Some(Inputs {
        image: document.full()?,
        recipe: document.edit.recipe(),
        metadata: document.metadata.as_ref()?,
        profiles: &document.profiles,
        lensfun,
        monitor,
        library: None,
        filter_host,
        photo: (document.path.clone(), document.catalog_photo),
    })
}

#[cfg(test)]
mod editor_tests;
