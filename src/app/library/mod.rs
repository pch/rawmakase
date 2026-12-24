//! Catalog browsing; thumbnail work is bounded and independent of RAW development.
#[cfg(test)]
use crate::catalog::{Catalog, FolderId, RootId};
use crate::catalog::{Photo, PhotoId};
#[cfg(test)]
use crate::catalog_session::Opened;
use anyhow::Result;
use eframe::egui;
#[cfg(test)]
use std::collections::HashSet;
use std::ops::{Deref, DerefMut};

pub(in crate::app) use cell::{
    EDIT_IN_SHORTCUT, EXPORT_SHORTCUTS, PhotoAction, copy_suffix, edit_in_submenu,
};
pub(in crate::app) use collection_core::NewCollection;
pub(in crate::app) use collections_core::ListedCollection;
pub(crate) use core::LibraryCore;
pub(in crate::app) use descriptive::parse_keywords;
pub(crate) use filmstrip::{DraggedPhoto, Module, Pick};
pub(in crate::app) use people::FaceModels;
pub(crate) use place::Place;
#[cfg(test)]
pub(in crate::app) use previews::EditSource;
pub(in crate::app) use previews::{Pace, PreviewAi, PreviewDefaults};
pub(in crate::app) use refusal::{Refusal, RenderedFrom, Unusable, develop_refusal};
pub(in crate::app) use requests::DeleteKey;
pub(crate) use requests::{
    Action, CatalogExportRequest, CopyAction, FileRequest, FolderRemoval, PreviewsRequest,
};
pub(in crate::app) use screen::ScreenSlot;
pub(crate) use sidebar::take_folder_filter_escape;
pub(in crate::app) use stacks_core::StackAction;
pub(in crate::app) use textures::{PreviewSlot, SlotDemand};
pub(in crate::app) use thumbnails::thumbnail_of;
pub(crate) use volumes_core::remember_drives_in;

/// Folders being dragged in the Folders panel, by root and logical path
/// ("" for a root itself): one, or several chosen together; named `name`
/// as the pointer shows them.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DraggedFolder {
    pub folders: Vec<(crate::catalog::RootId, String)>,
    pub name: String,
}
/// A collection or set being dragged in the Collections panel, with the
/// set it is in and every collection and set inside it, which it can't be
/// dropped into.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DraggedCollection {
    pub id: crate::catalog::CollectionId,
    pub parent: Option<crate::catalog::CollectionId>,
    pub inside: std::collections::HashSet<crate::catalog::CollectionId>,
    pub name: String,
    pub set: bool,
}
/// Photos being dragged from the grid: the selection, or the photo dragged
/// when it isn't in it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DraggedPhotos(pub Vec<PhotoId>);

/// `egui`-side Library UI state paired with a [`LibraryCore`] instance.
pub(crate) struct LibraryUi {
    /// Matches [`LibraryCore::instance_id`] so replacing the open catalog
    /// resets UI caches, textures, and open dialogs automatically.
    pub(in crate::app) instance_id: u64,
    /// The sidebar's folder and collection trees, built once per change to
    /// the catalog's lists rather than every frame: the sidebar draws in
    /// Develop too, whose frames come fast while a slider moves.
    sidebar_trees: Option<std::sync::Arc<sidebar::Trees>>,
    thumb_size: f32,
    /// How grid cells show their photos (J).
    cell_style: cell::Style,
    /// The pass Cmd+F was pressed in: the Search field takes the keyboard if
    /// the bar is drawn in that pass, and the request lapses otherwise.
    focus_search: Option<u64>,
    /// The frame the Library was last drawn in, to notice it showing again.
    drawn_pass: u64,
    /// The style the grid was last drawn with, to keep its rows in place
    /// when it changes.
    drawn_style: cell::Style,
    /// The Metadata filter's strip and Find fields.
    metadata_bar: metadata_bar::MetadataBar,
    /// Create or Edit Smart Collection, while open.
    smart_editor: Option<smart_editor::SmartEditor>,
    strip: filmstrip::State,
    gpu: texture_cache::LibraryTextureCache,
    copy_names: copy_name::CopyNames,
    /// Title, caption and the other descriptive fields being shown or typed.
    fields: metadata_fields::Fields,
    /// The map under the GPS row, off until Preferences turns it on.
    map: map::Map,
    keyword_list: keyword_list::KeywordList,
    keyword_sets: keyword_sets::KeywordSetPanel,
    loupe: loupe::Loupe,
    compare: compare::Compare,
    /// The magnifier over Survey's photos, the grid's and the filmstrip's.
    hover_lens: hover_lens::HoverLens,
    /// What the People view and the Loupe show of finding people.
    people: people::PeopleUi,
    stamps: stage::Stamps,
    /// Create Collection…, Rename… or Delete's question, while open.
    collection_dialog: Option<collection_edit::CollectionDialog>,
    /// Auto-Stack by Capture Time's window, while it is open.
    auto_stack: Option<stacks::AutoStack>,
    /// Edit Capture Time's window, while it is open.
    capture_time: Option<capture_time::CaptureTimeEdit>,
    /// The Loupe's Info overlay.
    loupe_info: photo_info::Overlay,
    /// The grid's scroll offset last frame.
    grid_offset: f32,
    /// The grid's glide after a trackpad swipe.
    grid_kinetic: kinetic::Kinetic,
    /// Immediate-mode `egui` frame tracking: which consumer slots committed
    /// during the current draw pass so un-drawn consumers are explicitly cleared
    /// at pass end without disturbing retained-mode callers.
    frame_preview_slots: [bool; PreviewSlot::COUNT],
    frame_screen_slots: [bool; ScreenSlot::COUNT],
}

impl LibraryUi {
    pub(in crate::app) fn new(
        instance_id: u64,
        wake: crate::app::shell::host::Wake,
        libraries: &crate::libraries::Libraries,
        keyword_sets: &crate::keyword_sets::KeywordSets,
    ) -> Self {
        let compare = compare::Compare::new(wake.clone());
        let hover_lens = hover_lens::HoverLens::new(wake.clone());
        let loupe = loupe::Loupe::new(wake);
        let mut map = map::Map::new();
        map.keep_tiles_in(libraries.cache_dir.as_deref());
        let mut sets = keyword_sets::KeywordSetPanel::default();
        sets.set_store(keyword_sets.clone());
        Self {
            instance_id,
            sidebar_trees: None,
            thumb_size: 190.,
            cell_style: Default::default(),
            focus_search: None,
            drawn_style: Default::default(),
            drawn_pass: 0,
            metadata_bar: Default::default(),
            smart_editor: None,
            strip: filmstrip::State::default(),
            gpu: texture_cache::LibraryTextureCache::default(),
            copy_names: Default::default(),
            fields: Default::default(),
            map,
            keyword_list: Default::default(),
            keyword_sets: sets,
            collection_dialog: None,
            auto_stack: None,
            capture_time: None,
            loupe,
            compare,
            hover_lens,
            people: Default::default(),
            stamps: Default::default(),
            loupe_info: Default::default(),
            grid_offset: 0.,
            grid_kinetic: Default::default(),
            frame_preview_slots: [false; PreviewSlot::COUNT],
            frame_screen_slots: [false; ScreenSlot::COUNT],
        }
    }

    pub(super) fn forget_loupe_stored(&mut self) {
        self.loupe.forget_stored();
    }

    pub(super) fn loupe_renew(&mut self, path: &std::path::Path) {
        self.loupe.renew(path);
    }

    #[cfg(test)]
    pub(in crate::app) fn set_loupe_previews_for_tests(
        &mut self,
        wake: crate::app::shell::host::Wake,
        previews: crate::catalog::preview_cache::Previews,
    ) {
        self.loupe = loupe::Loupe::with_previews(wake, previews);
    }

    #[cfg(test)]
    pub(in crate::app) fn loupe_regions_full_for_tests(&self) -> Option<[u32; 2]> {
        self.loupe.regions.full
    }

    #[cfg(test)]
    pub(in crate::app) fn loupe_lens_loaded_for_tests(&self) -> bool {
        self.loupe.regions.lens.is_some()
    }

    #[cfg(test)]
    pub(in crate::app) fn loupe_texture_id_for_tests(&self) -> Option<egui::TextureId> {
        self.loupe.texture().map(|t| t.id())
    }

    /// Applies deferred invalidation signals recorded by headless [`LibraryCore`]
    /// operations so `egui` widgets and texture caches stay in sync.
    pub(in crate::app) fn sync(&mut self, core: &mut LibraryCore) {
        let signals = std::mem::take(&mut core.ui_signals);
        if signals.sidebar_trees_dirty {
            self.sidebar_trees = None;
        }
        if signals.copy_names_clear {
            self.copy_names.clear();
        }
        if signals.fields_clear {
            self.fields.clear();
        }
        if signals.fields_reload {
            self.fields.reload();
        }
        if signals.compare_restored {
            self.compare.restored = true;
        }
        if let Some(display) = signals.display_changed {
            self.compare.set_display(&display);
            self.hover_lens.regions.set_display(display.clone());
            self.loupe.set_display(display);
        }
        for path in signals.renewed_files {
            // A file saved again is read again, from its new version, and its
            // 1:1 preview looked up again once rebuilt.
            self.forget_compare_one_to_one();
            self.hover_lens.forget_one_to_one();
            self.people.renew(&path);
            self.loupe.renew(&path);
        }
        if signals.gpu_prune_previews {
            self.gpu.prune_previews(&core.cache);
        }
        if signals.one_to_one_stale {
            self.forget_compare_one_to_one();
            self.hover_lens.forget_one_to_one();
            self.loupe.forget_stored();
        }
        if signals.gpu_prune_screen {
            self.gpu.prune_screen(&core.screen);
        }
        if signals.gpu_prune_zoom {
            self.gpu.prune_zoom(&self.loupe.regions);
        }
        if signals.open_auto_stack {
            self.auto_stack = Some(stacks::AutoStack::default());
        }
        if signals.open_save_quick {
            self.collection_dialog = Some(collection_edit::CollectionDialog::SaveQuick {
                name: String::new(),
                clear: false,
                focused: false,
            });
        }
        self.people
            .sync(signals.people_forgotten, signals.people_crops_retry);
        core.auto_stack_modal_open = self.auto_stack.is_some();
    }
}

/// Pairs a [`LibraryCore`] with its [`LibraryUi`], either owned (for standalone
/// tests) or mutably borrowed from [`crate::app::Editor`].
pub(crate) struct LibraryHost<C = Box<LibraryCore>, U = Box<LibraryUi>> {
    pub(in crate::app) core: C,
    pub(in crate::app) ui: U,
}

#[cfg(test)]
pub(crate) type Library = LibraryHost<Box<LibraryCore>, Box<LibraryUi>>;
pub(in crate::app) type LibraryView<'a> = LibraryHost<&'a mut LibraryCore, &'a mut LibraryUi>;

impl<C: Deref<Target = LibraryCore>, U> Deref for LibraryHost<C, U> {
    type Target = LibraryCore;
    fn deref(&self) -> &LibraryCore {
        &self.core
    }
}

impl<C: DerefMut<Target = LibraryCore>, U> DerefMut for LibraryHost<C, U> {
    fn deref_mut(&mut self) -> &mut LibraryCore {
        &mut self.core
    }
}

#[cfg(test)]
impl Library {
    /// The Library over a catalog read with [`crate::catalog_session::CatalogSession::open`], whose
    /// previews open and resolve photos with `libraries`, whose photo info
    /// is read with its lens profiles and whose map keeps its tiles in its
    /// cache folder, offering `keyword_sets`.
    pub(crate) fn new(
        opened: Opened,
        ctx: egui::Context,
        libraries: &crate::libraries::Libraries,
        keyword_sets: &crate::keyword_sets::KeywordSets,
    ) -> Self {
        let waker = wake(&ctx);
        let core = Box::new(LibraryCore::new_inner(
            opened,
            waker.clone(),
            libraries,
            None,
        ));
        let ui = Box::new(LibraryUi::new(
            core.instance_id,
            waker,
            libraries,
            keyword_sets,
        ));
        let mut host = Self { core, ui };
        host.sync_ui();
        host
    }

    /// Opens the catalog at `path` with no imported libraries or caches, for
    /// tests.
    #[cfg(test)]
    pub(crate) fn load(path: &std::path::Path, ctx: egui::Context) -> Result<Self> {
        let opened = crate::catalog_session::CatalogSession::open(&path.into())?;
        Ok(Self::new(
            opened,
            ctx,
            &Default::default(),
            &Default::default(),
        ))
    }
}

impl<C: Deref<Target = LibraryCore>, U: Deref<Target = LibraryUi>> LibraryHost<C, U> {
    /// The photo's preview: its edit once rendered, else the embedded one.
    pub(super) fn texture(&self, photo: &Photo) -> Option<&egui::TextureHandle> {
        self.ui.gpu.preview_texture(photo, &self.core.cache)
    }

    /// [`Self::texture`], and whether it is the edit's render or the photo
    /// as its file holds it, which for a RAW is the camera's preview,
    /// neither cropped nor turned by the edit.
    fn drawn_texture(&self, photo: &Photo) -> Option<(&egui::TextureHandle, hover_lens::Drawn)> {
        let drawn = if self.core.cache.has_edited(photo.id) {
            hover_lens::Drawn::Edit
        } else {
            hover_lens::Drawn::File
        };
        self.texture(photo).map(|texture| (texture, drawn))
    }

    /// The Library's cached preview for a photo, if one is loaded.
    pub(in crate::app) fn thumbnail(&self, id: PhotoId) -> Option<&egui::TextureHandle> {
        self.texture(self.core.photo(id)?)
    }

    pub(in crate::app) fn preview_progress(&self, ui: &mut egui::Ui) {
        previews::progress_ui::show(
            &self.core.cache.progress,
            ui,
            self.core.cache.edits_pending,
            !self.core.cache.ahead.is_empty(),
            self.core.cache.stand_ins.len(),
            self.core.availability.checking_progress(),
        );
    }

    /// Whether a Copy Name or metadata field holds typing not saved yet.
    pub(in crate::app) fn has_drafts(&self) -> bool {
        self.ui.copy_names.is_unsaved(self.core.session.photos()) || self.has_unsaved_fields()
    }
}

impl<C: DerefMut<Target = LibraryCore>, U: DerefMut<Target = LibraryUi>> LibraryHost<C, U> {
    pub(in crate::app) fn sync_ui(&mut self) {
        self.ui.sync(&mut self.core);
    }

    /// Reads the catalog again when photos were only added, as by a photo
    /// source's report: no id changed, so the metadata fields are read again
    /// rather than forgotten, and a keyword being typed (never saved until
    /// Enter) stays with the photos it is typed for. Callers save the other
    /// drafts first ([`Self::commit_drafts`]); one that couldn't be saved stays
    /// pending. When the catalog can't be read, everything stays as it was:
    /// unlike after [`LibraryCore::reread_after`], every photo listed is still
    /// there.
    pub(in crate::app) fn reread_after_added(&mut self) -> Result<()> {
        let unsaved = self.has_unsaved_fields();
        let copy_name = self.ui.copy_names.is_unsaved(self.core.session.photos());
        self.core.reload_after_added()?;
        self.core.check_files();
        let fields = std::mem::take(&mut self.ui.fields);
        let copy_names = std::mem::take(&mut self.ui.copy_names);
        self.sync_ui();
        self.ui.fields = fields;
        if !unsaved {
            self.ui.fields.reload();
        }
        if copy_name {
            self.ui.copy_names = copy_names;
        }
        Ok(())
    }

    /// Shows the Metadata panel's map from `source`, or none; the workspace
    /// sets it every frame.
    pub(in crate::app) fn set_map(&mut self, source: Option<map::Source>) {
        self.ui.map.set_source(source);
    }

    /// Ends the map's tile workers at exit; they are then waited for.
    pub(in crate::app) fn close_map(&mut self) -> Vec<crate::app::task::Stopping> {
        self.ui.map.close()
    }

    /// Uploads newly arrived preview CPU buffers to `egui` GPU textures and
    /// drops any evicted or replaced handles. O(1) when nothing changed.
    pub(in crate::app) fn sync_textures(&mut self, ctx: &egui::Context) {
        self.sync_ui();
        let core = &mut *self.core;
        let ui = &mut *self.ui;
        ui.gpu.sync_previews(ctx, &mut core.cache);
        ui.gpu.prune_screen(&core.screen);
        ui.gpu.prune_zoom(&ui.loupe.regions);
    }

    /// Starts an immediate-mode `egui` draw pass for tracking which preview
    /// consumer slots draw this frame without disturbing previously committed
    /// demand until each slot commits or [`Self::end_egui_demand_pass`] clears
    /// un-drawn consumers.
    pub(in crate::app) fn begin_egui_demand_pass(&mut self) {
        self.ui.frame_preview_slots = [false; PreviewSlot::COUNT];
        self.ui.frame_screen_slots = [false; ScreenSlot::COUNT];
    }

    /// Ends an immediate-mode `egui` draw pass: clears any consumer slot that
    /// was not drawn this frame without clobbering active consumers, and at
    /// full pace asks for edited previews ahead of the grid's visible range.
    pub(in crate::app) fn end_egui_demand_pass(&mut self) {
        for slot in PreviewSlot::ALL {
            if !self.ui.frame_preview_slots[slot.index()] {
                self.core.cache.clear_slot(slot);
            }
        }
        for slot in ScreenSlot::ALL {
            if !self.ui.frame_screen_slots[slot.index()] {
                self.core.screen.clear_slot(slot);
            }
        }
        self.core.request_ahead();
    }

    /// Begins collecting a fresh pass of thumbnail/edited-preview demand for
    /// `slot`.
    pub(in crate::app) fn begin_preview_slot(&mut self, slot: PreviewSlot) {
        self.core.cache.begin_slot(slot);
    }

    /// Commits `slot`'s demand collected since [`Self::begin_preview_slot`]
    /// with its `shown_at_once` cache floor, marking it drawn in the current
    /// `egui` pass.
    pub(in crate::app) fn commit_preview_slot(&mut self, slot: PreviewSlot, shown_at_once: usize) {
        self.ui.frame_preview_slots[slot.index()] = true;
        self.core.cache.commit_slot(slot, shown_at_once);
    }

    /// Replaces `slot`'s demand directly (for retained-mode frontends and
    /// tests) and republishes the cross-consumer union.
    #[allow(dead_code)]
    pub(in crate::app) fn set_preview_demand(&mut self, slot: PreviewSlot, demand: SlotDemand) {
        self.ui.frame_preview_slots[slot.index()] = true;
        self.core.set_preview_demand(slot, demand);
    }

    /// Begins collecting a fresh pass of screen-preview demand for `slot`.
    pub(in crate::app) fn begin_screen_slot(&mut self, slot: ScreenSlot) {
        self.core.screen.begin_slot(slot);
    }

    /// Commits `slot`'s screen-preview demand collected since
    /// [`Self::begin_screen_slot`], marking it drawn in the current `egui` pass.
    pub(in crate::app) fn commit_screen_slot(&mut self, slot: ScreenSlot) {
        self.ui.frame_screen_slots[slot.index()] = true;
        self.core.screen.commit_slot(slot);
    }

    /// Saves a Copy Name or metadata field still being typed, e.g. when the
    /// Library panel goes away before the field loses focus. On failure it
    /// stays pending, to be saved again or discarded.
    pub(in crate::app) fn commit_drafts(&mut self) -> Result<()> {
        let changed = self.ui.copy_names.commit(&mut self.core.session)?;
        if changed {
            self.core.filter();
        }
        self.commit_fields()
    }

    #[cfg(test)]
    pub(in crate::app) fn set_display(&mut self, profile: Option<std::path::PathBuf>) {
        self.core.set_display(profile);
        self.sync_ui();
    }

    #[cfg(test)]
    pub(in crate::app) fn create_virtual_copy(
        &mut self,
        id: PhotoId,
    ) -> Result<crate::catalog_session::Committed<PhotoId>> {
        let made = self.core.create_virtual_copy(id);
        self.sync_ui();
        made
    }

    #[cfg(test)]
    pub(in crate::app) fn remove_virtual_copy(
        &mut self,
        id: PhotoId,
    ) -> Result<crate::catalog_session::Committed<Option<PhotoId>>> {
        let removed = self.core.remove_virtual_copy(id);
        self.sync_ui();
        removed
    }

    /// Types `text` as virtual copy `copy`'s Copy Name, as the row would,
    /// without pressing Enter.
    #[cfg(test)]
    pub(in crate::app) fn type_copy_name_for_tests(&mut self, copy: PhotoId, text: &str) {
        self.sync_ui();
        self.ui.copy_names.draft = Some((copy, text.into()));
    }

    /// Types `text` into Add Keywords for the photos shown, as the panel
    /// would, without pressing Enter.
    #[cfg(test)]
    pub(in crate::app) fn type_keyword_for_tests(&mut self, text: &str) {
        self.sync_ui();
        self.sync_fields();
        self.ui.fields.keyword_entry = text.into();
    }

    /// What Add Keywords holds once the panel has read the photos shown.
    #[cfg(test)]
    pub(in crate::app) fn keyword_entry_for_tests(&mut self) -> String {
        self.sync_ui();
        self.sync_fields();
        self.ui.fields.keyword_entry.clone()
    }

    /// Types `text` into the Metadata panel's Note field for the photos shown,
    /// without leaving the field.
    #[cfg(test)]
    pub(in crate::app) fn type_note_for_tests(&mut self, text: &str) {
        self.sync_ui();
        self.sync_fields();
        self.ui.fields.drafts.note = text.into();
        self.ui.fields.mark_note_edited_for_tests();
    }

    /// Draws the Metadata panel's editable fields for one frame, running the
    /// same reload and draft-commit path the UI runs.
    #[cfg(test)]
    pub(in crate::app) fn draw_metadata_fields_for_tests(&mut self, ctx: &egui::Context) {
        self.sync_ui();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| self.metadata_fields(ui));
        output.textures_delta.clear();
    }

    #[cfg(test)]
    pub(in crate::app) fn set_copy_name_draft(&mut self, id: PhotoId, name: &str) {
        self.sync_ui();
        self.ui.copy_names.draft = Some((id, name.into()));
    }

    /// Drops a Copy Name or metadata field that could not be saved, e.g.
    /// closing without saving.
    pub(in crate::app) fn discard_drafts(&mut self) {
        self.ui.copy_names.clear();
        self.ui.fields.clear();
    }
}

pub(in crate::app) mod batch;
mod capture_time;
#[cfg(test)]
mod capture_time_tests;
/// Lightroom-style grid cells: the label tints the cell, while selection uses
/// a lighter surround instead of the app's blue button fill.
mod cell;
use rawmakase_app::app::library::collection_core;
mod collection_edit;
mod collections;
use rawmakase_app::app::library::collections_core;
#[cfg(test)]
mod collections_tests;
mod compare;
mod copy_name;
pub(in crate::app) use rawmakase_app::app::library::core;
use rawmakase_app::app::library::descriptive;
pub(in crate::app) mod editable_previews;
pub(in crate::app) use rawmakase_app::app::library::editable_previews_worker;
#[cfg(test)]
mod editor_tests;
use rawmakase_app::app::library::facets;
pub(crate) mod filmstrip;
use rawmakase_app::app::library::filter;
mod filter_bar;
use rawmakase_app::app::library::folder_selection;
mod grid;
mod hover_lens;
#[cfg(test)]
mod hover_lens_tests;
#[cfg(test)]
mod import_stacks_tests;
mod info;
use rawmakase_app::app::library::keyword_entry;
mod keyword_list;
mod keyword_sets;
#[cfg(test)]
mod keyword_tests;
mod kinetic;
mod layout;
mod loupe;
pub(in crate::app) mod map;
mod metadata_bar;
mod metadata_fields;
#[cfg(test)]
mod monitor_tests;
#[cfg(test)]
mod no_preview_tests;
pub(in crate::app) mod people;
pub(in crate::app) use rawmakase_app::app::library::outbox;
#[cfg(test)]
mod outbox_tests;
mod photo_info;
pub(in crate::app) mod photo_metadata;
pub(in crate::app) use rawmakase_app::app::library::place;
pub(in crate::app) mod preview_build;
pub(in crate::app) use rawmakase_app::app::library::preview_build_worker;
pub(in crate::app) mod previews;
use rawmakase_app::app::library::quick;
pub(in crate::app) use rawmakase_app::app::library::refusal;
pub(in crate::app) use rawmakase_app::app::library::requests;
mod rows;
use rawmakase_app::app::library::screen;
mod selection;
use rawmakase_app::app::library::selection_state;
pub(in crate::app) mod sidebar;
pub(in crate::app) use rawmakase_app::app::library::sidebar_core;
pub(in crate::app) use rawmakase_app::app::library::sidecar_writer;
#[cfg(test)]
mod sidecar_writer_tests;
#[cfg(test)]
pub(in crate::app) use rawmakase_app::app::library::smart;
pub(in crate::app) mod smart_editor;
#[cfg(test)]
mod smart_tests;
use rawmakase_app::app::library::sort;
mod stacks;
use rawmakase_app::app::library::stacks_core;
#[cfg(test)]
pub(in crate::app) mod stacks_tests;
mod stage;
mod survey;
pub(in crate::app) use rawmakase_app::app::library::sync;
mod sync_editor;
#[cfg(test)]
mod tests;
mod texture_cache;
use rawmakase_app::app::library::textures;
pub(in crate::app) use rawmakase_app::app::library::thumbnails;
mod tree;
use rawmakase_app::app::library::tree_core;
pub(in crate::app) use rawmakase_app::app::library::undo_commands;
mod views;
mod volumes;
use rawmakase_app::app::library::volumes_core;
use rawmakase_app::app::library::zoom;
#[cfg(test)]
use thumbnails::thumbnail;

/// Asks `ctx` for a repaint, for a background read with something to show.
fn wake(ctx: &egui::Context) -> crate::catalog_session::Wake {
    let ctx = ctx.clone();
    std::sync::Arc::new(move || ctx.request_repaint())
}
