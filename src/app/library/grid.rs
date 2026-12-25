//! The grid, with the filter bar above it and its toolbar below (the
//! editor's, `Editor::library_grid_toolbar`, which holds the magnifier's
//! controls).
use super::Action;
use super::cell::{self, photo_cell};
use crate::app::ui::design::{self, Tone, space, text};
use crate::app::ui::theme;
use crate::catalog::{Photo, PhotoId};
use eframe::egui::{self, Vec2};

impl<
    C: std::ops::DerefMut<Target = super::LibraryCore>,
    U: std::ops::DerefMut<Target = super::LibraryUi>,
> super::LibraryHost<C, U>
{
    /// The grid toolbar's left part: the view buttons, the sort, the cell
    /// style and the count. The magnifier's controls follow it, and then
    /// [`Self::grid_toolbar_end`]; the editor lays them out
    /// (`Editor::library_grid_toolbar`).
    pub(in crate::app) fn grid_toolbar_start(&mut self, ui: &mut egui::Ui) {
        self.view_buttons(ui);
        ui.add_space(space::L);
        self.sort_menu(ui);
        ui.add_space(space::L);
        self.cell_style_menu(ui);
        ui.add_space(space::L);
        ui.small(if self.visible.len() == self.session.photos().len() {
            format!("{} photos", self.session.photos().len())
        } else {
            format!(
                "{} of {} photos",
                self.visible.len(),
                self.session.photos().len()
            )
        });
    }
    /// The grid toolbar's right part, laid out right to left: the
    /// thumbnails' size.
    pub(in crate::app) fn grid_toolbar_end(&mut self, ui: &mut egui::Ui) {
        let palette = theme::palette(ui.ctx());
        ui.spacing_mut().slider_width = 110.;
        crate::app::ui::widgets::named(
            ui.add(egui::Slider::new(&mut self.ui.thumb_size, 110. ..=360.).show_value(false)),
            "Thumbnails",
        );
        ui.label(filter_caption(&palette, "Thumbnails"));
    }
    /// Brings the photos up to date before the filmstrip and the view draw
    /// them, so both show the same order and the same active photo; with the
    /// filmstrip hidden, before the view alone.
    pub(crate) fn prepare(&mut self, ctx: &egui::Context) {
        self.poll_previews();
        self.sync_textures(ctx);
        // Back from Develop, sorted by edit time: edits made there move
        // their photos.
        let pass = ctx.cumulative_pass_nr();
        let returned = std::mem::replace(&mut self.ui.drawn_pass, pass) + 1 < pass;
        if returned && self.filters.sort == super::sort::Sort::EditTime {
            self.sort_keys = None;
            self.filter();
            self.scroll_to_active = true;
        }
        // Photos edited since the Library was last drawn, in Develop or by a
        // batch, leave or join the view filtered by Edit.
        if self.read_edits() {
            self.filter();
            self.scroll_to_active = true;
        }
        // Compare settles its pair, so the strip highlights the photo it shows.
        if self.compare_open() {
            if self.keep_compared_shown().is_some() {
                self.sync_compare_selection();
            } else {
                self.close_compare();
            }
        }
    }
    /// The grid, or the Loupe in its place at the shared `zoom`. `chrome` is
    /// whether the toolbars are drawn: hidden, the view fills the window.
    /// With the `magnifier` on, its lens is drawn over the photo under the
    /// pointer, in the view or in the filmstrip drawn before it.
    pub(in crate::app) fn grid(
        &mut self,
        ui: &mut egui::Ui,
        zoom: &mut crate::app::view::navigator::Zoom,
        chrome: bool,
        mut magnifier: Option<&mut crate::app::view::magnifier::Magnifier>,
        minimap: crate::app::view::minimap::Corner,
        backdrop: crate::app::view::backdrop::Backdrop,
    ) -> Action {
        let action = self.library_view(
            ui,
            zoom,
            chrome,
            magnifier.as_deref_mut(),
            minimap,
            backdrop,
        );
        // Beside the Loupe and Compare, a parked loupe takes the filmstrip's
        // photo, or in Compare, which has two, leaves it be.
        let parked_beside = self.loupe_open() || self.compare_open();
        self.hover_lens_ui(ui, magnifier, parked_beside, minimap, None);
        action
    }
    /// The view [`Self::grid`] shows.
    fn library_view(
        &mut self,
        ui: &mut egui::Ui,
        zoom: &mut crate::app::view::navigator::Zoom,
        chrome: bool,
        magnifier: Option<&mut crate::app::view::magnifier::Magnifier>,
        minimap: crate::app::view::minimap::Corner,
        backdrop: crate::app::view::backdrop::Backdrop,
    ) -> Action {
        self.sync_ui();
        self.auto_stack_window(ui.ctx());
        self.capture_time_window(ui.ctx());
        self.keyword_set_window(ui.ctx());
        self.keyword_list_window(ui.ctx());
        if self.people_open() {
            return self.people_view(ui, chrome);
        }
        // Left by any way, the People view shows everyone when it opens again.
        self.ui.people.view.show_everyone();
        if chrome {
            self.people_offer_bar(ui);
        }
        if self.compare_open() {
            return self.compare(ui, magnifier, minimap);
        }
        // Compare's 1:1 pixels go once it is left, however it was.
        self.ui.release_compare();
        // With the loupe parked, it parks in the grid or Survey, over the
        // photos they draw.
        let parks = magnifier.as_ref().is_some_and(|m| !m.follows());
        if self.survey_open() {
            return self.survey(ui, parks);
        }
        if self.loupe_open() {
            return self.loupe(ui, zoom, magnifier, minimap, backdrop);
        }
        let mut action = Action::None;
        if chrome {
            // Its toolbar is the editor's (`Editor::library_grid_toolbar`),
            // drawn before it.
            self.filter_bar(ui);
        } else {
            // The window's buttons stay over the hidden bar's row: the grid
            // starts under it, so no cell is under them.
            let bar = crate::app::shell::workspace::BAR_HEIGHT;
            ui.add_space(fastframe_titlebar::footprint(ui.ctx(), bar).height);
        }
        // Inset on the photo's backdrop, as the Loupe's photo is.
        let margin = crate::app::shell::workspace::PHOTO_MARGIN;
        let inner = ui.available_width() - 2. * margin;
        let columns = ((inner / self.ui.thumb_size).floor() as usize).max(1);
        let width = (inner / columns as f32).floor().max(80.);
        let height = self.ui.cell_style.height(width);
        // A new cell style keeps the same row at the top of the view.
        let cell_style = self.ui.cell_style;
        let drawn = std::mem::replace(&mut self.ui.drawn_style, cell_style);
        self.grid_columns = columns;
        let mut metadata_edit = None;
        let spacing = ui.spacing().item_spacing;
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("library-grid")
            .auto_shrink(false);
        // The wheel over the parked loupe steps its level instead.
        if parks && self.parked_loupe_has_pointer(ui) {
            scroll = scroll.scroll_source(egui::scroll_area::ScrollSource {
                mouse_wheel: false,
                ..Default::default()
            });
        }
        // A re-sort moved the selected photo: scroll by the rows it moved.
        if drawn != self.ui.cell_style {
            self.ui.grid_kinetic.stop();
            let row = self.ui.grid_offset / drawn.height(width);
            scroll = scroll.vertical_scroll_offset(row * height);
        }
        if let Some((id, before)) = self.keep_in_place.take()
            && let Some(after) = self
                .visible
                .iter()
                .position(|i| self.session.photos()[*i].id == id)
        {
            let rows = (after / columns) as f32 - (before / columns) as f32;
            self.ui.grid_kinetic.stop();
            scroll = scroll.vertical_scroll_offset((self.ui.grid_offset + rows * height).max(0.));
        }
        // For each cell's Add to Collection.
        let collection_tree = self.collection_tree();
        let remove_from = self.collection_removal();
        // Custom Order: photos dropped on a cell go before or after it.
        let reorders = self.reorders_by_drag();
        let mut reorder: Option<(Vec<PhotoId>, usize)> = None;
        crate::app::shell::lights::light(ui.ctx(), ui.available_rect_before_wrap());
        egui::Frame::new()
            .fill(theme::palette(ui.ctx()).photo_backdrop())
            .inner_margin(design::margin_same(margin))
            .show(ui, |ui| {
                // A key moved the active photo: bring its row into view.
                if std::mem::take(&mut self.scroll_to_active)
                    && let Some(at) = self.selection.active.and_then(|id| {
                        self.visible
                            .iter()
                            .position(|i| self.session.photos()[*i].id == id)
                    })
                {
                    self.ui.grid_kinetic.stop();
                    let top = (at / columns) as f32 * height;
                    let view = ui.available_height();
                    if top < self.ui.grid_offset {
                        scroll = scroll.vertical_scroll_offset(top);
                    } else if top + height > self.ui.grid_offset + view {
                        scroll = scroll.vertical_scroll_offset(top + height - view);
                    }
                }
                let glide = self.ui.grid_kinetic.begin(ui);
                self.begin_preview_slot(super::PreviewSlot::Grid);
                let output = scroll.show_rows(
                    ui,
                    height,
                    self.visible.len().div_ceil(columns),
                    |ui, rows| {
                        self.grid_shown = rows.start * columns..rows.end * columns;
                        for row in rows {
                            ui.horizontal(|ui| {
                                for col in 0..columns {
                                    let Some(&index) = self.visible.get(row * columns + col) else {
                                        break;
                                    };
                                    let p = self.session.photos()[index].clone();
                                    let exists = self.is_available(&p.path);
                                    self.request_previews_in(super::PreviewSlot::Grid, &p);
                                    let shown = cell::Shown {
                                        mark: self.mark(p.id),
                                        number: row * columns + col + 1,
                                        available: exists,
                                        copy: self.editable_preview(p.id).map(cell::CopyState::of),
                                        quick: self.in_quick(p.id),
                                        style: self.ui.cell_style,
                                        details: if self.ui.cell_style == cell::Style::Expanded {
                                            self.cell_details(&p)
                                        } else {
                                            String::new()
                                        },
                                        target: self.menu_target(p.id, true),
                                        stacks: self.filters.shows_stacks(),
                                        collections: collection_tree.clone(),
                                        in_collections: self.photo_collections(p.id),
                                        remove_from,
                                        editors: self.external_editors.clone(),
                                        filter_badge: self.core.filter_badge_for(p.id),
                                        pending: self.core.edit_pending(p.id),
                                    };
                                    let texture =
                                        self.drawn_texture(&p).map(|(t, drawn)| (t.id(), drawn));
                                    let cell_texture = self.texture(&p).cloned();
                                    let (response, edit, image) = photo_cell(
                                        ui,
                                        &p,
                                        cell_texture.as_ref(),
                                        shown,
                                        width,
                                        |refresh| self.menu_refusal(&p, exists, refresh),
                                    );
                                    if let (Some(at), Some(texture)) = (image, texture) {
                                        let under = super::hover_lens::Under::Grid;
                                        if parks {
                                            self.note_photo(ui, &p, at, texture, under);
                                        }
                                        if response.hovered() {
                                            self.hover_target(ui, &p, at, texture, under);
                                        }
                                    }
                                    self.drag_photos(ui, &response, &p);
                                    if reorders
                                        && let Some(dropped) =
                                            reorder_target(ui, &response, row * columns + col)
                                    {
                                        reorder = Some(dropped);
                                    }
                                    // The lens over the photo leaves out its tip,
                                    // which would sit beside it.
                                    let response =
                                        if response.hovered() && !self.ui.hover_lens.over(p.id) {
                                            let text = self.hover_text(&p);
                                            response.on_hover_text(text)
                                        } else {
                                            response
                                        };
                                    if response.clicked() {
                                        self.click(p.id, ui.input(|i| i.modifiers));
                                    } else if response.secondary_clicked() {
                                        // A menu on a selected photo acts on the selection.
                                        self.make_active(p.id);
                                    }
                                    // As in Lightroom, a double-click opens the Loupe.
                                    if response.double_clicked() {
                                        self.make_active(p.id);
                                        self.open_loupe();
                                    }
                                    if let Some(edit) = edit {
                                        metadata_edit = Some((p.clone(), edit));
                                    }
                                }
                            });
                        }
                    },
                );
                self.commit_preview_slot(super::PreviewSlot::Grid, 0);
                self.ui.grid_kinetic.end(ui, glide);
                self.note_lens_area(ui, output.inner_rect, super::hover_lens::Under::Grid);
                if parks {
                    self.note_parked_room(ui, output.inner_rect);
                }
                self.ui.grid_offset = output.state.offset.y;
                // Page Up and Page Down move by the rows wholly in view, with
                // half a point's grace for rounding.
                let top = ((output.state.offset.y - 0.5) / height).ceil();
                let bottom =
                    ((output.state.offset.y + output.inner_rect.height() + 0.5) / height).floor();
                self.grid_page_rows = (bottom - top).max(1.) as usize;
            });
        ui.spacing_mut().item_spacing = spacing;
        if let Some((moved, at)) = reorder
            && let Err(e) = self.reorder_shown(moved, at)
        {
            self.messages.fail(format!("Order not changed: {e:#}"));
        }
        if let Some((photo, menu)) = metadata_edit
            && let Some(id) =
                self.photo_action(ui.ctx(), &photo, menu, true, super::Module::Library)
        {
            action = Action::Develop(id);
        }
        action
    }
    /// Carries out a thumbnail menu choice; returns a photo to open in Develop.
    /// A metadata change covers the selection when `whole_selection` (the
    /// grid) and the photo is in it, else that photo alone (the filmstrip).
    pub(super) fn photo_action(
        &mut self,
        ctx: &egui::Context,
        photo: &Photo,
        action: cell::PhotoAction,
        whole_selection: bool,
        module: super::Module,
    ) -> Option<PhotoId> {
        use cell::PhotoAction;
        match action {
            PhotoAction::Develop => return Some(photo.id),
            // Taken by Develop's filmstrip before it gets here.
            PhotoAction::SetReference => {}
            PhotoAction::Reveal => {
                if let Err(e) = crate::platform::reveal::reveal(&photo.path) {
                    self.messages
                        .fail(format!("Could not show {}: {e}", photo.filename));
                }
            }
            PhotoAction::FindOnDisk => self.ask(super::outbox::Request::Find(photo.id)),
            PhotoAction::CopyPath => {
                ctx.copy_text(photo.path.display().to_string());
                self.messages
                    .note(format!("Copied {}", photo.path.display()));
            }
            PhotoAction::Edit(edit) => {
                let ids = if whole_selection && self.selection.selected.contains(&photo.id) {
                    self.selected_ids()
                } else {
                    vec![photo.id]
                };
                if let Err(e) = self.edit_photos(&ids, edit, false) {
                    self.messages
                        .fail(format!("Metadata could not be saved: {e}"));
                }
            }
            PhotoAction::Copy(copy) => self.ask(super::outbox::Request::Copy(copy)),
            PhotoAction::Stack(stack) => {
                let ids = if whole_selection && self.selection.selected.contains(&photo.id) {
                    self.selected_ids()
                } else {
                    vec![photo.id]
                };
                self.stack_action(stack, ids);
            }
            PhotoAction::StackBadge => {
                self.stack_action(super::StackAction::Toggle, vec![photo.id]);
            }
            // The selection when the photo is in it, in the grid and the
            // filmstrip alike, as Export.
            PhotoAction::BuildPreviews(kind) => {
                let scope = self.menu_scope(photo.id);
                self.ask(super::outbox::Request::Previews(
                    super::PreviewsRequest::Build(scope, kind),
                ));
            }
            PhotoAction::DiscardPreviews(kinds) => {
                let scope = self.menu_scope(photo.id);
                self.ask(super::outbox::Request::Previews(
                    super::PreviewsRequest::Discard(scope, kinds),
                ));
            }
            PhotoAction::BuildEditablePreviews => {
                let scope = self.menu_scope(photo.id);
                self.ask(super::outbox::Request::Previews(
                    super::PreviewsRequest::BuildEditable(scope),
                ));
            }
            PhotoAction::DiscardEditablePreviews => {
                let scope = self.menu_scope(photo.id);
                self.ask(super::outbox::Request::Previews(
                    super::PreviewsRequest::DiscardEditable(scope),
                ));
            }
            // The selection the photo is in, from the filmstrip too, as
            // Delete and Export (except in Compare, where the selection is
            // always the Select and Candidate pair).
            PhotoAction::Remove => {
                let ids = self.delete_menu_scope(photo.id, module);
                self.request_removal(ids);
            }
            PhotoAction::Rename => {
                let ids = if whole_selection && self.selection.selected.contains(&photo.id) {
                    self.selected_ids()
                } else {
                    vec![photo.id]
                };
                self.request_rename(ids);
            }
            PhotoAction::Trash => {
                let ids = self.delete_menu_scope(photo.id, module);
                self.request_trash(ids);
            }
            // The selection the photo is in, from the filmstrip too, as
            // Lightroom's.
            PhotoAction::EditCaptureTime => {
                let ids = self.menu_scope(photo.id);
                self.edit_capture_time(ids);
            }
            PhotoAction::SaveMetadata => {
                let ids = if whole_selection && self.selection.selected.contains(&photo.id) {
                    self.selected_ids()
                } else {
                    vec![photo.id]
                };
                self.ask(super::outbox::Request::SaveMetadata(ids));
            }
            PhotoAction::ReadMetadata => {
                let ids = if whole_selection && self.selection.selected.contains(&photo.id) {
                    self.selected_ids()
                } else {
                    vec![photo.id]
                };
                self.ask(super::outbox::Request::Read(ids));
            }
            // The selection's, wherever the menu is: see `MenuTarget`.
            PhotoAction::MergeHdr => {
                if self.menu_target(photo.id, whole_selection).merges() {
                    let ids = self.selected_ids();
                    self.ask(super::outbox::Request::MergeHdr(ids));
                }
            }
            PhotoAction::MergePano => {
                if self.menu_target(photo.id, whole_selection).merges() {
                    let ids = self.selected_ids();
                    self.ask(super::outbox::Request::MergePano(ids));
                }
            }
            PhotoAction::MoveToFolder => {
                let ids = if whole_selection && self.selection.selected.contains(&photo.id) {
                    self.selected_ids()
                } else {
                    vec![photo.id]
                };
                self.ask(super::outbox::Request::File(
                    super::FileRequest::ChooseFolder(ids),
                ));
            }
            PhotoAction::GoToCollection(id) => self.select_collection(id),
            PhotoAction::RemoveFromCollection => {
                let ids = self.delete_menu_scope(photo.id, module);
                self.remove_from_collection(ids);
            }
            PhotoAction::AddToCollection(id) => {
                let ids = if whole_selection && self.selection.selected.contains(&photo.id) {
                    self.selected_ids()
                } else {
                    vec![photo.id]
                };
                if let Err(e) = self.add_to_collection(id, ids) {
                    self.messages.fail(format!("Collection not changed: {e:#}"));
                }
            }
            // As in Lightroom, Export takes the selection the photo is in from
            // every menu, the filmstrip's in Develop and the Loupe too; a photo
            // outside the selection is exported alone.
            PhotoAction::Export { previous } => {
                let ids = self.menu_scope(photo.id);
                self.ask(super::outbox::Request::ExportPhotos(ids, previous));
            }
            PhotoAction::EditIn(which) => {
                let ids = if whole_selection && self.selection.selected.contains(&photo.id) {
                    self.selected_ids()
                } else {
                    vec![photo.id]
                };
                self.ask(super::outbox::Request::EditIn(ids, which));
            }
            PhotoAction::ConfigureEditors => {
                self.ask(super::outbox::Request::ConfigureEditors);
            }
            PhotoAction::ExportCatalog => {
                let ids = if whole_selection && self.selection.selected.contains(&photo.id) {
                    self.selected_ids()
                } else {
                    vec![photo.id]
                };
                let name = match ids.len() {
                    1 => std::path::Path::new(&photo.filename)
                        .file_stem()
                        .map_or_else(String::new, |s| s.to_string_lossy().into_owned()),
                    _ => "Selected Photos".into(),
                };
                self.ask(super::outbox::Request::Export(
                    super::CatalogExportRequest {
                        name,
                        scope: crate::catalog::ExportScope::Photos(ids),
                        removal: None,
                    },
                ));
            }
        }
        None
    }
    /// Lets a grid cell be dragged onto a folder: the selection when the
    /// photo is in it, else the photo, with a count following the pointer.
    fn drag_photos(&self, ui: &egui::Ui, response: &egui::Response, photo: &Photo) {
        let Some(count) = drag_payload(response, || self.menu_scope(photo.id)) else {
            return;
        };
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        let Some(pos) = ui.ctx().pointer_latest_pos() else {
            return;
        };
        let palette = theme::palette(ui.ctx());
        let layer = egui::LayerId::new(egui::Order::Tooltip, ui.id().with("dragged-photos"));
        let painter = ui.ctx().layer_painter(layer);
        let mut corner = pos + egui::Vec2::splat(10.);
        if let Some(texture) = self.texture(photo) {
            let size = texture.size_vec2();
            let size = size * (72. / size.x.max(size.y));
            let rect = egui::Rect::from_min_size(corner, size);
            let uv = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.));
            painter.image(texture.id(), rect, uv, egui::Color32::from_white_alpha(220));
            corner = rect.right_bottom();
        }
        let text = painter.layout_no_wrap(
            count.to_string(),
            egui::FontId::proportional(text::SMALL),
            palette.tone(Tone::STRONG),
        );
        let badge = egui::Rect::from_center_size(corner, text.size() + egui::vec2(10., 4.));
        painter.rect_filled(badge, badge.height() / 2., palette.selected_marker());
        painter.galley(
            badge.center() - text.size() / 2.,
            text,
            palette.tone(Tone::STRONG),
        );
    }
}
impl<
    C: std::ops::DerefMut<Target = super::LibraryCore>,
    U: std::ops::DerefMut<Target = super::LibraryUi>,
> super::LibraryHost<C, U>
{
    /// What a photo's menu acts on: the selection when it is one of several
    /// selected and the menu takes the selection (`whole_selection`), else
    /// the photo alone.
    pub(super) fn menu_target(&self, id: PhotoId, whole_selection: bool) -> cell::MenuTarget {
        let in_selection =
            self.selection.selected.contains(&id) && self.selection.selected.len() > 1;
        match (in_selection, whole_selection) {
            (false, _) => cell::MenuTarget::Photo,
            (true, false) => cell::MenuTarget::PhotoInSelection,
            (true, true) => cell::MenuTarget::Selection,
        }
    }
    /// The selection when `id` is part of it, else `id` alone.
    fn menu_scope(&self, id: PhotoId) -> Vec<PhotoId> {
        if self.selection.selected.contains(&id) {
            self.selected_ids()
        } else {
            vec![id]
        }
    }
    /// Like [`Self::menu_scope`], except in Library Compare where
    /// `selection.selected` is always the Select and Candidate pair: deleting
    /// or removing from the filmstrip menu there acts only on the right-clicked
    /// photo so it never takes the keeper with the candidate.
    fn delete_menu_scope(&self, id: PhotoId, module: super::Module) -> Vec<PhotoId> {
        if module == super::Module::Library && self.compare_open() {
            vec![id]
        } else {
            self.menu_scope(id)
        }
    }
    /// Lightroom's Sort: the order from a menu, its direction from the arrow.
    fn sort_menu(&mut self, ui: &mut egui::Ui) {
        let palette = theme::palette(ui.ctx());
        ui.label(filter_caption(&palette, "Sort"));
        let mut changed = false;
        ui.menu_button(
            egui::RichText::new(super::sort::name(self.filters.sort)).size(text::SMALL),
            |ui| {
                // A plain collection's own order first, as Lightroom lists it.
                let custom = self.has_custom_order().then_some(super::sort::Sort::Custom);
                for sort in custom.into_iter().chain(super::sort::Sort::ALL) {
                    if ui
                        .selectable_label(self.filters.sort == sort, super::sort::name(sort))
                        .clicked()
                    {
                        self.filters.sort = sort;
                        changed = true;
                        ui.close();
                    }
                }
            },
        )
        .response
        .on_hover_text("Sort the photos by");
        let arrow = if self.filters.reverse { "↓" } else { "↑" };
        if ui
            .add(
                egui::Button::new(egui::RichText::new(arrow).size(text::SMALL))
                    .small()
                    .frame(false),
            )
            .on_hover_text("Reverse the sort order")
            .clicked()
        {
            self.filters.reverse = !self.filters.reverse;
            changed = true;
        }
        if changed {
            self.sort_chosen();
            self.filter();
            self.scroll_to_active = true;
        }
    }
    /// The grid cell style, from a menu as well as J.
    fn cell_style_menu(&mut self, ui: &mut egui::Ui) {
        let keys = crate::app::shell::shortcuts::keys_text("J");
        ui.menu_button(
            egui::RichText::new(self.ui.cell_style.name())
                .size(text::SMALL)
                .color(theme::palette(ui.ctx()).tone(Tone::SECONDARY)),
            |ui| {
                for style in cell::Style::ALL {
                    if ui
                        .selectable_label(self.ui.cell_style == style, style.name())
                        .clicked()
                    {
                        self.ui.cell_style = style;
                        ui.close();
                    }
                }
            },
        )
        .response
        .on_hover_text(format!("How grid cells show their photos ({keys} cycles)"));
    }
}
pub(super) fn filter_caption(palette: &theme::Palette, text: &str) -> egui::RichText {
    egui::RichText::new(text)
        .size(text::SMALL)
        .color(palette.tone(Tone::SECONDARY))
}

/// How far the pointer goes from where it was pressed before photos are
/// dragged; less is a click gone astray.
const DRAG_DISTANCE: f32 = 8.;

/// Drags the photos `ids` gives from cell `response`, once the pointer is
/// [`DRAG_DISTANCE`] from where it was pressed; how many while they are
/// dragged.
pub(super) fn drag_payload(
    response: &egui::Response,
    ids: impl FnOnce() -> Vec<PhotoId>,
) -> Option<usize> {
    drag_once(response, || super::DraggedPhotos(ids())).map(|p| p.0.len())
}

/// Drags what `payload` makes from `response`, once the pointer is
/// [`DRAG_DISTANCE`] from where it was pressed; it while it is dragged.
/// Escape (egui's) ends the drag: it doesn't start again until the button
/// is pressed again.
pub(super) fn drag_once<P: std::any::Any + Send + Sync>(
    response: &egui::Response,
    payload: impl FnOnce() -> P,
) -> Option<std::sync::Arc<P>> {
    let ctx = &response.ctx;
    let key = response.id.with("photo-drag");
    if !response.dragged() {
        ctx.data_mut(|d| d.remove::<bool>(key));
        return None;
    }
    let started = ctx.data(|d| d.get_temp::<bool>(key));
    match started {
        // Under way, or ended by Escape.
        Some(true) => egui::DragAndDrop::payload::<P>(ctx),
        Some(false) => None,
        None => {
            let far = ctx.input(|i| {
                i.pointer
                    .press_origin()
                    .zip(i.pointer.latest_pos())
                    .is_some_and(|(from, to)| from.distance(to) >= DRAG_DISTANCE)
            });
            if !far {
                return None;
            }
            ctx.data_mut(|d| d.insert_temp(key, true));
            // Not `dnd_set_drag_payload`: it takes the payload only on the
            // frame egui's own drag starts, a few points before this one.
            egui::DragAndDrop::set_payload(ctx, payload());
            egui::DragAndDrop::payload::<P>(ctx)
        }
    }
}

/// A grid cell, shown at `at`, as a place to drop photos in Custom Order:
/// a bar marks the side they would go to, before the cell or after it, and
/// the photos and their place are returned once they are dropped.
pub(super) fn reorder_target(
    ui: &egui::Ui,
    response: &egui::Response,
    at: usize,
) -> Option<(Vec<PhotoId>, usize)> {
    let hovered = response.dnd_hover_payload::<super::DraggedPhotos>()?;
    let rect = response.rect;
    let after = ui
        .ctx()
        .pointer_latest_pos()
        .is_some_and(|p| p.x > rect.center().x);
    let x = if after { rect.right() } else { rect.left() };
    let palette = theme::palette(ui.ctx());
    ui.painter().line_segment(
        [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
        egui::Stroke::new(3., palette.selected_marker()),
    );
    drop(hovered);
    let dropped = super::tree::released::<super::DraggedPhotos>(response)?;
    Some((dropped.0.clone(), at + usize::from(after)))
}
