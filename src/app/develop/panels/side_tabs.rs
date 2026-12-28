//! Develop's right-edge rail and Presets / Looks / History views inside the
//! single right panel. A 44 pt rail at the window's right edge switches the
//! single right panel 1:1 between the five Edit categories (Basic, Color,
//! Detail, Optics, Effects), the tool drawers (Crop, Remove, Red Eye, Masking
//! and extensions), and the Presets, Looks, and History views, with the
//! Histogram pinned above all of them.
use crate::app::Editor;
use crate::app::develop::panels::inspector::{DRAWER_TOOLS, has_drawer, tool_icon};
use crate::app::develop::state::Tool;
use crate::app::shell::panels::{DevelopTab, EditCategory, PanelChange, WorkspacePanel};
use crate::app::ui::design::{Tone, inset, radius, space, text};
use crate::app::ui::icons::{self, Icon};
use crate::app::ui::theme;
use crate::app::ui::widgets::{SectionGroup, SectionSide, menu_at_pointer, menu_item, menu_width};
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};

/// The rail's width, wide enough for 34×34 pt buttons with 20 pt icons.
const RAIL_WIDTH: f32 = 44.;
/// Size of each square rail button.
const BUTTON_SIZE: f32 = 34.;
/// Size of each icon painted inside a rail button.
const ICON_SIZE: f32 = 20.;
/// Vertical spacing between adjacent rail button centres.
const ROW_PITCH: f32 = 40.;
/// Vertical gap a separator adds between the buttons around it.
const GROUP_GAP: f32 = 16.;

/// The five Edit adjustment categories, top to bottom on the rail.
const CATEGORIES: [(EditCategory, Icon, &str, &str); 5] = [
    (
        EditCategory::Basic,
        Icon::Edit,
        "Basic",
        "Basic, Tone Curve & Negative",
    ),
    (
        EditCategory::Color,
        Icon::ColorWheels,
        "Color",
        "Color Mixer, Color Grading & Calibration",
    ),
    (
        EditCategory::Detail,
        Icon::DetailTriangle,
        "Detail",
        "Sharpening, Noise Reduction, AI Denoise & AI Upscale",
    ),
    (
        EditCategory::Optics,
        Icon::Aperture,
        "Optics",
        "Lens Corrections & Transform",
    ),
    (
        EditCategory::Effects,
        Icon::Vignette,
        "Effects",
        "Post-Crop Vignetting, Grain & Filters",
    ),
];

/// The tabs, top to bottom in the rail's bottom group.
const TABS: [(DevelopTab, Icon, &str); 3] = [
    (DevelopTab::Presets, Icon::Presets, "Presets"),
    (DevelopTab::Looks, Icon::Looks, "Looks"),
    (DevelopTab::History, Icon::History, "History"),
];

/// The tooltips' last line.
const MOVE_HINT: &str = if cfg!(target_os = "macos") {
    "⌘-drag to move · ⌘-click for options"
} else {
    "Ctrl-drag to move · Ctrl-click for options"
};

/// A separator's entry in the session's `rail_order`; there may be several.
pub(super) const SEPARATOR: &str = "separator";

/// One of the rail's buttons, or a separator between them.
pub(super) enum RailItem {
    Category(usize),
    Tool(Tool, &'static str, &'static str),
    Generator(crate::app::extensions::retouch_generator::Offer),
    Tab(DevelopTab, Icon, &'static str),
    Separator,
}
impl RailItem {
    /// Its name in the session's `rail_order`.
    pub(super) fn key(&self) -> String {
        match self {
            Self::Category(index) => format!("category:{:?}", CATEGORIES[*index].0),
            Self::Tool(tool, ..) => format!("tool:{tool:?}"),
            Self::Generator(offer) => format!("generator:{}", offer.extension),
            Self::Tab(tab, ..) => format!("tab:{tab:?}"),
            Self::Separator => SEPARATOR.to_owned(),
        }
    }
    /// What Customize Rail calls it.
    pub(super) fn name(&self) -> &str {
        match self {
            Self::Category(index) => CATEGORIES[*index].2,
            Self::Tool(.., name) | Self::Tab(.., name) => name,
            Self::Generator(offer) => &offer.name,
            Self::Separator => "Separator",
        }
    }
    /// The app's icon for it; a generator's is its extension's.
    pub(super) fn icon(&self) -> Option<Icon> {
        match self {
            Self::Category(index) => Some(CATEGORIES[*index].1),
            Self::Tool(tool, ..) => Some(tool_icon(*tool)),
            Self::Tab(_, icon, _) => Some(*icon),
            Self::Generator(_) | Self::Separator => None,
        }
    }
}
/// The rail button being dragged, by its key.
struct DraggedRailItem(String);

/// Drops a `T` being dragged when Escape is pressed, which egui answers only
/// without Cmd held, or when the window loses focus and may miss the release.
pub(super) fn cancel_drag<T: std::any::Any + Send + Sync>(ctx: &egui::Context) {
    if ctx.input(|i| {
        i.key_pressed(egui::Key::Escape) || i.events.contains(&egui::Event::WindowFocused(false))
    }) && egui::DragAndDrop::has_payload_of_type::<T>(ctx)
    {
        egui::DragAndDrop::clear_payload(ctx);
    }
}

/// Where and with what held the primary button was released this frame: the
/// pointer and the keys may have changed since.
pub(super) fn released(ctx: &egui::Context) -> Option<(Pos2, egui::Modifiers)> {
    ctx.input(|i| {
        i.events.iter().rev().find_map(|event| match event {
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers,
            } => Some((*pos, *modifiers)),
            _ => None,
        })
    })
}

/// The `saved` order with every button of `default` in it: one it lacks (a
/// newly installed extension's) goes after the button before it in `default`.
/// A button saved twice keeps its first place.
fn full_order(saved: &[String], default: Vec<String>) -> Vec<String> {
    if saved.is_empty() {
        return default;
    }
    let mut order: Vec<String> = Vec::with_capacity(saved.len());
    for key in saved {
        if key == SEPARATOR || !order.contains(key) {
            order.push(key.clone());
        }
    }
    let mut before = None;
    for key in default.into_iter().filter(|key| key != SEPARATOR) {
        if !order.contains(&key) {
            let at = order.iter().position(|k| Some(k) == before.as_ref());
            order.insert(at.map_or(0, |at| at + 1), key.clone());
        }
        before = Some(key);
    }
    order
}
/// `order` with its entry shown at `from` moved to `slot`, or None where that
/// changes nothing. Both count the entries `shown`, by their places in `order`;
/// `slot` is their count for the end.
pub(super) fn moved(
    order: &[String],
    shown: &[usize],
    from: usize,
    slot: usize,
) -> Option<Vec<String>> {
    if slot == from || slot == from + 1 {
        return None;
    }
    let to = shown.get(slot).copied().or(shown.last().map(|at| at + 1))?;
    let from = *shown.get(from)?;
    let mut moved = order.to_vec();
    let key = moved.remove(from);
    moved.insert(if to > from { to - 1 } else { to }, key);
    (moved != order).then_some(moved)
}
/// The centre of each of `items` below the rail's top.
fn row_centers(items: &[(usize, RailItem)]) -> Vec<f32> {
    let mut next = 27.;
    items
        .iter()
        .map(|(_, item)| {
            if matches!(item, RailItem::Separator) {
                next += GROUP_GAP;
                next - (ROW_PITCH + GROUP_GAP) * 0.5
            } else {
                next += ROW_PITCH;
                next - ROW_PITCH
            }
        })
        .collect()
}

/// What a click on the rail asked for.
enum TabClick {
    /// Show this tab inside the right panel (closing any open tool drawer).
    Open(DevelopTab),
    /// Close the open tab, returning to Edit sliders (or folding if Edit is folded).
    Fold,
    /// Show this Edit category (closing any open tool drawer or tab), or fold
    /// adjustments when this category is already showing.
    Category(EditCategory),
    /// Open or close this tool, its drawer taking the right panel.
    Tool(Tool),
    /// Open or close this generator's tool, by its provenance.
    Generator(String),
}

/// A rail button's id, fixed so tests can find it.
pub(in crate::app) fn rail_id(tab: DevelopTab) -> egui::Id {
    egui::Id::new(("develop-rail", tab))
}
/// An Edit category's rail button's id.
pub(in crate::app) fn category_id(category: EditCategory) -> egui::Id {
    egui::Id::new(("develop-rail-category", category))
}
/// The rail's primary Edit (Basic) button's id, kept for tests.
#[cfg(test)]
pub(in crate::app) fn edit_id() -> egui::Id {
    category_id(EditCategory::Basic)
}
/// A generator's rail button's id, by its provenance.
pub(in crate::app) fn generator_id(provenance: &str) -> egui::Id {
    egui::Id::new(("develop-rail-generator", provenance))
}
/// A tool's rail button's id.
pub(in crate::app) fn tool_id(tool: Tool) -> egui::Id {
    egui::Id::new(("develop-rail-tool", format!("{tool:?}")))
}
/// The Presets / Looks / History view container's id, fixed so tests can check
/// whether a tab is drawn inside the right panel.
pub(in crate::app) fn tray_id() -> egui::Id {
    egui::Id::new("develop-tray")
}

/// Shortcut label shown in an Edit category's rail tooltip.
fn category_shortcut(index: usize) -> String {
    let digit = index + 1;
    if cfg!(target_os = "macos") {
        format!("⌥{digit}")
    } else {
        format!("Alt+{digit}")
    }
}

/// Accent dot color tuned for legibility on dark and light palettes alike.
pub(in crate::app) fn edited_dot_color(palette: &theme::Palette) -> Color32 {
    palette.edited_dot()
}

impl Editor {
    /// The rail, drawn first so it takes the window's right edge, outside the
    /// single right panel. The right panel's toggle (F8) hides the rail and the
    /// right panel together; the rail switches the single right panel 1:1
    /// between Edit categories, tools, and Presets / Looks / History.
    /// Returns whether a Presets / Looks / History tab should be drawn.
    pub(in crate::app) fn develop_rail_edge(&mut self, ui: &mut egui::Ui) -> bool {
        if !self.panel_shown(WorkspacePanel::Right) {
            return false;
        }
        let click = self.develop_rail(ui, self.develop_tabs_open());
        match click {
            Some(TabClick::Open(tab)) => {
                if has_drawer(self.view.tool()) {
                    self.view.toggle(self.view.tool());
                }
                self.set_develop_tab(tab);
                self.open_develop_tabs();
            }
            Some(TabClick::Fold) => {
                self.fold_develop_tabs();
            }
            Some(TabClick::Category(category)) => {
                let showing_this = !has_drawer(self.view.tool())
                    && !self.panel_shown(WorkspacePanel::Presets)
                    && self.panel_shown(WorkspacePanel::Adjustments)
                    && self.core.panels.edit_category == category;
                if showing_this {
                    self.change_panels(PanelChange::Toggle(WorkspacePanel::Adjustments));
                } else {
                    self.show_develop_edit_category(category);
                }
            }
            Some(TabClick::Tool(tool)) => {
                if self.view.tool() != tool {
                    self.fold_develop_tabs();
                }
                self.view.toggle(tool);
            }
            Some(TabClick::Generator(provenance)) => {
                let already = self
                    .open_rail_generator()
                    .is_some_and(|o| o.provenance == provenance);
                if !already {
                    self.fold_develop_tabs();
                }
                self.toggle_generator(&provenance);
            }
            None => {}
        }
        self.develop_tabs_open()
    }
    /// Whether the adjustments (or an open tool's drawer) are eligible to show
    /// inside the right panel when no tab is taking its place.
    pub(in crate::app) fn develop_adjustments_shown(&self) -> bool {
        self.panel_shown(WorkspacePanel::Adjustments) || has_drawer(self.view.tool())
    }
    /// Whether Develop's Presets / Looks / History tab shows, for the keyboard
    /// shortcut pins and tests.
    #[cfg(all(test, not(target_os = "windows")))]
    pub(in crate::app) fn develop_tabs_shown(&self) -> bool {
        self.develop_tabs_open()
    }
    /// Whether Presets / Looks / History currently occupies the right panel:
    /// visible under the shown right panel and not displaced by a tool drawer.
    fn develop_tabs_open(&self) -> bool {
        self.panel_shown(WorkspacePanel::Right)
            && self.panel_shown(WorkspacePanel::Presets)
            && !has_drawer(self.view.tool())
    }
    /// Opens the Presets / Looks / History tab inside the right panel (leaving
    /// whole-window mode if active, showing the right panel if hidden, and
    /// closing any open tool drawer); false if the layout could not be saved.
    pub(in crate::app) fn open_develop_tabs(&mut self) -> bool {
        if self.core.chrome.hidden(self.core.module) {
            let view = self.core.chrome.show();
            self.chrome_view(view);
            // The top bar and left sidebar were laid out before this command;
            // repaint immediately so whole-window chrome returns in full.
            self.core.wake_now();
        }
        if has_drawer(self.view.tool()) {
            self.view.toggle(self.view.tool());
        }
        if !self
            .core
            .panels
            .of(self.core.module)
            .shown(WorkspacePanel::Right)
            && !self.change_panels(PanelChange::Toggle(WorkspacePanel::Right))
        {
            return false;
        }
        self.core
            .panels
            .of(self.core.module)
            .shown(WorkspacePanel::Presets)
            || self.change_panels(PanelChange::Toggle(WorkspacePanel::Presets))
    }
    /// Closes the Presets / Looks / History tab, returning to Edit sliders if
    /// they are open; false if the layout could not be saved.
    pub(in crate::app) fn fold_develop_tabs(&mut self) -> bool {
        if !self
            .core
            .panels
            .of(self.core.module)
            .shown(WorkspacePanel::Presets)
        {
            return true;
        }
        self.change_panels(PanelChange::Toggle(WorkspacePanel::Presets))
    }
    /// Switches the right panel directly to Edit sliders on the active category
    /// (closing any open tool drawer or Presets / Looks / History view and
    /// unfolding the right panel and Adjustments).
    pub(in crate::app) fn show_develop_edit(&mut self) {
        self.show_develop_edit_category(self.core.panels.edit_category);
    }
    /// Switches the right panel directly to Edit sliders on `category`
    /// (idempotent: leaves whole-window mode if active, shows the right panel
    /// if hidden, closes any open tool drawer or Presets / Looks / History
    /// view, unfolds Adjustments, and activates `category`).
    pub(in crate::app) fn show_develop_edit_category(&mut self, category: EditCategory) {
        if self.core.chrome.hidden(self.core.module) {
            let view = self.core.chrome.show();
            self.chrome_view(view);
            // Repaint immediately so the top bar and left sidebar skipped
            // earlier in this frame return together with the right panel.
            self.core.wake_now();
        }
        if has_drawer(self.view.tool()) {
            self.view.toggle(self.view.tool());
        }
        if !self
            .core
            .panels
            .of(self.core.module)
            .shown(WorkspacePanel::Right)
        {
            self.change_panels(PanelChange::Toggle(WorkspacePanel::Right));
        }
        self.fold_develop_tabs();
        if !self
            .core
            .panels
            .of(self.core.module)
            .shown(WorkspacePanel::Adjustments)
        {
            self.change_panels(PanelChange::Toggle(WorkspacePanel::Adjustments));
        }
        self.set_edit_category(category);
    }
    /// Toggles the Presets / Looks / History tab inside the right panel, for
    /// `panels:presets` and Shift+F8. False if the layout could not be saved.
    pub(in crate::app) fn toggle_develop_tabs(&mut self) -> bool {
        if self.develop_tabs_open() {
            self.fold_develop_tabs()
        } else {
            self.open_develop_tabs()
        }
    }
    /// Basic's Browse looks: opens the Looks tab on the photo's look, or folds
    /// it back to Edit sliders when Looks is already showing.
    pub(in crate::app) fn toggle_browse_looks(&mut self) {
        if self.develop_tabs_open() && self.core.panels.develop_tab == DevelopTab::Looks {
            // Folding refuses only for a Library draft, which Develop has none of.
            self.fold_develop_tabs();
        } else {
            self.browse_looks();
        }
    }
    /// Ends hover previews or pending snapshot renames for any tab not drawn
    /// this frame.
    pub(in crate::app) fn cleanup_hidden_develop_tabs(&mut self, open: bool) {
        let drawn = open.then_some(self.core.panels.develop_tab);
        if drawn != Some(DevelopTab::Presets) && self.core.presets.hover.is_some() {
            self.end_preset_hover();
        }
        if drawn != Some(DevelopTab::Looks) && self.core.looks.hover.is_some() {
            self.end_look_hover();
        }
        if drawn != Some(DevelopTab::History) {
            self.commit_snapshot_rename();
        }
    }
    /// Standalone wrapper kept for unit tests that drive the tab view directly
    /// without the full workspace frame.
    #[cfg(test)]
    pub(in crate::app) fn develop_tab_panel(&mut self, ui: &mut egui::Ui, open: bool) {
        self.cleanup_hidden_develop_tabs(open);
        if open {
            let fill = theme::palette(ui.ctx()).tone(Tone::WINDOW);
            egui::Panel::right("presets")
                .default_size(crate::app::shell::workspace::ADJUSTMENTS_DEFAULT)
                .min_size(crate::app::shell::workspace::PRESETS_MIN)
                .max_size(400.)
                .frame(egui::Frame::side_top_panel(ui.style()).fill(fill))
                .show(ui, |ui| self.develop_tray_pane(ui));
        }
    }
    /// Draws the active Presets, Looks, or History view inside the right panel
    /// below the pinned Histogram.
    pub(in crate::app) fn develop_tray_pane(&mut self, ui: &mut egui::Ui) {
        let rect = ui.available_rect_before_wrap();
        ui.interact(rect, tray_id(), Sense::hover());
        let _side = SectionSide::enter(ui, SectionGroup::DevelopLeft);
        match self.core.panels.develop_tab {
            DevelopTab::Presets => self.presets_ui(ui),
            DevelopTab::Looks => self.looks_ui(ui),
            DevelopTab::History => self.history_tab(ui),
        }
    }
    /// What the rail shows, top to bottom in the user's order, each with its
    /// place in that order, and the order itself. An extension's tool not
    /// offered now is only in the order.
    pub(super) fn rail_items(&self) -> (Vec<(usize, RailItem)>, Vec<String>) {
        let offered = self.rail_tools();
        let mut items: Vec<RailItem> = (0..CATEGORIES.len()).map(RailItem::Category).collect();
        items.push(RailItem::Separator);
        items.extend(
            DRAWER_TOOLS
                .into_iter()
                .filter(|(tool, ..)| offered.contains(tool))
                .map(|(tool, tip, name)| RailItem::Tool(tool, tip, name)),
        );
        items.extend(self.rail_generators().into_iter().map(RailItem::Generator));
        items.push(RailItem::Separator);
        items.extend(TABS.map(|(tab, icon, name)| RailItem::Tab(tab, icon, name)));
        let keys = items.iter().map(RailItem::key).collect();
        let order = full_order(&self.view.rail_order, keys);
        let shown = order
            .iter()
            .enumerate()
            .filter_map(|(at, key)| {
                if key == SEPARATOR {
                    return Some((at, RailItem::Separator));
                }
                let i = items.iter().position(|item| item.key() == *key)?;
                Some((at, items.swap_remove(i)))
            })
            .collect();
        (shown, order)
    }
    /// Keeps `order` for the rail; empty puts it back as it first was.
    pub(super) fn set_rail_order(&mut self, order: Vec<String>) {
        self.view.rail_order = order;
        self.save_panels();
    }
    /// Draws the rail and returns what a click on it asked for. Cmd-dragging
    /// a button moves it: it follows the pointer while the others make room
    /// where it would go, and releasing it off the rail or pressing Escape
    /// leaves the order as it was. Cmd-clicking the rail opens its menu.
    fn develop_rail(&mut self, ui: &mut egui::Ui, open: bool) -> Option<TabClick> {
        let palette = theme::palette(ui.ctx());
        let dot_color = edited_dot_color(&palette);
        let mut click = None;
        let mut reordered = None;
        let tool = self.view.tool();
        let photo = self.core.document.full().is_some() && !self.view.compare.before_only();
        let recipe = self.core.document.edit.recipe().clone();
        let defaults = self.core.document.defaults.as_ref().map(|d| &d.recipe);
        let edited_cats: [bool; 5] =
            EditCategory::ALL.map(|cat| defaults.is_some_and(|d| cat.is_edited(&recipe, d)));
        let editing = !has_drawer(tool) && !open && self.panel_shown(WorkspacePanel::Adjustments);
        let active_cat = self.core.panels.edit_category;
        egui::Panel::right("develop-rail")
            .resizable(false)
            .exact_size(RAIL_WIDTH)
            .frame(egui::Frame::new().fill(palette.tone(Tone::WINDOW)))
            .show(ui, |ui| {
                // Taller than the window when many generators are offered:
                // the rail then scrolls, without a bar it is too narrow for.
                let (mut items, order) = self.rail_items();
                egui::ScrollArea::vertical()
                    .id_salt("develop-rail-scroll")
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        let top = ui.max_rect();
                        cancel_drag::<DraggedRailItem>(ui.ctx());
                        let release = released(ui.ctx());
                        // The button being dragged and the pointer's height.
                        let lifted = egui::DragAndDrop::payload::<DraggedRailItem>(ui.ctx())
                            .zip(release.map(|(at, _)| at).or(ui.ctx().pointer_latest_pos()))
                            .filter(|(_, at)| ui.clip_rect().contains(*at))
                            .map(|(dragged, at)| (dragged, at.y));
                        if let Some((dragged, at)) = &lifted {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                            // Measured in the order kept, so the rows moving
                            // aside don't change the slot under the pointer.
                            let slot = row_centers(&items)
                                .iter()
                                .filter(|center| top.top() + **center < *at)
                                .count();
                            let shown: Vec<usize> = items.iter().map(|(at, _)| *at).collect();
                            let from = items.iter().position(|(_, item)| item.key() == dragged.0);
                            if let Some(from) = from
                                && let Some(order) = moved(&order, &shown, from, slot)
                            {
                                let item = items.remove(from);
                                items.insert(if slot > from { slot - 1 } else { slot }, item);
                                if release.is_some() {
                                    egui::DragAndDrop::clear_payload(ui.ctx());
                                    reordered = Some(order);
                                }
                            }
                        }
                        let centers = row_centers(&items);
                        let height = centers.last().map_or(0., |y| y + ROW_PITCH + 16.);
                        let rail = Rect::from_min_size(
                            top.min,
                            Vec2::new(top.width(), height.max(ui.available_height())),
                        );
                        let background = ui.allocate_rect(rail, Sense::hover());
                        let for_menu = release.is_some_and(|(_, held)| held.command || held.ctrl);
                        // By where it was released, as `for_menu` keeps the
                        // button there from being clicked.
                        let released_here = release.is_some_and(|(at, _)| {
                            rail.intersect(ui.clip_rect()).contains(at)
                                && (ui.ctx().layer_id_at(at))
                                    .is_none_or(|layer| layer == ui.layer_id())
                        });
                        let open_menu = ui.input(|i| {
                            (background.contains_pointer() && i.pointer.secondary_clicked())
                                || (for_menu && released_here && i.pointer.primary_clicked())
                        });
                        menu_at_pointer(&background, open_menu, |ui| {
                            menu_width(ui, 160.);
                            ui.spacing_mut().item_spacing.y = 0.;
                            if menu_item(ui, "Customize Rail…", "", true, false) {
                                self.modal = Some(crate::app::Modal::CustomizeRail);
                            }
                            let custom = !self.view.rail_order.is_empty();
                            if menu_item(ui, "Reset Rail", "", custom, false) {
                                reordered = Some(Vec::new());
                            }
                        });
                        let button =
                    |ui: &mut egui::Ui,
                     y: f32,
                     id: egui::Id,
                     key: &str,
                     active: bool,
                     enabled: bool,
                     edited: bool,
                     a11y_name: &str,
                     tip: String,
                     paint: &dyn Fn(&egui::Painter, Pos2, egui::Color32)| {
                        let center = Pos2::new(rail.center().x, rail.top() + y);
                        let rect = Rect::from_center_size(center, Vec2::splat(BUTTON_SIZE));
                        let sense = if enabled {
                            Sense::click_and_drag()
                        } else {
                            Sense::DRAG
                        };
                        let response = ui
                            .interact(rect, id, sense)
                            .on_hover_text(format!("{tip}\n{MOVE_HINT}"))
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        response.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::WidgetType::Button,
                                enabled,
                                active,
                                a11y_name,
                            )
                        });
                        if response.drag_started() && ui.input(|i| i.modifiers.command) {
                            egui::DragAndDrop::set_payload(
                                ui.ctx(),
                                DraggedRailItem(key.to_owned()),
                            );
                        }
                        let lifted = lifted.as_ref().filter(|(dragged, _)| dragged.0 == key);
                        let hovered = enabled && response.hovered();
                        let (painter, center) = match lifted {
                            Some((_, at)) => {
                                let layer = egui::LayerId::new(egui::Order::Tooltip, id);
                                (ui.ctx().layer_painter(layer), Pos2::new(center.x, *at))
                            }
                            None => (ui.painter().clone(), center),
                        };
                        let rect = Rect::from_center_size(center, rect.size());
                        if active || hovered || lifted.is_some() {
                            let fill =
                                palette.tone(if active { Tone::OUTLINE } else { Tone::RAISED });
                            painter.rect_filled(rect, radius::CARD, fill);
                        }
                        if active {
                            painter.rect_filled(
                                Rect::from_min_size(
                                    Pos2::new(rail.right() - 2.5, rect.top() + 7.),
                                    Vec2::new(2.5, rect.height() - 14.),
                                ),
                                1.25,
                                palette.accent(),
                            );
                        }
                        let tint = palette.tone(match (enabled, active, hovered) {
                            (false, ..) => Tone::OUTLINE_STRONG,
                            (_, true, _) => Tone::BRIGHT,
                            (_, _, true) => Tone::TEXT,
                            _ => Tone::MUTED,
                        });
                        paint(&painter, center, tint);
                        if edited {
                            painter.circle_filled(
                                Pos2::new(rect.right() - 4.5, rect.top() + 4.5),
                                2.25,
                                dot_color,
                            );
                        }
                        response.clicked() && !for_menu
                    };
                        let divider = |ui: &egui::Ui, y: f32| {
                            let sep_y = rail.top() + y;
                            ui.painter().line_segment(
                                [
                                    Pos2::new(rail.left() + 10., sep_y),
                                    Pos2::new(rail.right() - 10., sep_y),
                                ],
                                Stroke::new(space::HAIR, palette.tone(Tone::OUTLINE_STRONG)),
                            );
                        };
                        let open_on = self.open_rail_generator().map(|o| o.provenance);
                        // Strictly one rail button is active at a time.
                        for ((_, item), y) in items.into_iter().zip(centers) {
                            let key = &item.key();
                            match item {
                                RailItem::Separator => divider(ui, y),
                                RailItem::Category(index) => {
                                    let (cat, icon, name, desc) = CATEGORIES[index];
                                    let active = editing && active_cat == cat;
                                    let edited = edited_cats[index];
                                    let shortcut = category_shortcut(index);
                                    let state = if edited { " (edited)" } else { "" };
                                    let hide = if active { "Hide " } else { "" };
                                    let tip = format!("{hide}{name}{state} · {desc} · {shortcut}");
                                    let paint = |p: &egui::Painter, c: Pos2, tint: Color32| {
                                        icons::paint_at(p, icon, c, ICON_SIZE, tint)
                                    };
                                    let id = category_id(cat);
                                    if button(
                                        ui, y, id, key, active, true, edited, name, tip, &paint,
                                    ) {
                                        click = Some(TabClick::Category(cat));
                                    }
                                }
                                RailItem::Tool(t, tip, _) => {
                                    let paint = |p: &egui::Painter, c: Pos2, tint: Color32| {
                                        icons::paint_at(p, tool_icon(t), c, ICON_SIZE, tint)
                                    };
                                    let (id, active) = (tool_id(t), tool == t);
                                    let text = tip.to_string();
                                    if button(
                                        ui, y, id, key, active, photo, false, tip, text, &paint,
                                    ) {
                                        click = Some(TabClick::Tool(t));
                                    }
                                }
                                RailItem::Generator(offer) => {
                                    let broken = self.generator_icon_broken(&offer, ICON_SIZE);
                                    let icon = self.generator_icon(&offer).filter(|_| !broken);
                                    let paint =
                                        |p: &egui::Painter, c: Pos2, tint: Color32| match &icon {
                                            Some(uri) => {
                                                icons::paint_uri_at(p, uri, c, ICON_SIZE, tint)
                                            }
                                            None => icons::paint_at(
                                                p,
                                                Icon::Failed,
                                                c,
                                                ICON_SIZE,
                                                palette.warning(),
                                            ),
                                        };
                                    let tip = if broken {
                                        format!("{} · its icon can't be shown", offer.name)
                                    } else {
                                        offer.name.clone()
                                    };
                                    let active =
                                        open_on.as_deref() == Some(offer.provenance.as_str());
                                    let id = generator_id(&offer.provenance);
                                    let name = &offer.name;
                                    if button(
                                        ui, y, id, key, active, photo, false, name, tip, &paint,
                                    ) {
                                        click = Some(TabClick::Generator(offer.provenance));
                                    }
                                }
                                RailItem::Tab(tab, icon, name) => {
                                    let active = open && self.core.panels.develop_tab == tab;
                                    let verb = if active { "Hide" } else { "Show" };
                                    let tip = format!("{verb} {name}");
                                    let paint = |p: &egui::Painter, c: Pos2, tint: Color32| {
                                        icons::paint_at(p, icon, c, ICON_SIZE, tint)
                                    };
                                    let id = rail_id(tab);
                                    if button(
                                        ui, y, id, key, active, true, false, name, tip, &paint,
                                    ) {
                                        click = Some(if active {
                                            TabClick::Fold
                                        } else {
                                            TabClick::Open(tab)
                                        });
                                    }
                                }
                            }
                        }
                    });
            });
        if let Some(order) = reordered {
            self.set_rail_order(order);
        }
        click
    }
    /// The History tab: the open photo's Snapshots over its History.
    fn history_tab(&mut self, ui: &mut egui::Ui) {
        if self.core.document.metadata.is_none() {
            ui.add_space(space::M);
            ui.horizontal(|ui| {
                ui.add_space(inset::ADJUSTMENT_CONTENT);
                ui.label(
                    egui::RichText::new("Open a photo to see its snapshots and history.")
                        .size(text::SMALL)
                        .color(theme::palette(ui.ctx()).tone(Tone::FAINT)),
                );
            });
            return;
        }
        ui.spacing_mut().item_spacing.y = 0.;
        egui::ScrollArea::vertical()
            .id_salt("history-list")
            .max_height(ui.available_height())
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                self.snapshots_section(ui);
                self.history_section(ui);
            });
    }
}

#[cfg(test)]
mod tests {
    use super::{full_order, moved};

    fn keys(names: &str) -> Vec<String> {
        names.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn a_button_missing_from_the_saved_order_follows_its_default_neighbour() {
        let default = keys("basic separator crop fill separator presets");
        let full = |saved| full_order(&keys(saved), default.clone());
        assert_eq!(full(""), default);
        assert_eq!(
            full("presets separator crop gone basic"),
            keys("presets separator crop fill gone basic")
        );
        assert_eq!(full("crop"), keys("basic crop fill presets"));
        assert_eq!(
            full("crop separator basic crop fill separator presets basic"),
            keys("crop separator basic fill separator presets")
        );
    }

    #[test]
    fn a_moved_entry_lands_in_its_slot_and_hidden_ones_stay() {
        let order = keys("basic hidden separator crop separator");
        let to = |from, slot| moved(&order, &[0, 2, 3, 4], from, slot);
        assert_eq!(
            to(2, 0),
            Some(keys("crop basic hidden separator separator"))
        );
        assert_eq!(
            to(0, 4),
            Some(keys("hidden separator crop separator basic"))
        );
        assert_eq!(
            to(3, 1),
            Some(keys("basic hidden separator separator crop"))
        );
        assert_eq!(to(1, 1), None);
        assert_eq!(to(1, 2), None);
        let twice = keys("basic separator separator");
        assert_eq!(moved(&twice, &[0, 1, 2], 1, 3), None);
    }
}
