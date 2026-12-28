//! Develop's view controls.
//!
//! In the toolbar, Before is one toggle about the photo being edited: lit
//! while Before shows, and clicked again to go back to the edit. Beside it, a
//! drop-down shows how Before is arranged (alone, side by side or split), and
//! lists the commands that copy and swap settings between Before and After.
//!
//! Reference View is a panel docked beside the photo's view, opened from the
//! filmstrip (Set as Reference Photo, or a drag onto it), the photo menu or
//! Shift+R. Its header names the reference and holds its layout's flip and
//! Close: it is a panel to close, where Before is a view to toggle. The two
//! are independent: the panel doesn't change what the photo's view shows,
//! and Before, in any arrangement, shows in the room the panel leaves.
//!
//! Before remembers the arrangement it was last shown in
//! ([`ViewState::before_view`](crate::app::develop::state::ViewState)). Holding
//! the Before button shows Before only while it is held.
use crate::app::Editor;
use crate::app::develop::before_after::{Axis, Compare, Transfer};
use crate::app::develop::state::Tool;
use crate::app::ui::design::{Tone, space, text};
use crate::app::ui::icons::{self, Icon};
use crate::app::ui::theme;
use crate::app::ui::widgets::{
    Joined, menu_heading, menu_item, menu_item_with_icon, menu_separator, named,
    toolbar_action_sized, toolbar_segment,
};
use eframe::egui::{self, Color32, Pos2, Rect, Vec2};

/// The two sides left and right, or top and bottom, as the drop-down names
/// them under its Side by side and Split headings.
fn axis_name(axis: Axis) -> &'static str {
    match axis {
        Axis::LeftRight => "Left and right",
        Axis::TopBottom => "Top and bottom",
    }
}
/// The name and icon of each way side by side or split: the two sides left
/// and right, or top and bottom.
fn side_by_side_name(axis: Axis) -> (&'static str, Icon) {
    match axis {
        Axis::LeftRight => ("Side by side, left and right", Icon::SideBySideLeftRight),
        Axis::TopBottom => ("Side by side, top and bottom", Icon::SideBySideTopBottom),
    }
}
fn split_name(axis: Axis) -> (&'static str, Icon) {
    match axis {
        Axis::LeftRight => ("Split left and right", Icon::SplitLeftRight),
        Axis::TopBottom => ("Split top and bottom", Icon::SplitTopBottom),
    }
}
const BEFORE_TIP: &str =
    "Before: starting settings, or a History step copied to it · \\ · hold to peek";
/// The Before button's width with its label; as an icon it is [`ICON_WIDTH`].
const BEFORE_WIDTH: f32 = 70.;
const ICON_WIDTH: f32 = 32.;
/// The arrangement drop-down's width: its chevron, joined to the Before
/// button as one control.
const ARRANGE_WIDTH: f32 = 22.;
/// The line between the Before button and its drop-down.
const JOIN: f32 = 1.;
/// Held at least this long, in seconds, the Before button shows Before only
/// while it is down.
const PEEK_HOLD: f64 = 0.35;
/// How wide the reference's panel's edge is to the pointer.
const DIVIDER_GRAB: f32 = 12.;
/// The least and greatest share of the room beside the photo's view the
/// reference's panel takes, and the least it is across, in points.
const SHARE: (f32, f32) = (0.2, 0.8);
const MIN_PANE: f32 = 240.;

/// The share of `length` points the reference's panel takes for `share` along
/// `axis`: side by side, at least [`MIN_PANE`] across for its header's title
/// and buttons unless that is more than half; stacked, the header spans the
/// full width so [`SHARE`] alone bounds the vertical split. `share` itself
/// while there is no room.
pub(super) fn pane_share(axis: Axis, share: f32, length: f32) -> f32 {
    if length <= 0. {
        return share;
    }
    let least = match axis {
        Axis::LeftRight => SHARE.0.max(MIN_PANE / length).min(0.5),
        Axis::TopBottom => SHARE.0,
    };
    share.clamp(least, SHARE.1)
}
/// The size of the Reference panel's flip and Close: the toolbar's.
const PANE_BUTTON: f32 = crate::app::ui::design::size::TOOL;

impl Editor {
    /// The toolbar's Before button, labelled or, with `labelled` false, as an
    /// icon, and with `arrange` the drop-down of its arrangements beside it.
    pub(super) fn before_controls(&mut self, ui: &mut egui::Ui, labelled: bool, arrange: bool) {
        let on = self.view.compare.shows_before();
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = JOIN;
            // Its name when there is room, as Clipping's beside it; its icon
            // when there isn't.
            let (label, width, icon) = if labelled {
                ("Before", BEFORE_WIDTH, 0)
            } else {
                ("", ICON_WIDTH, 8)
            };
            // One control with its drop-down, as Lightroom's: the button
            // shows Before, the chevron joined to it how.
            let joined = if arrange { Joined::Left } else { Joined::Alone };
            let button = toolbar_segment(ui, label, Vec2::new(width, 32.), on, true, icon, joined);
            button.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, "Before")
            });
            let button = named(button, "Before").on_hover_text(BEFORE_TIP);
            let peeked = self.peek_before(&button);
            // A press has shown it already; a click from the keyboard has no
            // press.
            if button.clicked() && !peeked {
                if on {
                    self.set_compare(Compare::Off);
                } else {
                    self.show_before();
                }
            }
            if arrange {
                self.before_arrangement(ui);
            }
        });
    }
    /// What the Before button shows: Before in its last arrangement, or alone
    /// when that would be beside the edit while a tool is open, which Before
    /// beside the edit would close. Its arrangement is chosen from its
    /// drop-down or its keys.
    fn before_target(&self) -> Compare {
        let view = self.view.before_view;
        if self.view.tool() != Tool::None && view.before_beside() {
            Compare::BeforeOnly
        } else {
            view
        }
    }
    /// Shows Before as [`Self::before_target`] has it. Shown alone in place of
    /// its arrangement, it still comes back in that arrangement later.
    fn show_before(&mut self) {
        let arrangement = self.view.before_view;
        self.set_compare(self.before_target());
        self.view.before_view = arrangement;
    }
    /// Shows Before as the Before button is pressed with the primary button,
    /// and on release keeps it, after a click, or goes back to what was shown
    /// before, after a hold. Returns whether a press was handled, so the click
    /// that ends it isn't taken again.
    fn peek_before(&mut self, before: &egui::Response) -> bool {
        let ctx = &before.ctx;
        let now = ctx.input(|i| i.time);
        // A window that lost focus may never hear the release: it ends the
        // hold as one would.
        let held = ctx.input(|i| i.focused && i.pointer.primary_down());
        self.egui_views.before_peek = true;
        if self.view.before_peek.is_none()
            && before.is_pointer_button_down_on()
            && held
            && !self.view.compare.shows_before()
        {
            self.view.before_peek = Some((self.view.compare, now));
            self.show_before();
        }
        let Some((previous, since)) = self.view.before_peek else {
            return false;
        };
        if held {
            // Until the hold is long enough to go back on release.
            ctx.request_repaint();
            return true;
        }
        self.view.before_peek = None;
        if now - since >= PEEK_HOLD && self.view.compare.shows_before() {
            self.set_compare(previous);
        }
        true
    }
    /// Explicitly ends an active Before-button peek (e.g. when the toolbar is
    /// hidden or Develop is left while held), returning to what was shown
    /// before it and scheduling a fresh render of the edit.
    pub(in crate::app) fn end_before_peek(&mut self) {
        if let Some((previous, _)) = self.view.before_peek.take()
            && self.view.compare.shows_before()
        {
            self.set_compare(previous);
            self.schedule();
            self.core.wake_now();
        }
    }
    /// Beside the Before button: a drop-down showing the icon of the
    /// arrangement Before shows in, listing the arrangements and, after them,
    /// the commands that copy and swap settings between Before and After.
    fn before_arrangement(&mut self, ui: &mut egui::Ui) {
        let name = before_arrangement(self.before_target());
        let menu = arrange_button(ui, ARRANGE_WIDTH, 32.);
        let shown = name.strip_prefix("Before ").unwrap_or(name);
        let menu = named(menu, "Arrange").on_hover_text(format!("Arrange Before: {shown}"));
        egui::Popup::menu(&menu).id(arrange_menu_id()).show(|ui| {
            crate::app::ui::widgets::menu_width(ui, 320.);
            ui.spacing_mut().item_spacing.y = 0.;
            self.before_arrangement_items(ui);
            menu_separator(ui);
            menu_heading(ui, "Settings");
            self.transfer_menu_items(ui);
        });
    }
    /// Before's arrangements as menu items; choosing one shows Before in it.
    /// Side by side goes left and right (Y) or top and bottom (Alt+Y), as in
    /// Lightroom.
    fn before_arrangement_items(&mut self, ui: &mut egui::Ui) {
        let chosen = self.before_target();
        let alt_y = if cfg!(target_os = "macos") {
            "Option+Y"
        } else {
            "Alt+Y"
        };
        if menu_item_with_icon(
            ui,
            Icon::BeforeAlone,
            "Before alone",
            "Before alone",
            "\\",
            true,
            chosen == Compare::BeforeOnly,
        ) {
            self.set_compare(Compare::BeforeOnly);
            ui.close();
        }
        menu_heading(ui, "Side by side");
        for (axis, keys) in [(Axis::LeftRight, "Y"), (Axis::TopBottom, alt_y)] {
            let (name, icon) = side_by_side_name(axis);
            let view = Compare::SideBySide(axis);
            let label = axis_name(axis);
            if menu_item_with_icon(ui, icon, label, name, keys, true, chosen == view) {
                self.set_compare(view);
                ui.close();
            }
        }
        menu_heading(ui, "Split");
        for (axis, keys) in [(Axis::LeftRight, "Shift+Y"), (Axis::TopBottom, "")] {
            let (name, icon) = split_name(axis);
            let view = Compare::Split(axis);
            let label = axis_name(axis);
            if menu_item_with_icon(ui, icon, label, name, keys, true, chosen == view) {
                self.set_compare(view);
                ui.close();
            }
        }
        menu_separator(ui);
        if menu_item(
            ui,
            "Match lens profile",
            "",
            true,
            self.view.before_match_lens_profile,
        ) {
            self.toggle_before_match_lens_profile();
            ui.close();
        }
    }
    /// Before's drop-down as a submenu of the photo menu, for a toolbar
    /// without room for it.
    pub(super) fn arrangement_items(&mut self, ui: &mut egui::Ui) {
        crate::app::ui::widgets::submenu(ui, "Arrange Before", true, |ui| {
            crate::app::ui::widgets::menu_width(ui, 260.);
            ui.spacing_mut().item_spacing.y = 0.;
            self.before_arrangement_items(ui);
        });
    }
    /// The photo menu's Before and After Settings submenu: copying or swapping
    /// settings between the two.
    pub(super) fn transfer_items(&mut self, ui: &mut egui::Ui) {
        crate::app::ui::widgets::submenu(ui, "Before and After Settings", true, |ui| {
            crate::app::ui::widgets::menu_width(ui, 320.);
            ui.spacing_mut().item_spacing.y = 0.;
            self.transfer_menu_items(ui);
        });
    }
    /// Copying Before's settings to After, After's to Before, or swapping them,
    /// named short under a heading or submenu that says they are settings.
    /// Their History steps keep Lightroom's longer names.
    fn transfer_menu_items(&mut self, ui: &mut egui::Ui) {
        let keys = if cfg!(target_os = "macos") {
            "⌥⇧⌘ "
        } else {
            "Ctrl+Alt+Shift+"
        };
        let photo = self.core.document.full().is_some();
        for (transfer, name, key) in [
            (Transfer::BeforeToAfter, "Copy Before to After", "→"),
            (Transfer::AfterToBefore, "Copy After to Before", "←"),
            (Transfer::Swap, "Swap Before and After", "↑"),
        ] {
            if menu_item(ui, name, &format!("{keys}{key}"), photo, false) {
                self.transfer(transfer);
                ui.close();
            }
        }
    }
    /// The Reference panel's header, `row`, along its top: "Reference", the
    /// reference's file name, its flip and Close, all at the right end. The
    /// file name is cut short to leave the rest their room, so a long one
    /// never pushes Close past the panel.
    pub(in crate::app) fn reference_header(&mut self, ui: &mut egui::Ui, row: Rect) {
        let palette = theme::palette(ui.ctx());
        let name = self
            .reference
            .photo
            .and_then(|id| self.core.library.as_ref()?.photo(id))
            .and_then(|photo| Some(photo.path.file_name()?.to_string_lossy().into_owned()));
        let builder = egui::UiBuilder::new()
            .max_rect(row)
            .layout(egui::Layout::right_to_left(egui::Align::Center));
        ui.scope_builder(builder, |ui| {
            crate::app::develop::toolbar::toolbar_style(ui, &palette);
            ui.spacing_mut().item_spacing.x = space::XS;
            self.reference_close(ui);
            self.reference_flip(ui);
            ui.add_space(space::M);
            ui.spacing_mut().item_spacing.x = space::M;
            let backdrop = self.view.backdrop;
            let title = "Reference";
            let font = egui::FontId::proportional(text::BODY);
            if let Some(name) = name {
                let reserve = ui
                    .painter()
                    .layout_no_wrap(title.to_owned(), font, Color32::PLACEHOLDER)
                    .size()
                    .x
                    + ui.spacing().item_spacing.x;
                let room = (ui.available_width() - reserve).max(0.);
                ui.scope(|ui| {
                    ui.set_max_width(room);
                    ui.add(
                        egui::Label::new(egui::RichText::new(name).size(text::LABEL).color(
                            crate::app::view::backdrop::text(backdrop, &palette, Tone::SECONDARY),
                        ))
                        .truncate(),
                    );
                });
            }
            ui.label(egui::RichText::new(title).size(text::BODY).color(
                crate::app::view::backdrop::text(backdrop, &palette, Tone::STRONG),
            ));
        });
    }
    /// The edge of the reference's panel `panel` that faces the photo's view,
    /// in the `room` the two share: dragged, it sizes the panel, and
    /// double-clicked it shares the room in half again. It is an area over
    /// both, so a drag on it never pans the photo.
    pub(in crate::app) fn reference_divider(
        &mut self,
        ctx: &egui::Context,
        room: Rect,
        panel: Rect,
    ) {
        let horizontal = self.reference.layout.axis() == Axis::LeftRight;
        let grab = if horizontal {
            Rect::from_center_size(
                Pos2::new(panel.right(), panel.center().y),
                Vec2::new(DIVIDER_GRAB, panel.height()),
            )
        } else {
            Rect::from_center_size(
                Pos2::new(panel.center().x, panel.bottom()),
                Vec2::new(panel.width(), DIVIDER_GRAB),
            )
        };
        let palette = theme::palette(ctx);
        egui::Area::new(egui::Id::new("develop-reference-divider"))
            .order(egui::Order::Middle)
            .fixed_pos(grab.min)
            .show(ctx, |ui| {
                let (rect, response) =
                    ui.allocate_exact_size(grab.size(), egui::Sense::click_and_drag());
                let response = response.on_hover_cursor(if horizontal {
                    egui::CursorIcon::ResizeHorizontal
                } else {
                    egui::CursorIcon::ResizeVertical
                });
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "Reference size")
                });
                if response.hovered() || response.dragged() {
                    let line = if horizontal {
                        [rect.center_top(), rect.center_bottom()]
                    } else {
                        [rect.left_center(), rect.right_center()]
                    };
                    ui.painter()
                        .line_segment(line, egui::Stroke::new(2., palette.accent()));
                }
                if response.double_clicked() {
                    self.reference.share = 0.5;
                } else if response.dragged()
                    && let Some(at) = response.interact_pointer_pos()
                {
                    let axis = self.reference.layout.axis();
                    if let Some(share) = crate::app::develop::reference::share_at(axis, room, at) {
                        self.reference.share = share;
                    }
                }
            });
    }
    /// One button that puts the reference the other way, showing that way's
    /// icon: the layout fits the window and the photos by itself, so there is
    /// only the other one to choose.
    fn reference_flip(&mut self, ui: &mut egui::Ui) {
        let palette = theme::palette(ui.ctx());
        let other = self.reference.layout.axis().other();
        let (name, icon) = match other {
            Axis::LeftRight => ("Put the reference on the left", Icon::SideBySideLeftRight),
            Axis::TopBottom => ("Put the reference on top", Icon::SideBySideTopBottom),
        };
        let size = Vec2::splat(PANE_BUTTON);
        let flip = toolbar_action_sized(ui, "", size, false, true, 0);
        let color = palette.tone(if flip.hovered() {
            Tone::STRONG
        } else {
            Tone::LABEL
        });
        icons::paint_at(ui.painter(), icon, flip.rect.center(), 15., color);
        flip.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, ""));
        if named(flip, name).on_hover_text(name).clicked() {
            self.flip_reference_layout();
        }
    }
    fn reference_close(&mut self, ui: &mut egui::Ui) {
        let palette = theme::palette(ui.ctx());
        let size = Vec2::splat(PANE_BUTTON);
        let close = toolbar_action_sized(ui, "", size, false, true, 0);
        let color = palette.tone(if close.hovered() {
            Tone::STRONG
        } else {
            Tone::LABEL
        });
        icons::paint_at(ui.painter(), Icon::Close, close.rect.center(), 14., color);
        close.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, ""));
        let close =
            named(close, "Close Reference View").on_hover_text("Close Reference View · Shift+R");
        if close.clicked() {
            self.close_reference_view();
        }
    }
}

/// The width [`Editor::before_controls`] takes: the Before button, labelled
/// or as an icon, and with `arrange` its drop-down.
pub(super) fn before_controls_width(labelled: bool, arrange: bool) -> f32 {
    let button = if labelled { BEFORE_WIDTH } else { ICON_WIDTH };
    button + if arrange { JOIN + ARRANGE_WIDTH } else { 0. }
}

/// The name of Before's arrangement `view`.
fn before_arrangement(view: Compare) -> &'static str {
    match view {
        Compare::SideBySide(axis) => side_by_side_name(axis).0,
        Compare::Split(axis) => split_name(axis).0,
        _ => "Before alone",
    }
}

/// The chevron that opens Before's drop-down, `width` by `height`, joined
/// to the Before button's right side.
fn arrange_button(ui: &mut egui::Ui, width: f32, height: f32) -> egui::Response {
    let palette = theme::palette(ui.ctx());
    let size = Vec2::new(width, height);
    let menu = toolbar_segment(ui, "", size, false, true, 0, Joined::Right);
    let color = palette.tone(if menu.hovered() {
        Tone::STRONG
    } else {
        Tone::LABEL
    });
    icons::paint_at(
        ui.painter(),
        Icon::ChevronDown,
        menu.rect.center(),
        11.,
        color,
    );
    menu.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, ""));
    menu
}

/// Before's drop-down menu, named so a shot can open it.
pub(super) fn arrange_menu_id() -> egui::Id {
    egui::Id::new("develop-arrange-menu")
}
