//! Which of a module's panels show, as Lightroom's Tab, Shift+Tab and F6–F8
//! hide them. The left panel and the filmstrip are the same in both modules;
//! the right side is each module's own. The session keeps them across
//! launches. Hiding a panel changes only whether it is drawn, never what it holds.
use crate::app::Editor;
use crate::app::Module;
use crate::app::ui::design::{Tone, radius};
pub(crate) use crate::session::{DevelopTab, PanelChange, PanelLayout, Visibility, WorkspacePanel};
use eframe::egui;

impl Editor {
    /// Whether the module open shows `panel`. The whole-window mode (see
    /// `chrome`) hides every panel without changing the layout kept for it.
    pub(in crate::app) fn panel_shown(&self, panel: WorkspacePanel) -> bool {
        self.core.chrome.shown(self.module) && self.core.panels.of(self.module).shown(panel)
    }
    /// The open module's panels as drawn: all hidden while the whole-window
    /// mode is on, whatever the layout kept for them.
    pub(in crate::app) fn shown_panels(&self) -> PanelLayout {
        if self.core.chrome.hidden(self.module) {
            let hidden = Visibility::Hidden;
            return PanelLayout {
                left: hidden,
                right: hidden,
                filmstrip: hidden,
                presets: hidden,
                adjustments: hidden,
            };
        }
        self.core.panels.of(self.module)
    }
    /// Changes the open module's panels. A panel being hidden first lets go of
    /// what it was doing: the Library's info panel saves a field still being
    /// typed, and stays if that fails (the top bar says why); Develop's
    /// presets panel ends a hover preview and keeps a snapshot name being typed.
    /// Returns whether the panels changed.
    pub(in crate::app) fn change_panels(&mut self, change: PanelChange) -> bool {
        let layout = self.core.panels.of(self.module);
        let last = self
            .core
            .tabbed
            .filter(|(module, _)| *module == self.module)
            .map(|(_, tabbed)| tabbed);
        let (next, tabbed) = layout.changed_from(change, last, self.module);
        for panel in layout.hidden_by(next) {
            match (self.module, panel) {
                (Module::Library, WorkspacePanel::Right) => {
                    if !self.commit_library_drafts() {
                        return false;
                    }
                }
                (Module::Develop, WorkspacePanel::Presets) => {
                    self.end_preset_hover();
                    self.end_look_hover();
                    self.commit_snapshot_rename();
                }
                _ => {}
            }
        }
        self.core.panels.set(self.module, next);
        self.core.tabbed = tabbed.map(|tabbed| (self.module, tabbed));
        self.save_panels();
        true
    }
    /// A panel change asked for by a key, a command or a device: as
    /// [`Self::change_panels`], except that Develop's tab panel opens and
    /// folds as its rail does, in a narrow window too. While the whole-window
    /// mode hides every panel (see `chrome`), the change brings the chrome
    /// back with the layout as it was, rather than changing a layout no one
    /// sees. Returns false if a change could not be made.
    pub(in crate::app) fn request_panels(&mut self, change: PanelChange) -> bool {
        if self.core.chrome.hidden(self.module) {
            let view = self.core.chrome.show();
            self.chrome_view(view);
            return true;
        }
        if change != PanelChange::Toggle(WorkspacePanel::Presets) {
            return self.change_panels(change);
        }
        if self.module == Module::Develop {
            return self.toggle_develop_tabs();
        }
        // The Library has no tab panel: Develop's folds or opens, as it shows
        // there next.
        self.core.panels.develop = self.core.panels.develop.changed(change, Module::Develop);
        self.save_panels();
        true
    }
    /// Switches Develop's tab panel to `tab`. The tab left first lets go of
    /// what it was doing, as hiding the panel does.
    pub(in crate::app) fn set_develop_tab(&mut self, tab: DevelopTab) {
        if self.core.panels.develop_tab == tab {
            return;
        }
        match self.core.panels.develop_tab {
            DevelopTab::Presets => self.end_preset_hover(),
            DevelopTab::Looks => self.end_look_hover(),
            DevelopTab::History => self.commit_snapshot_rename(),
        }
        self.core.panels.develop_tab = tab;
        self.save_panels();
    }
    fn save_panels(&mut self) {
        if let Err(e) = self.save_session() {
            self.core
                .messages
                .warn(format!("Panel layout not saved: {e:#}"));
        }
    }
    /// Tab, Shift+Tab, F6–F8 and Shift+F8 (Develop's tab panel), and L for
    /// Lights Out, unless a field or control has the keyboard
    /// focus (Tab then moves it on) or a menu is open. Run before any panel is
    /// drawn, so the Tab taken here does not also focus the first slider.
    pub(in crate::app) fn panel_keys(&mut self, ctx: &egui::Context) {
        if ctx.memory(|m| m.focused().is_some()) || egui::Popup::is_any_open(ctx) {
            return;
        }
        // Shift+Tab before Tab and Shift+F8 before F8: the plain patterns also
        // match with Shift held.
        use crate::app::shell::commands::registry::bindings as b;
        let change = self
            .keys(ctx)
            .take_any(&[
                &b::PANELS_ALL,
                &b::PANELS_SIDES,
                &b::PANELS_PRESETS,
                &b::PANELS_LEFT,
                &b::PANELS_RIGHT,
                &b::PANELS_FILMSTRIP,
            ])
            .map(|(i, _)| {
                [
                    PanelChange::All,
                    PanelChange::Sides,
                    PanelChange::Toggle(WorkspacePanel::Presets),
                    PanelChange::Toggle(WorkspacePanel::Left),
                    PanelChange::Toggle(WorkspacePanel::Right),
                    PanelChange::Toggle(WorkspacePanel::Filmstrip),
                ][i]
            });
        if let Some(change) = change {
            ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
            self.request_panels(change);
        }
        if self.keys(ctx).take(&b::LIGHTS_OUT).is_some() {
            self.core.lights = self.core.lights.next();
        }
    }
}

impl Editor {
    /// The workspace bar's button that hides or shows `panel`: the panel's
    /// icon while it shows, its "open" icon while hidden.
    pub(in crate::app) fn panel_toggle(&mut self, ui: &mut egui::Ui, panel: WorkspacePanel) {
        use crate::app::ui::icons::Icon;
        let shown = self.panel_shown(panel);
        let (icon, name, key) = match (panel, shown) {
            (WorkspacePanel::Left, true) => (Icon::PanelLeft, "the left panel", " · F7"),
            (WorkspacePanel::Left, false) => (Icon::PanelLeftOpen, "the left panel", " · F7"),
            (WorkspacePanel::Right, true) => (Icon::PanelRight, "the right panel", " · F8"),
            (WorkspacePanel::Right, false) => (Icon::PanelRightOpen, "the right panel", " · F8"),
            (WorkspacePanel::Filmstrip, true) => (Icon::PanelBottom, "the filmstrip", " · F6"),
            (WorkspacePanel::Filmstrip, false) => (Icon::PanelBottomOpen, "the filmstrip", " · F6"),
            (WorkspacePanel::Presets, true) => (Icon::PanelRight, "Presets, Looks and History", ""),
            (WorkspacePanel::Presets, false) => {
                (Icon::PanelRightOpen, "Presets, Looks and History", "")
            }
            (WorkspacePanel::Adjustments, true) => (Icon::PanelRight, "the adjustments", ""),
            (WorkspacePanel::Adjustments, false) => (Icon::PanelRightOpen, "the adjustments", ""),
        };
        let verb = if shown { "Hide" } else { "Show" };
        let palette = crate::app::ui::theme::palette(ui.ctx());
        let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(26.), egui::Sense::hover());
        let response = ui.interact(rect, toggle_id(panel), egui::Sense::click());
        if response.hovered() {
            ui.painter()
                .rect_filled(rect, radius::CONTROL, palette.tone(Tone::RAISED));
        }
        let color = palette.tone(if response.hovered() {
            Tone::STRONG
        } else {
            Tone::SECONDARY
        });
        crate::app::ui::icons::paint_at(ui.painter(), icon, rect.center(), 15., color);
        if response
            .on_hover_text(format!("{verb} {name}{key}"))
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            self.change_panels(PanelChange::Toggle(panel));
        }
    }
}
/// The side panels the user resizes by dragging their inner edge, by id.
const RESIZABLE: [&str; 4] = ["library-sidebar", "library-info", "presets", "adjustments"];
/// Shows the resize cursor over a side panel's edge, or while it is dragged.
/// The edge's grab area reaches over the Library's grid, whose cells are
/// drawn after the panel and so take the hover: egui then never shows its
/// cursor, though a drag there still resizes the panel.
pub(in crate::app) fn keep_resize_cursor(ctx: &egui::Context) {
    let dragged = ctx.dragged_id();
    let on_edge = RESIZABLE.iter().any(|panel| {
        ctx.read_response(egui::Id::new(*panel).with("__resize"))
            .is_some_and(|edge| {
                edge.dragged()
                    || (edge.contains_pointer() && dragged.is_none_or(|id| id == edge.id))
            })
    });
    if on_edge {
        ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
}
/// The workspace bar's toggle for `panel`, by a fixed id.
pub(in crate::app) fn toggle_id(panel: WorkspacePanel) -> egui::Id {
    egui::Id::new(("panel-toggle", panel as u8))
}

#[cfg(test)]
#[path = "panels_editor_tests.rs"]
mod editor_tests;
