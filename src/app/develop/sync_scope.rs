//! The Sync Scope popover: the settings Auto Sync and Sync carry to the
//! other selected photos.
//!
//! It opens from the arrow of Sync's split button in Develop's filmstrip
//! bar, from the Library's Sync Settings… button, and from Cmd+Shift+S in
//! either module. It sits on top of what opened it, with no backdrop and no
//! fade, so the photo stays in view. Over Develop's split button it is joined
//! to it: their edges meet, with no shadow between them and a square corner
//! where they join. With nothing to open above (Develop's filmstrip hidden,
//! or its bar too short for the buttons), it opens in the middle of the
//! window. A change is kept as it is made ([`Editor::set_sync_groups`]);
//! there is no Cancel, and clicking outside or Escape closes it. Nothing is
//! written to a photo until Sync, or an edit with Auto Sync on.
//!
//! Joined to Develop's split button, the popover only sets the scope: Sync is
//! the button's main part, beside the arrow. Opened anywhere else, it ends
//! with Sync Now.
use crate::app::develop::group_checklist::{self, GroupsFor};
use crate::app::library::sync::BatchChange;
use crate::app::ui::design::{self, Tone, space, text};
use crate::app::ui::theme;
use crate::app::{Editor, Module};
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
    /// in the middle of the window.
    anchor: Option<egui::Rect>,
    /// It was shown last frame, so a click outside it now closes it.
    shown: bool,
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
        if !groups.is_empty() {
            self.start_sync(BatchChange::Settings(groups));
        }
    }
    /// The masks of the photo the scope takes settings from, for Masking's
    /// rows: the open photo's. A stored photo's (the Library's source, when
    /// another photo is open) aren't read: `None`, and Masking is one row.
    fn sync_source_masks(&self) -> Option<Vec<group_checklist::MaskRow>> {
        match self.sync_source_id() {
            Some(source) if self.core.document.catalog_photo == Some(source) => Some(
                group_checklist::MaskRow::of(&self.core.document.edit.recipe().masks),
            ),
            _ => None,
        }
    }
    /// Why Sync can't run now, said beside it; None when it can.
    pub(in crate::app) fn sync_now_blocked(
        &self,
        targets: usize,
        groups: &GroupSelection,
    ) -> Option<&'static str> {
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
    /// Closes Sync Scope on Escape, taking the key from the handlers read
    /// after it. Run before them.
    pub(in crate::app) fn sync_scope_escape(&mut self, ctx: &egui::Context) {
        if self.sync_scope.open
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.sync_scope.open = false;
        }
    }
    /// The popover, while open. Drawn once a frame, after what opens it.
    pub(in crate::app) fn sync_scope_window(&mut self, ctx: &egui::Context) {
        // A window opened over it closes it, as it would a menu: Escape
        // then goes to the window, and nothing is left open behind it.
        if self.workspace_modal() {
            self.sync_scope.open = false;
        }
        if !self.sync_scope.open {
            self.sync_scope.shown = false;
            self.sync_scope.anchor = None;
            return;
        }
        let palette = theme::palette(ctx);
        let window = ctx.content_rect();
        let anchor = self.sync_scope.anchor;
        let room = match anchor {
            Some(anchor) => anchor.top() - window.top(),
            None => window.height() - 2. * space::XL,
        } - CHROME;
        let list_height = room.max(LEAST_LIST);
        let mut groups = self.sync_groups();
        let before = groups.clone();
        let masks = self.sync_source_masks();
        let targets = self.sync_target_count();
        let blocked = self.sync_now_blocked(targets, &groups);
        let mut sync_now = false;
        let id = popover_id();
        // Above what opened it and touching it, as Before's drop-down is, from
        // its left edge or, for a control past the window's middle (the
        // Library's), its right; with nothing to open above, in the middle.
        // Shown at once, with no fade.
        let near_left = anchor.is_some_and(|a| a.center().x <= window.center().x);
        let (pivot, at) = match anchor {
            None => (egui::Align2::CENTER_CENTER, window.center()),
            Some(anchor) if near_left => (egui::Align2::LEFT_BOTTOM, anchor.left_top()),
            Some(anchor) => (egui::Align2::RIGHT_BOTTOM, anchor.right_top()),
        };
        // Over Develop's split button, joined to it: its bottom edge on the
        // button's top, square at the corner over the button, and no shadow
        // to fall between them. Only there is Sync beside it, so anywhere else
        // it has Sync Now of its own.
        let joined = self.core.module == Module::Develop && anchor.is_some();
        let at = if joined {
            at + Vec2::new(0., ctx.global_style().visuals.window_stroke().width)
        } else {
            at
        };
        let shown = egui::Area::new(id)
            .order(egui::Order::Foreground)
            .fade_in(false)
            .pivot(pivot)
            .fixed_pos(at)
            .constrain(true)
            .show(ctx, |ui| {
                // An area lays out in the size it had last frame, its first
                // frame in egui's default; the list is held to `list_height`
                // instead.
                ui.set_max_height(ctx.content_rect().height());
                let mut frame = egui::Frame::popup(ui.style());
                if joined {
                    frame.shadow = egui::Shadow::NONE;
                    if near_left {
                        frame.corner_radius.sw = 0;
                    } else {
                        frame.corner_radius.se = 0;
                    }
                }
                frame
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
                            masks.as_deref(),
                            list_height,
                            GroupsFor::Photos,
                            fill,
                        );
                        if !joined {
                            ui.add_space(space::M);
                            sync_now = scope_footer(ui, near_left, targets, blocked);
                        }
                    });
            })
            .response;
        if let (true, Some(anchor)) = (joined, anchor) {
            // The line between it and the split button, cleared, so the
            // button reads as its tab (see `settings_transfer::open_tab`).
            let stroke = ctx.global_style().visuals.window_stroke().width;
            let seam = egui::Rect::from_min_max(
                egui::pos2(anchor.left() + stroke, anchor.top() - stroke),
                egui::pos2(anchor.right() - stroke, anchor.top() + stroke),
            );
            ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, id))
                .rect_filled(seam, 0., ctx.global_style().visuals.window_fill());
        }
        // The click that opened it is not one outside it. Escape has closed it
        // already, before the keys under it are read ([`Self::sync_scope_escape`]).
        let open = !(self.sync_scope.shown && shown.clicked_elsewhere());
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

/// The footer, where Sync isn't beside the popover: Sync Now at the side of
/// the control that opened it (`near_left`), nearest the pointer, or at the
/// right when nothing did, with why it can't run beside it.
fn scope_footer(ui: &mut egui::Ui, near_left: bool, targets: usize, blocked: Option<&str>) -> bool {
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
        // A plain button, the size of Check All's: Sync Now is a one-off, not
        // the popover's purpose. How many photos it writes is in its hover
        // tip, beside the selection's own count.
        let hover = format!(
            "Write the checked settings to {}",
            crate::app::formatting::plural(targets, "photo", "photos")
        );
        clicked = ui
            .add_enabled(blocked.is_none(), egui::Button::new("Sync Now"))
            .on_hover_text(hover)
            .clicked();
        if let Some(reason) = blocked {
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
