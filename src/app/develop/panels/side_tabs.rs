//! Develop's tab panel: Presets, and Snapshots over History, one at a time,
//! beside the photo on the right (the default) or the left. A slim rail at the
//! window's right edge first switches the adjustments panel between Edit and
//! the Crop, Remove, Red Eye and Masking drawers, then, under them, switches
//! the tab; the open tab's button folds the panel and any brings it back. On
//! the left, the tab buttons move to a rail of their own between the catalog's
//! sidebar and the panel; the left panel's toggle (F7) hides the sidebar alone,
//! leaving them at the window's left edge, as Lightroom's Develop has them.
//! A right click on a tab button moves the panel to the other side. A window
//! too narrow for it and the photo shows it folded until a tab is asked for.
use crate::app::Editor;
use crate::app::develop::panels::inspector::{DRAWER_TOOLS, has_drawer, tool_icon};
use crate::app::develop::state::Tool;
use crate::app::shell::panels::{DevelopTab, PanelChange, TabsSide, WorkspacePanel};
use crate::app::ui::design::{Tone, radius, space, text};
use crate::app::ui::icons::{self, Icon};
use crate::app::ui::theme;
use crate::app::ui::widgets::{SectionGroup, SectionSide, context_menu, menu_item, menu_width};
use eframe::egui::{self, Pos2, Rect, Sense, Vec2};

/// The rail's width.
const RAIL_WIDTH: f32 = 36.;
/// The tab panel's width until the user drags it.
const PANEL_WIDTH: f32 = 245.;
/// The photo's narrowest width before the tab panel folds by itself.
const PHOTO_MIN: f32 = 400.;
/// The tabs, top to bottom on the rail, with their icons and names.
const TABS: [(DevelopTab, Icon, &str); 2] = [
    (DevelopTab::Presets, Icon::Presets, "Presets"),
    (DevelopTab::History, Icon::History, "History"),
];

/// What a click on the rail asked for.
enum TabClick {
    /// Show this tab, opening the panel.
    Open(DevelopTab),
    Fold,
    /// Show the adjustments, closing the open tool's drawer.
    Edit,
    /// Open or close this tool, its drawer in place of the adjustments.
    Tool(Tool),
    /// Open or close this generator's tool, by its provenance.
    Generator(String),
    /// Move the tab panel to this side.
    Side(TabsSide),
}

/// A rail button's id, fixed so tests can find it.
pub(in crate::app) fn rail_id(tab: DevelopTab) -> egui::Id {
    egui::Id::new(("develop-rail", tab))
}
/// The rail's Edit button's id.
pub(in crate::app) fn edit_id() -> egui::Id {
    egui::Id::new("develop-rail-edit")
}
/// A generator's rail button's id, by its provenance.
pub(in crate::app) fn generator_id(provenance: &str) -> egui::Id {
    egui::Id::new(("develop-rail-generator", provenance))
}
/// A tool's rail button's id.
pub(in crate::app) fn tool_id(tool: Tool) -> egui::Id {
    egui::Id::new(("develop-rail-tool", format!("{tool:?}")))
}
/// The tab buttons' own rail, when the tab panel is on the left.
fn left_rail_id() -> egui::Id {
    egui::Id::new("develop-tabs-rail")
}
/// Whether a tab was asked for while the window had no room for the panel.
fn peek_id() -> egui::Id {
    egui::Id::new("develop-tabs-peek")
}
/// Whether the window had room for the panel beside the photo last frame.
fn room_id() -> egui::Id {
    egui::Id::new("develop-tabs-room")
}

impl Editor {
    /// The rails, drawn first so the right one takes the window's right
    /// edge, outside the adjustments, and the left one the catalog's
    /// sidebar's edge, or the window's while the sidebar is hidden. The right
    /// panel's toggle (F8) hides its rail and the adjustments, and the tab
    /// panel when it is on the right. On the left the tab panel is not the
    /// left panel's: F7 hides the catalog's sidebar alone, and the tab panel
    /// folds with its rail or Shift+F8. The rail folds the adjustments or the
    /// tab panel alone.
    /// Returns whether the tab panel opens, for [`Self::develop_tab_panel`]
    /// to draw once the adjustments are.
    pub(in crate::app) fn develop_rail_edge(&mut self, ui: &mut egui::Ui) -> bool {
        let ctx = ui.ctx().clone();
        let side = self.panels.develop_tabs_side;
        let right = self.panel_shown(WorkspacePanel::Right);
        // The left rail stays while any side panel shows, so the tab panel can
        // be folded and brought back with the catalog's sidebar hidden; it
        // goes once all of them are hidden (Tab).
        let left_rail = side == TabsSide::Left
            && [
                WorkspacePanel::Left,
                WorkspacePanel::Right,
                WorkspacePanel::Presets,
            ]
            .into_iter()
            .any(|panel| self.panel_shown(panel));
        let width = |id: &str, default: f32| {
            egui::containers::panel::PanelState::load(&ctx, egui::Id::new(id))
                .map_or(default, |state| state.outer_rect.width())
        };
        let adjustments = if right && self.develop_adjustments_shown() {
            width(
                "adjustments",
                crate::app::shell::workspace::ADJUSTMENTS_DEFAULT,
            )
        } else {
            0.
        };
        let rails = [right, left_rail].iter().filter(|r| **r).count() as f32 * RAIL_WIDTH;
        let room =
            ui.available_width() - rails - adjustments - width("presets", PANEL_WIDTH) >= PHOTO_MIN;
        ctx.data_mut(|d| d.insert_temp(room_id(), room));
        let open = self.develop_tabs_open();
        let mut click = None;
        if right {
            click = self.develop_rail(ui, open, side == TabsSide::Right);
        }
        if left_rail {
            click = click.or(self.develop_tabs_rail(ui, open));
        }
        match click {
            Some(TabClick::Open(tab)) => {
                self.set_develop_tab(tab);
                self.open_develop_tabs();
            }
            Some(TabClick::Fold) => {
                self.fold_develop_tabs();
            }
            Some(TabClick::Edit) => {
                // From a tool, back to the adjustments; on them, folds them.
                if has_drawer(self.view.tool()) {
                    self.view.toggle(self.view.tool());
                    if !self.panel_shown(WorkspacePanel::Adjustments) {
                        self.change_panels(PanelChange::Toggle(WorkspacePanel::Adjustments));
                    }
                } else {
                    self.change_panels(PanelChange::Toggle(WorkspacePanel::Adjustments));
                }
            }
            Some(TabClick::Tool(tool)) => self.view.toggle(tool),
            Some(TabClick::Generator(provenance)) => self.toggle_generator(&provenance),
            Some(TabClick::Side(side)) => self.set_develop_tabs_side(side),
            None => {}
        }
        // On the right it goes with the right panel (F8); on the left it is
        // its own, beside the catalog's sidebar or without it (F7).
        let side_shown = match self.panels.develop_tabs_side {
            TabsSide::Right => self.panel_shown(WorkspacePanel::Right),
            TabsSide::Left => true,
        };
        side_shown && self.develop_tabs_open()
    }
    /// Whether the adjustments panel shows, under a shown right panel: the
    /// adjustments unless Edit folded them, or the open tool's drawer.
    pub(in crate::app) fn develop_adjustments_shown(&self) -> bool {
        self.panel_shown(WorkspacePanel::Adjustments) || has_drawer(self.view.tool())
    }
    /// Whether Develop's tab panel shows, peeking into a narrow window too, for
    /// the keyboard shortcut pins.
    // The pins don't run on Windows (`shell::workspace`).
    #[cfg(all(test, not(target_os = "windows")))]
    pub(in crate::app) fn develop_tabs_shown(&self) -> bool {
        self.develop_tabs_open()
    }
    /// Whether the tab panel shows its tab: not folded, and with room beside
    /// the photo as last laid out, or asked for in a narrow window.
    fn develop_tabs_open(&self) -> bool {
        let (room, peek) = self.context.data(|d| {
            (
                d.get_temp::<bool>(room_id()).unwrap_or(true),
                d.get_temp::<bool>(peek_id()).unwrap_or(false),
            )
        });
        self.panel_shown(WorkspacePanel::Presets) && (room || peek)
    }
    /// Opens the tab panel on its tab, in a narrow window too; false if the
    /// layout could not be saved.
    fn open_develop_tabs(&mut self) -> bool {
        let room = self
            .context
            .data(|d| d.get_temp::<bool>(room_id()).unwrap_or(true));
        let shown = self.panel_shown(WorkspacePanel::Presets)
            || self.change_panels(PanelChange::Toggle(WorkspacePanel::Presets));
        self.context.data_mut(|d| d.insert_temp(peek_id(), !room));
        shown
    }
    /// Folds the tab panel. One asked for in a narrow window folds back to
    /// fit and stays unfolded for a wider one; false if the layout could not
    /// be saved.
    fn fold_develop_tabs(&mut self) -> bool {
        let (room, peek) = self.context.data(|d| {
            (
                d.get_temp::<bool>(room_id()).unwrap_or(true),
                d.get_temp::<bool>(peek_id()).unwrap_or(false),
            )
        });
        if peek && !room {
            self.context.data_mut(|d| d.insert_temp(peek_id(), false));
            true
        } else {
            self.change_panels(PanelChange::Toggle(WorkspacePanel::Presets))
        }
    }
    /// Folds the tab panel if its tab shows, or opens it, as its open tab's
    /// rail button and the others do: for `panels:presets`. False if the
    /// layout could not be saved.
    pub(in crate::app) fn toggle_develop_tabs(&mut self) -> bool {
        if self.develop_tabs_open() {
            self.fold_develop_tabs()
        } else {
            self.open_develop_tabs()
        }
    }
    /// The tab panel between the adjustments and the photo, if `open`.
    pub(in crate::app) fn develop_tab_panel(&mut self, ui: &mut egui::Ui, open: bool) {
        // A tab not drawn this frame (folded or too narrow) lets go of what
        // it was doing: Presets ends a preview it was showing, History saves
        // a snapshot name being typed.
        let drawn = open.then_some(self.panels.develop_tab);
        if drawn != Some(DevelopTab::Presets) && self.presets.hover.is_some() {
            self.end_preset_hover();
        }
        if drawn != Some(DevelopTab::History) {
            self.commit_snapshot_rename();
        }
        if open {
            self.tab_panel(ui);
        }
    }
    fn tab_panel(&mut self, ui: &mut egui::Ui) {
        let fill = theme::palette(ui.ctx()).tone(Tone::WINDOW);
        // One id on either side, so the panel keeps its width when it moves.
        let panel = match self.panels.develop_tabs_side {
            TabsSide::Right => egui::Panel::right("presets"),
            TabsSide::Left => egui::Panel::left("presets"),
        };
        panel
            .default_size(PANEL_WIDTH)
            .min_size(crate::app::shell::workspace::PRESETS_MIN)
            .max_size(400.)
            .frame(egui::Frame::side_top_panel(ui.style()).fill(fill))
            .show(ui, |ui| {
                // Its own side in Solo Mode wherever it is drawn, so moving it
                // changes no section's state.
                let _side = SectionSide::enter(ui, SectionGroup::DevelopLeft);
                match self.panels.develop_tab {
                    DevelopTab::Presets => self.presets_ui(ui),
                    DevelopTab::History => self.history_tab(ui),
                }
            });
    }
    /// The tab buttons' rail on the left, between the catalog's sidebar (or
    /// the window's edge) and the tab panel.
    fn develop_tabs_rail(&mut self, ui: &mut egui::Ui, open: bool) -> Option<TabClick> {
        let palette = theme::palette(ui.ctx());
        let mut click = None;
        egui::Panel::left(left_rail_id())
            .resizable(false)
            .exact_size(RAIL_WIDTH)
            .frame(egui::Frame::new().fill(palette.tone(Tone::WINDOW)))
            .show(ui, |ui| {
                let rail = ui.max_rect();
                ui.allocate_rect(rail, Sense::hover());
                click = self.tab_buttons(ui, rail, 24., open, TabsSide::Left);
            });
        click
    }
    /// Presets' and History's buttons on a rail, from `y` down, each with the
    /// menu that moves the tab panel to the other side.
    fn tab_buttons(
        &mut self,
        ui: &mut egui::Ui,
        rail: Rect,
        mut y: f32,
        open: bool,
        side: TabsSide,
    ) -> Option<TabClick> {
        let mut click = None;
        for (tab, icon, name) in TABS {
            let active = open && self.panels.develop_tab == tab;
            let tip = if active {
                format!("Hide {name}")
            } else {
                format!("Show {name}")
            };
            let paint = |p: &egui::Painter, c: Pos2, tint: egui::Color32| {
                icons::paint_at(p, icon, c, 16., tint)
            };
            let response = rail_button(ui, rail, y, rail_id(tab), active, true, tip, side, &paint);
            if response.clicked() {
                click = Some(if active {
                    TabClick::Fold
                } else {
                    TabClick::Open(tab)
                });
            }
            context_menu(&response, |ui| {
                menu_width(ui, 160.);
                for (choice, label) in [
                    (TabsSide::Left, "Show on the Left"),
                    (TabsSide::Right, "Show on the Right"),
                ] {
                    if menu_item(ui, label, "", true, choice == side) {
                        click = Some(TabClick::Side(choice));
                        ui.close();
                    }
                }
            });
            y += 36.;
        }
        click
    }
    /// The right rail: Edit and the tools, the extensions' generators, then
    /// the tab buttons when `tabs`, the tab panel being on the right.
    fn develop_rail(&mut self, ui: &mut egui::Ui, open: bool, tabs: bool) -> Option<TabClick> {
        let palette = theme::palette(ui.ctx());
        let mut click = None;
        let tool = self.view.tool();
        let photo = self.document.full().is_some() && !self.view.compare.before_only();
        egui::Panel::right("develop-rail")
            .resizable(false)
            .exact_size(RAIL_WIDTH)
            .frame(egui::Frame::new().fill(palette.tone(Tone::WINDOW)))
            .show(ui, |ui| {
                // Taller than the window when many generators are offered:
                // the rail then scrolls, without a bar it is too narrow for.
                let tab_rows = if tabs { TABS.len() } else { 0 };
                let rows = 1 + DRAWER_TOOLS.len() + self.rail_generators().len() + tab_rows;
                let height = 24. + 36. * rows as f32 + 32.;
                egui::ScrollArea::vertical()
                    .id_salt("develop-rail-scroll")
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        let top = ui.max_rect();
                        let rail = Rect::from_min_size(
                            top.min,
                            Vec2::new(top.width(), height.max(ui.available_height())),
                        );
                        ui.allocate_rect(rail, Sense::hover());
                        let right = TabsSide::Right;
                        // Edit and the tools first, each in the adjustments' place.
                        let mut y = 24.;
                        let edit = |p: &egui::Painter, c: Pos2, tint: egui::Color32| {
                            icons::paint_at(p, Icon::Edit, c, 16., tint)
                        };
                        let editing =
                            !has_drawer(tool) && self.panel_shown(WorkspacePanel::Adjustments);
                        let tip = if editing { "Hide Edit" } else { "Show Edit" };
                        if rail_button(
                            ui,
                            rail,
                            y,
                            edit_id(),
                            editing,
                            true,
                            tip.into(),
                            right,
                            &edit,
                        )
                        .clicked()
                        {
                            click = Some(TabClick::Edit);
                        }
                        y += 36.;
                        let offered = self.rail_tools();
                        for (t, tip, _) in DRAWER_TOOLS {
                            if !offered.contains(&t) {
                                continue;
                            }
                            let paint = |p: &egui::Painter, c: Pos2, tint: egui::Color32| {
                                icons::paint_at(p, tool_icon(t), c, 16., tint)
                            };
                            let id = tool_id(t);
                            if rail_button(
                                ui,
                                rail,
                                y,
                                id,
                                tool == t,
                                photo,
                                tip.into(),
                                right,
                                &paint,
                            )
                            .clicked()
                            {
                                click = Some(TabClick::Tool(t));
                            }
                            y += 36.;
                        }
                        // Then each extension's generators, one tool it names and
                        // draws with its first; its drawer has a tab for each.
                        let open_on = self.open_rail_generator().map(|o| o.provenance);
                        for offer in self.rail_generators() {
                            // Its extension's own icon: the app has none for it,
                            // only a sign that it can't be shown.
                            let broken = self.generator_icon_broken(&offer, 16.);
                            let icon = self.generator_icon(&offer).filter(|_| !broken);
                            let paint =
                                |p: &egui::Painter, c: Pos2, tint: egui::Color32| match &icon {
                                    Some(uri) => icons::paint_uri_at(p, uri, c, 16., tint),
                                    None => {
                                        icons::paint_at(p, Icon::Failed, c, 16., palette.warning())
                                    }
                                };
                            let tip = if broken {
                                format!("{} · its icon can't be shown", offer.name)
                            } else {
                                offer.name.clone()
                            };
                            let active = open_on.as_deref() == Some(offer.provenance.as_str());
                            let id = generator_id(&offer.provenance);
                            if rail_button(ui, rail, y, id, active, photo, tip, right, &paint)
                                .clicked()
                            {
                                click = Some(TabClick::Generator(offer.provenance));
                            }
                            y += 36.;
                        }
                        // The tabs after a gap, in the panel beside the adjustments.
                        if tabs {
                            y += 32.;
                            if let Some(tab) = self.tab_buttons(ui, rail, y, open, right) {
                                click = Some(tab);
                            }
                        }
                    });
            });
        click
    }
    /// The History tab: the open photo's Snapshots over its History.
    fn history_tab(&mut self, ui: &mut egui::Ui) {
        if self.document.metadata.is_none() {
            ui.add_space(space::M);
            ui.label(
                egui::RichText::new("Open a photo to see its snapshots and history.")
                    .size(text::SMALL)
                    .color(theme::palette(ui.ctx()).tone(Tone::FAINT)),
            );
            return;
        }
        ui.spacing_mut().item_spacing.y = 0.;
        egui::ScrollArea::vertical()
            .id_salt("history-list")
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                self.snapshots_section(ui);
                self.history_section(ui);
            });
    }
}

/// A rail button at `y` down `rail`: its fill, the open one's marker on the
/// window's edge of a right rail or the sidebar's edge of a left one, and its
/// icon, painted by `paint`.
#[allow(clippy::too_many_arguments)]
fn rail_button(
    ui: &mut egui::Ui,
    rail: Rect,
    y: f32,
    id: egui::Id,
    active: bool,
    enabled: bool,
    tip: String,
    side: TabsSide,
    paint: &dyn Fn(&egui::Painter, Pos2, egui::Color32),
) -> egui::Response {
    let palette = theme::palette(ui.ctx());
    let center = Pos2::new(rail.center().x, rail.top() + y);
    let rect = Rect::from_center_size(center, Vec2::splat(28.));
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let response = ui
        .interact(rect, id, sense)
        .on_hover_text(tip)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let hovered = enabled && response.hovered();
    if active || hovered {
        let fill = palette.tone(if active { Tone::OUTLINE } else { Tone::RAISED });
        ui.painter().rect_filled(rect, radius::CARD, fill);
    }
    if active {
        let edge = match side {
            TabsSide::Right => rail.right() - 2.,
            TabsSide::Left => rail.left(),
        };
        ui.painter().rect_filled(
            Rect::from_min_size(
                Pos2::new(edge, rect.top() + 7.),
                Vec2::new(2., rect.height() - 14.),
            ),
            1.,
            palette.accent(),
        );
    }
    let tint = palette.tone(match (enabled, active, hovered) {
        (false, ..) => Tone::OUTLINE_STRONG,
        (_, true, _) => Tone::BRIGHT,
        (_, _, true) => Tone::TEXT,
        _ => Tone::MUTED,
    });
    paint(ui.painter(), center, tint);
    response
}

#[cfg(test)]
#[path = "side_tabs_editor_tests.rs"]
mod editor_tests;
