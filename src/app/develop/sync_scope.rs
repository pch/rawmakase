//! The Sync Scope popover: the settings Auto Sync and Sync Now carry to the
//! other selected photos, with Sync Now below them.
//!
//! It opens from the arrow of Auto Sync's split button in Develop's filmstrip
//! bar, from the Library's Sync Settings… button, and from Cmd+Shift+S in
//! either module. It sits on top of what opened it, as Before's drop-down
//! does, with no backdrop and no fade, so the photo stays in view. A change is kept as it is made ([`Editor::set_sync_groups`]);
//! there is no Cancel, and clicking outside or Escape closes it. Nothing is
//! written to a photo until Sync Now, or an edit with Auto Sync on.
//! Once Sync Now has written every photo, "In sync" shows beside it until
//! applying again could change something ([`Editor::sync_applied`]).
use crate::app::Editor;
use crate::app::develop::group_checklist::{self, GroupsFor};
use crate::app::library::sync::BatchChange;
use crate::app::ui::design::{self, Tone, space, text};
use crate::app::ui::theme;
use crate::catalog::PhotoId;
use crate::model::recipe::Recipe;
use crate::model::settings_groups::GroupSelection;
use eframe::egui::{self, Vec2};

/// The least height its list of settings takes, scrolling, however little room
/// there is above what opened it.
const LEAST_LIST: f32 = 120.;
/// The room the popover's heading, its footer and its margins take beside
/// the list.
const CHROME: f32 = 120.;

/// Whether the popover is open, and what it opens above.
#[derive(Default)]
pub(in crate::app) struct SyncScope {
    pub(in crate::app) open: bool,
    /// Where the control that opened it is, as last drawn; without one it opens
    /// at the bottom of the window.
    anchor: Option<egui::Rect>,
    /// It was shown last frame, so a click outside it now closes it.
    shown: bool,
    /// What Sync Now is writing, until its batch finishes.
    asked: Option<Applied>,
    /// What the last Sync Now wrote, in full.
    applied: Option<Applied>,
}

/// What an Sync Now wrote: from which photo, with which of its settings, to
/// which photos. While all of it still holds, applying again would change
/// nothing, so Sync Now goes quiet. Only what was written is remembered:
/// reading every target's edit to compare would mean decoding the unedited
/// ones, so photos that match without having been applied to aren't noticed.
struct Applied {
    catalog: crate::catalog::CatalogLocation,
    source: PhotoId,
    /// The open photo's edit, when it was the source; a stored source is
    /// followed by [`LibraryCore::edits_unchanged_since`] instead.
    ///
    /// [`LibraryCore::edits_unchanged_since`]: crate::app::library::core::LibraryCore::edits_unchanged_since
    open: Option<Recipe>,
    groups: GroupSelection,
    /// Sorted.
    targets: Vec<PhotoId>,
    /// The Library's edit revision once the batch was written.
    revision: u64,
}

impl Editor {
    /// Opens the Sync Scope popover, or closes it when it is open.
    pub(in crate::app) fn toggle_sync_scope(&mut self) {
        self.sync_scope.open = !self.sync_scope.open;
    }
    /// Opens the Sync Scope popover.
    pub(in crate::app) fn open_sync_scope(&mut self) {
        self.sync_scope.open = true;
    }
    /// Where the control the popover opens above is this frame.
    pub(in crate::app) fn sync_scope_anchor(&mut self, rect: egui::Rect) {
        self.sync_scope.anchor = Some(rect);
    }
    /// Applies the whole sync scope to the other selected photos once, as one
    /// Undo step, and closes the popover.
    pub(in crate::app) fn sync_now(&mut self) {
        self.sync_scope.open = false;
        let groups = self.sync_groups();
        if groups.is_empty() {
            return;
        }
        let was_busy = self.core.activity.is_busy();
        self.start_sync(BatchChange::Settings(groups.clone()));
        if was_busy || !self.core.activity.is_busy() {
            return;
        }
        // Started: remembered once it is written in full (`sync_now_finished`).
        let (Some(library), Some(source)) = (&self.core.library, self.sync_source_id()) else {
            return;
        };
        self.sync_scope.asked = Some(Applied {
            catalog: library.session.catalog().location().clone(),
            source,
            open: (self.core.document.catalog_photo == Some(source))
                .then(|| self.core.document.edit.recipe().clone()),
            groups,
            targets: self.sync_target_ids(source),
            revision: 0,
        });
    }
    /// A batch finished: an Sync Now that wrote every photo it was to is
    /// remembered as applied. Called once the batch's edits are known to the
    /// Library.
    pub(in crate::app) fn sync_now_finished(&mut self, change: &BatchChange, complete: bool) {
        let Some(mut asked) = self.sync_scope.asked.take() else {
            return;
        };
        let Some(library) = &self.core.library else {
            return;
        };
        if complete
            && *change == BatchChange::Settings(asked.groups.clone())
            && library.session.catalog().location() == &asked.catalog
        {
            asked.revision = library.edits_revision();
            self.sync_scope.applied = Some(asked);
        }
    }
    /// Takes the sync scope as just applied from the current source to the
    /// other selected photos, for a shot.
    #[cfg(test)]
    pub(in crate::app) fn assume_applied(&mut self) {
        let (Some(library), Some(source)) = (&self.core.library, self.sync_source_id()) else {
            return;
        };
        self.sync_scope.applied = Some(Applied {
            catalog: library.session.catalog().location().clone(),
            source,
            open: (self.core.document.catalog_photo == Some(source))
                .then(|| self.core.document.edit.recipe().clone()),
            groups: self.sync_groups(),
            targets: self.sync_target_ids(source),
            revision: library.edits_revision(),
        });
    }
    /// The other selected photos, sorted.
    fn sync_target_ids(&self, source: PhotoId) -> Vec<PhotoId> {
        let Some(library) = &self.core.library else {
            return Vec::new();
        };
        let mut ids: Vec<PhotoId> = library
            .selected_photos()
            .into_iter()
            .filter(|id| *id != source)
            .collect();
        ids.sort_unstable();
        ids
    }
    /// Whether the last Sync Now still holds: the same source, unchanged, the
    /// same scope and the same photos, none of them edited since, so applying
    /// again would change nothing.
    pub(in crate::app) fn sync_applied(&self) -> bool {
        let (Some(applied), Some(library), Some(source)) = (
            &self.sync_scope.applied,
            &self.core.library,
            self.sync_source_id(),
        ) else {
            return false;
        };
        let open = self.core.document.catalog_photo == Some(source);
        let source_unchanged = match &applied.open {
            Some(recipe) => open && self.core.document.edit.recipe() == recipe,
            None => {
                !open && library.edits_unchanged_since(std::iter::once(source), applied.revision)
            }
        };
        library.session.catalog().location() == &applied.catalog
            && applied.source == source
            && source_unchanged
            && applied.groups == self.sync_groups()
            && applied.targets == self.sync_target_ids(source)
            && library.edits_unchanged_since(applied.targets.iter().copied(), applied.revision)
    }
    /// Why Sync Now can't run now, written in the popover; None when it can.
    fn sync_now_blocked(&self, targets: usize, groups: &GroupSelection) -> Option<&'static str> {
        if self.core.activity.is_busy() {
            Some("Wait for the current batch to finish")
        } else if targets == 0 {
            Some("Select other photos to sync to")
        } else if groups.is_empty() {
            Some("Check a setting to sync")
        } else {
            None
        }
    }
    /// The popover, while open. Drawn once a frame, after what opens it.
    pub(in crate::app) fn sync_scope_window(&mut self, ctx: &egui::Context) {
        if !self.sync_scope.open {
            self.sync_scope.shown = false;
            return;
        }
        let palette = theme::palette(ctx);
        let anchor = self.sync_scope.anchor.unwrap_or_else(|| {
            let window = ctx.content_rect();
            egui::Rect::from_center_size(
                egui::pos2(window.center().x, window.bottom() - space::XL),
                Vec2::ZERO,
            )
        });
        let room = anchor.top() - ctx.content_rect().top() - CHROME;
        let list_height = room.max(LEAST_LIST);
        let mut groups = self.sync_groups();
        let before = groups.clone();
        let targets = self.sync_target_count();
        let blocked = self.sync_now_blocked(targets, &groups);
        let applied = blocked.is_none() && self.sync_applied();
        let mut sync_now = false;
        let id = popover_id();
        // Above what opened it and touching it, as Before's drop-down is, from
        // its left edge or, for a control past the window's middle (the
        // Library's), its right. Shown at once, with no fade.
        let near_left = anchor.center().x <= ctx.content_rect().center().x;
        let (pivot, at) = if !near_left {
            (egui::Align2::RIGHT_BOTTOM, anchor.right_top())
        } else {
            (egui::Align2::LEFT_BOTTOM, anchor.left_top())
        };
        let shown = egui::Area::new(id)
            .order(egui::Order::Foreground)
            .fade_in(false)
            .pivot(pivot)
            .fixed_pos(at)
            .constrain(true)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .inner_margin(design::margin_same(space::L))
                    .show(ui, |ui| {
                        crate::app::ui::widgets::name_dialog(ui, "Sync Scope");
                        ui.set_width(group_checklist::WIDTH);
                        let title = egui::RichText::new("Sync Scope")
                            .size(text::LABEL)
                            .color(palette.tone(Tone::STRONG));
                        group_checklist::heading(
                            ui,
                            title,
                            &mut groups,
                            GroupSelection::sync_default(),
                            "Go back to what Sync starts with: everything but the Tools",
                            GroupsFor::Photos,
                        );
                        ui.add_space(space::M);
                        // The popup frame's fill.
                        let fill = ui.visuals().window_fill;
                        group_checklist::show(
                            ui,
                            &mut groups,
                            list_height,
                            GroupsFor::Photos,
                            fill,
                        );
                        ui.add_space(space::M);
                        sync_now = scope_footer(ui, near_left, targets, blocked, applied);
                    });
            })
            .response;
        // The click that opened it is not one outside it; Escape closes it too.
        let outside = self.sync_scope.shown && shown.clicked_elsewhere();
        let escape = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let open = !(outside || escape);
        if groups != before {
            self.set_sync_groups(groups);
        }
        if sync_now {
            self.sync_now();
        }
        if !open {
            self.sync_scope.open = false;
        }
        self.sync_scope.shown = self.sync_scope.open;
        // What opened it gives its place again next frame; one no longer
        // drawn (a bar too short for it, the other module) gives none.
        self.sync_scope.anchor = None;
    }
}

/// The footer: Sync Now at the side of the control that opened the
/// popover (`near_left`), nearest the pointer, with why it can't run
/// beside it. Auto Sync's own button sits just below the popover, so the
/// footer has no switch of its own.
fn scope_footer(
    ui: &mut egui::Ui,
    near_left: bool,
    targets: usize,
    blocked: Option<&str>,
    applied: bool,
) -> bool {
    let palette = theme::palette(ui.ctx());
    let mut clicked = false;
    let layout = if near_left {
        egui::Layout::left_to_right(egui::Align::Center)
    } else {
        egui::Layout::right_to_left(egui::Align::Center)
    };
    let height = ui.spacing().interact_size.y;
    let row = Vec2::new(ui.available_width(), height);
    ui.allocate_ui_with_layout(row, layout, |ui| {
        ui.spacing_mut().item_spacing.x = space::M;
        // The count, as on Auto Sync's button below, says how many photos it
        // writes. A plain button, the size of Check All's: Sync Now is a
        // one-off beside Auto Sync, not the popover's purpose, and once
        // applied it stays, as applying again may change what the Library
        // can't tell was changed.
        let label = if targets == 0 {
            "Sync Now".to_string()
        } else {
            format!("Sync Now · {targets}")
        };
        let hover = format!(
            "Write the checked settings to {}",
            crate::app::formatting::plural(targets, "photo", "photos")
        );
        clicked = ui
            .add_enabled(blocked.is_none(), egui::Button::new(&label))
            .on_hover_text(hover)
            .clicked();
        if let Some(reason) = blocked.or(applied.then_some("In sync")) {
            ui.label(
                egui::RichText::new(reason)
                    .size(text::SMALL)
                    .color(palette.tone(Tone::SECONDARY)),
            );
        }
    });
    clicked
}

/// The popover's id, for a shot or test to find it.
pub(in crate::app) fn popover_id() -> egui::Id {
    egui::Id::new("sync-scope")
}
