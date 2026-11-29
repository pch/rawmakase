use crate::app::Editor;
use crate::app::develop::before_after::{Compare, Transfer};
use crate::app::shell::dialogs::FileDialog;
use crate::app::ui::design::{Tone, size, space, text};
use crate::app::ui::icons::Icon;
use crate::app::ui::theme;
use crate::app::ui::widgets::{menu_item, menu_separator, toolbar_action, toolbar_divider};
use crate::model::recipe::Recipe;
use eframe::egui::{self, Stroke, Vec2};

impl Editor {
    pub(in crate::app) fn toolbar(&mut self, ui: &mut egui::Ui) {
        let ui_language = crate::app::ui::i18n::language(ui.ctx());

        let palette = theme::palette(ui.ctx());
        let ctx = ui.ctx().clone();
        // The buttons follow the shared log, which also holds Library changes.
        self.sync_undo();
        let (can_undo, can_redo) = (self.can_undo(), self.can_redo());
        // Under the photo, as the Library's view bar is, with no rule. The
        // frame's own room above the buttons adds to the photo's margin.
        egui::Panel::bottom("toolbar")
            .frame(photo_toolbar_frame(&palette))
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.spacing_mut().button_padding = Vec2::new(space::L, space::M);
                ui.spacing_mut().interact_size.y = size::TOOL;
                ui.spacing_mut().item_spacing.x = space::M;
                ui.visuals_mut().button_frame = true;
                ui.visuals_mut().widgets.inactive.bg_fill = palette.tone(Tone::FIELD);
                ui.visuals_mut().widgets.inactive.weak_bg_fill = palette.tone(Tone::FIELD);
                ui.visuals_mut().widgets.inactive.bg_stroke =
                    Stroke::new(1., palette.tone(Tone::OUTLINE));
                ui.visuals_mut().widgets.hovered.bg_fill = palette.tone(Tone::OUTLINE);
                ui.visuals_mut().widgets.hovered.weak_bg_fill = palette.tone(Tone::OUTLINE);
                ui.horizontal(|ui| {
                    let gap = ui.spacing().item_spacing.x;
                    let before_only = self.view.compare == Compare::BeforeOnly;
                    // Short of room, Before is its icon: the zoom slider keeps its
                    // width on the right.
                    let (label, width) = if ui.available_width() >= NARROW_TOOLBAR {
                        ("Before", 70.)
                    } else {
                        ("", 32.)
                    };
                    // Undo, Redo, the divider, Before, Before/After, Reference and
                    // Clipping, in that order, as many as the right side leaves room
                    // for at its least; the rest are in the photo's menu.
                    let shown = shown_buttons(
                        [
                            32.,
                            32.,
                            12.,
                            width,
                            104.,
                            self.reference_controls_width(gap),
                            78.,
                        ],
                        ui.available_width() - RIGHT_LEAST,
                        gap,
                    );
                    if shown > 0
                        && toolbar_action(ui, "", 32., false, can_undo, 1)
                            .on_hover_text(ui_language.text("Undo · Ctrl+Z"))
                            .clicked()
                    {
                        self.undo();
                    }
                    if shown > 1
                        && toolbar_action(ui, "", 32., false, can_redo, 2)
                            .on_hover_text(ui_language.text("Redo · Ctrl+Shift+Z"))
                            .clicked()
                    {
                        self.redo();
                    }
                    if shown > 3 {
                        toolbar_divider(ui);
                    }
                    if shown > 3
                        && toolbar_action(ui, label, width, before_only, true, 3)
                            .on_hover_text(ui_language.text("Show Before · Backslash"))
                            .clicked()
                    {
                        let view = self.view.compare.toggled(Compare::BeforeOnly);
                        self.set_compare(view);
                    }
                    if shown > 4 {
                        self.before_after_menu(ui);
                    }
                    if shown > 5 {
                        self.reference_controls(ui);
                    }
                    if shown > 6
                        && toolbar_action(
                            ui,
                            "Clipping",
                            78.,
                            self.view.clipping.both_on(),
                            true,
                            0,
                        )
                        .on_hover_text(ui_language.text("Show clipped shadows and highlights · J"))
                        .clicked()
                    {
                        self.view.clipping.toggle_both();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // The photo's menu: its settings, presets and export.
                        // The slider never shrinks out of use: room for it comes first
                        // from the menu, which narrows to its icon.
                        let wide_menu = ui.available_width()
                            >= PHOTO_MENU_WIDTH
                                + ZOOM_SLIDER.0
                                + crate::app::view::magnifier::CONTROLS_NARROW_WIDTH
                                + space::L * 2.
                                + space::M * 3.;
                        let settings = photo_menu_button(ui, wide_menu);
                        egui::Popup::menu(&settings).show(|ui| {
                            crate::app::ui::widgets::menu_width(ui, 270.);
                            ui.spacing_mut().item_spacing.y = 0.;
                            if shown < 7 {
                                self.hidden_toolbar_items(ui, shown, can_undo, can_redo);
                                menu_separator(ui);
                            }
                            let (cmd, shift) = if cfg!(target_os = "macos") {
                                ("⌘ ", "Shift ")
                            } else {
                                ("Ctrl+", "Shift+")
                            };
                            let copy = format!("{cmd}{shift}C");
                            let paste = format!("{cmd}{shift}V");
                            if menu_item(ui, ui_language.text("Copy Settings…"), &copy, true, false)
                            {
                                self.open_copy_dialog(
                                    crate::app::develop::settings_transfer::Transfer::Copy,
                                );
                                ui.close();
                            }
                            if menu_item(
                                ui,
                                ui_language.text("Paste Settings"),
                                &paste,
                                self.clipboard.is_some(),
                                false,
                            ) {
                                self.paste_settings();
                                ui.close();
                            }
                            let previous = format!(
                                "{cmd}{}V",
                                if cfg!(target_os = "macos") {
                                    "⌥ "
                                } else {
                                    "Alt+"
                                }
                            );
                            if menu_item(
                                ui,
                                ui_language.text("Paste Settings from Previous"),
                                &previous,
                                self.previous_settings.is_some(),
                                false,
                            ) {
                                self.paste_previous();
                                ui.close();
                            }
                            let sync = format!("{cmd}{shift}S");
                            let targets = self.sync_targets().len();
                            if menu_item(
                                ui,
                                ui_language.text("Sync Settings…"),
                                &sync,
                                targets > 0 && !self.activity.is_busy(),
                                false,
                            ) {
                                self.open_copy_dialog(
                                    crate::app::develop::settings_transfer::Transfer::Sync,
                                );
                                ui.close();
                            }
                            let auto_sync = format!(
                                "{cmd}{shift}{}A",
                                if cfg!(target_os = "macos") {
                                    "⌥ "
                                } else {
                                    "Alt+"
                                }
                            );
                            if menu_item(
                                ui,
                                ui_language.text("Auto Sync"),
                                &auto_sync,
                                true,
                                self.session.auto_sync,
                            ) {
                                self.toggle_auto_sync();
                                ui.close();
                            }
                            // Lightroom's Match Total Exposures, for the photos selected
                            // with this one, from their aperture, shutter speed and ISO.
                            let matchable = targets > 0
                                && !self.activity.is_busy()
                                && self
                                    .document
                                    .metadata
                                    .as_ref()
                                    .and_then(crate::app::library::sync::capture_stops)
                                    .is_some();
                            let match_keys = format!(
                                "{cmd}{shift}{}M",
                                if cfg!(target_os = "macos") {
                                    "⌥ "
                                } else {
                                    "Alt+"
                                }
                            );
                            if menu_item(
                                ui,
                                ui_language.text("Match Total Exposures"),
                                &match_keys,
                                matchable,
                                false,
                            ) {
                                self.start_sync(
                                    crate::app::library::sync::BatchChange::MatchTotalExposures,
                                );
                                ui.close();
                            }
                            let reset = format!("{cmd}{shift}R");
                            if menu_item(
                                ui,
                                ui_language.text("Reset All Settings"),
                                &reset,
                                true,
                                false,
                            ) {
                                self.reset_settings();
                                ui.close();
                            }
                            let thumbnail = self.view.compare == Compare::CameraThumbnail;
                            if menu_item(
                                ui,
                                ui_language.text("Camera Thumbnail"),
                                "Shift+\\",
                                true,
                                thumbnail,
                            ) {
                                self.toggle_camera_thumbnail();
                                ui.close();
                            }
                            menu_separator(ui);
                            let new_preset = format!("{cmd}{shift}N");
                            if menu_item(
                                ui,
                                ui_language.text("New Develop Preset…"),
                                &new_preset,
                                true,
                                false,
                            ) {
                                self.open_copy_dialog(
                                    crate::app::develop::settings_transfer::Transfer::NewPreset,
                                );
                                ui.close();
                            }
                            if menu_item(ui, ui_language.text("Save Preset File…"), "", true, false)
                            {
                                self.dialog(FileDialog::SavePreset, &ctx);
                                ui.close();
                            }
                            if menu_item(ui, ui_language.text("Load Preset File…"), "", true, false)
                            {
                                self.dialog(FileDialog::LoadPreset, &ctx);
                                ui.close();
                            }
                            menu_separator(ui);
                            // The photo open here, its file gone from where
                            // the catalog has it.
                            let offline = self.document.catalog_photo.filter(|_| {
                                self.document.path.as_ref().is_some_and(|p| !p.exists())
                            });
                            if menu_item(
                                ui,
                                ui_language.text("Find on Disk…"),
                                "",
                                offline.is_some(),
                                false,
                            ) && let Some(photo) = offline
                            {
                                self.choose_file_on_disk(photo, &ctx);
                                ui.close();
                            }
                            menu_separator(ui);
                            let (export, previous) = crate::app::library::EXPORT_SHORTCUTS;
                            let photo = self.document.full().is_some();
                            use crate::app::library::PhotoAction;
                            let names = self.edit_in.names();
                            match crate::app::library::edit_in_submenu(ui, photo, &names) {
                                Some(PhotoAction::EditIn(which)) => {
                                    self.edit_in_chosen(which);
                                    ui.close();
                                }
                                Some(PhotoAction::ConfigureEditors) => {
                                    self.open_preferences(
                                        crate::app::preferences::Tab::ExternalEditing,
                                    );
                                    ui.close();
                                }
                                _ => {}
                            }
                            if menu_item(ui, ui_language.text("Export…"), export, photo, false) {
                                self.open_export_dialog();
                                ui.close();
                            }
                            if menu_item(
                                ui,
                                ui_language.text("Export with Previous"),
                                previous,
                                photo,
                                false,
                            ) {
                                self.export_with_previous();
                                ui.close();
                            }
                            menu_separator(ui);
                            let prefs = if cfg!(target_os = "macos") {
                                "⌘ ,"
                            } else {
                                "Ctrl+,"
                            };
                            // Profiles, display and engine choices apply to every photo.
                            if menu_item(ui, ui_language.text("Preferences…"), prefs, true, false)
                            {
                                self.open_preferences(crate::app::preferences::Tab::General);
                                ui.close();
                            }
                        });
                        toolbar_divider(ui);
                        self.zoom_controls(ui, 32.);
                        if self.document.loading() || self.preview.task.is_running() {
                            ui.add_space(space::L);
                            crate::app::ui::widgets::spinner(ui, 14.);
                        }
                    });
                });
            });
    }
    /// Viewing, at the right of a photo's toolbar (Develop's, the Library Loupe's),
    /// laid out right to left: the zoom slider, always there as neither has a
    /// Navigator, and the magnifier. When room runs short the slider narrows to its
    /// least width, then the magnifier's menu shows a chevron without the level.
    /// `height` is the toolbar's buttons'.
    pub(in crate::app) fn zoom_controls(&mut self, ui: &mut egui::Ui, height: f32) {
        let room = ui.available_width() - space::L * 2. - space::M * 2.;
        let full = crate::app::view::magnifier::CONTROLS_WIDTH;
        let (magnifier, width) = if room >= ZOOM_SLIDER.0 + full {
            (full, (room - full).min(ZOOM_SLIDER.1))
        } else {
            (
                crate::app::view::magnifier::CONTROLS_NARROW_WIDTH,
                ZOOM_SLIDER.0,
            )
        };
        // Until the next photo's size is read, the knob stays where it was.
        let fit = self.fit_level().or(self.view.last_fit);
        self.view.last_fit = fit;
        let slider = ui.allocate_ui(Vec2::new(width, height), |ui| {
            crate::app::view::navigator::zoom_slider(ui, self.view.zoom, fit, width, height)
        });
        if let Some(choice) = slider.inner {
            match choice {
                crate::app::view::navigator::ZoomChoice::Moved(level) => {
                    self.set_zoom_transient(level, fit);
                    self.view.zoom_key = (self.view.zoom.on, self.view.zoom.level);
                    self.view.zoom_anim = None;
                }
                crate::app::view::navigator::ZoomChoice::Picked(level) => {
                    self.set_zoom(level);
                }
            }
        }
        self.magnifier_controls(
            ui,
            magnifier == crate::app::view::magnifier::CONTROLS_WIDTH,
            height,
        );
    }
    /// Reference View's button, and while it shows, its layout and lock, as in
    /// Lightroom's toolbar.
    fn reference_controls(&mut self, ui: &mut egui::Ui) {
        let ui_language = crate::app::ui::i18n::language(ui.ctx());

        let shown = self.reference_view();
        if toolbar_action(ui, "Reference", REFERENCE_WIDTH, shown, true, 0)
            .on_hover_text(ui_language.text("Reference View · Shift+R"))
            .clicked()
        {
            self.toggle_reference_view();
        }
        if !shown {
            return;
        }
        for (layout, label, width) in REFERENCE_LAYOUTS {
            let chosen = self.view.compare == Compare::Reference(layout);
            if toolbar_action(ui, label, width, chosen, true, 0).clicked() {
                self.set_reference_layout(layout);
            }
        }
        let locked = self.reference.locked;
        if toolbar_action(
            ui,
            "Lock",
            LOCK_WIDTH,
            locked,
            self.reference.photo.is_some(),
            0,
        )
        .on_hover_text(ui_language.text(if locked {
            "The reference photo stays when you leave Develop"
        } else {
            "Keep the reference photo when you leave Develop"
        }))
        .clicked()
        {
            self.reference.locked = !locked;
        }
    }
    /// Lightroom's Before/After menu: the views, with their keys, and copying or
    /// swapping settings between the two sides.
    fn before_after_menu(&mut self, ui: &mut egui::Ui) {
        let ui_language = crate::app::ui::i18n::language(ui.ctx());

        let two_up = self.view.compare.two_up() && self.view.compare.shows_before();
        let button = toolbar_action(ui, "Before / After", 104., two_up, true, 0)
            .on_hover_text(ui_language.text("Before/After views · Y, Option+Y, Shift+Y"));
        egui::Popup::menu(&button).show(|ui| {
            crate::app::ui::widgets::menu_width(ui, 300.);
            ui.spacing_mut().item_spacing.y = 0.;
            self.before_after_items(ui);
        });
    }
    /// The Before/After menu's items: the views, and copying or swapping settings.
    fn before_after_items(&mut self, ui: &mut egui::Ui) {
        let ui_language = crate::app::ui::i18n::language(ui.ctx());

        let mac = cfg!(target_os = "macos");
        let alt = if mac { "⌥ " } else { "Alt+" };
        let transfer = if mac { "⌥⇧⌘ " } else { "Ctrl+Alt+Shift+" };
        for (view, name) in crate::app::develop::before_after::VIEWS {
            let keys = match view {
                Compare::BeforeOnly => "\\".to_string(),
                Compare::SideBySide(crate::app::develop::before_after::Axis::LeftRight) => {
                    "Y".into()
                }
                Compare::SideBySide(_) => format!("{alt}Y"),
                Compare::Split(crate::app::develop::before_after::Axis::LeftRight) => {
                    "Shift+Y".into()
                }
                _ => String::new(),
            };
            if menu_item(ui, name, &keys, true, self.view.compare == view) {
                let view = self.view.compare.toggled(view);
                self.set_compare(view);
                ui.close();
            }
        }
        menu_separator(ui);
        for (transfer_kind, name, key) in [
            (
                Transfer::BeforeToAfter,
                "Copy Before's Settings to After",
                "→",
            ),
            (
                Transfer::AfterToBefore,
                "Copy After's Settings to Before",
                "←",
            ),
            (Transfer::Swap, "Swap Before and After Settings", "↑"),
        ] {
            let keys = format!("{transfer}{key}");
            if menu_item(
                ui,
                ui_language.text(name),
                &keys,
                self.document.full().is_some(),
                false,
            ) {
                self.transfer(transfer_kind);
                ui.close();
            }
        }
    }
    /// The width [`Self::reference_controls`] takes, its layouts and lock with it
    /// while Reference View shows.
    fn reference_controls_width(&self, gap: f32) -> f32 {
        if self.reference_view() {
            REFERENCE_LAYOUTS
                .iter()
                .map(|(_, _, width)| width + gap)
                .sum::<f32>()
                + REFERENCE_WIDTH
                + LOCK_WIDTH
                + gap
        } else {
            REFERENCE_WIDTH
        }
    }
    /// The toolbar's buttons from the `shown`th on (Undo, Redo, the divider,
    /// Before, Before/After, Reference, Clipping), which found no room, as the
    /// photo menu's first items. Before/After's items have Before alone.
    fn hidden_toolbar_items(
        &mut self,
        ui: &mut egui::Ui,
        shown: usize,
        can_undo: bool,
        can_redo: bool,
    ) {
        let ui_language = crate::app::ui::i18n::language(ui.ctx());

        let (cmd, shift) = if cfg!(target_os = "macos") {
            ("⌘ ", "Shift ")
        } else {
            ("Ctrl+", "Shift+")
        };
        if shown < 1
            && menu_item(
                ui,
                ui_language.text("Undo"),
                &format!("{cmd}Z"),
                can_undo,
                false,
            )
        {
            self.undo();
            ui.close();
        }
        if shown < 2
            && menu_item(
                ui,
                ui_language.text("Redo"),
                &format!("{cmd}{shift}Z"),
                can_redo,
                false,
            )
        {
            self.redo();
            ui.close();
        }
        if shown < 2 {
            menu_separator(ui);
        }
        if shown <= 4 {
            crate::app::ui::widgets::submenu(ui, ui_language.text("Before / After"), true, |ui| {
                crate::app::ui::widgets::menu_width(ui, 300.);
                ui.spacing_mut().item_spacing.y = 0.;
                self.before_after_items(ui);
            });
        }
        if shown <= 5 {
            crate::app::ui::widgets::submenu(ui, ui_language.text("Reference"), true, |ui| {
                crate::app::ui::widgets::menu_width(ui, 220.);
                ui.spacing_mut().item_spacing.y = 0.;
                let reference = self.reference_view();
                if menu_item(
                    ui,
                    ui_language.text("Reference View"),
                    "Shift+R",
                    true,
                    reference,
                ) {
                    self.toggle_reference_view();
                    ui.close();
                }
                for (layout, label, _) in REFERENCE_LAYOUTS {
                    let chosen = self.view.compare == Compare::Reference(layout);
                    if menu_item(ui, label, "", reference, chosen) {
                        self.set_reference_layout(layout);
                        ui.close();
                    }
                }
                let locked = self.reference.locked;
                let photo = reference && self.reference.photo.is_some();
                if menu_item(ui, ui_language.text("Lock"), "", photo, locked) {
                    self.reference.locked = !locked;
                    ui.close();
                }
            });
        }
        let clipping = self.view.clipping.both_on();
        if menu_item(ui, ui_language.text("Show Clipping"), "J", true, clipping) {
            self.view.clipping.toggle_both();
            ui.close();
        }
    }
    /// Back to the raw defaults, like Lightroom's Reset.
    pub(in crate::app) fn reset_settings(&mut self) {
        let step = crate::app::history::Step::new("Reset Settings", "");
        let Some(defaults) = self.photo_defaults() else {
            self.document.edit.replace_as_step(Recipe::default(), step);
            return;
        };
        if let Some(note) = defaults.note {
            self.messages.note(note);
        }
        self.document.edit.replace_as_step(defaults.recipe, step);
    }
}

/// The frame of a photo view's toolbar, Develop's and the Library Loupe's, on
/// the theme's photo backdrop with no rule. It keeps the theme's color under
/// any backdrop the photo has, so its buttons get as much room above them as
/// below, clear of the backdrop's edge.
pub(in crate::app) fn photo_toolbar_frame(palette: &theme::Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(palette.photo_backdrop())
        .inner_margin(egui::Margin {
            left: crate::app::shell::workspace::PHOTO_MARGIN as i8,
            right: crate::app::shell::workspace::PHOTO_MARGIN as i8,
            top: space::L as i8,
            bottom: space::L as i8,
        })
}

/// Narrower than this, the toolbar's Before button shows its icon alone.
const NARROW_TOOLBAR: f32 = 1000.;
/// The zoom slider's least and greatest widths in the toolbar.
const ZOOM_SLIDER: (f32, f32) = (192., 236.);
const PHOTO_MENU_WIDTH: f32 = 82.;
/// Reference View's button, its layouts' buttons and its lock's, which the
/// toolbar and the photo menu share.
const REFERENCE_WIDTH: f32 = 84.;
const REFERENCE_LAYOUTS: [(crate::app::develop::before_after::Axis, &str, f32); 2] = [
    (
        crate::app::develop::before_after::Axis::LeftRight,
        "Left / Right",
        92.,
    ),
    (
        crate::app::develop::before_after::Axis::TopBottom,
        "Top / Bottom",
        98.,
    ),
];
const LOCK_WIDTH: f32 = 54.;
/// The least the toolbar's right side takes: the photo menu as its icon, the
/// divider, the zoom slider at its least and the magnifier without its level,
/// with the room [`Editor::zoom_controls`] keeps around them.
const RIGHT_LEAST: f32 = 32.
    + 12.
    + ZOOM_SLIDER.0
    + crate::app::view::magnifier::CONTROLS_NARROW_WIDTH
    + space::L * 2.
    + space::M * 2.;

/// How many of the buttons of `widths`, in order, fit in `room` with `gap`
/// after each.
fn shown_buttons<const N: usize>(widths: [f32; N], room: f32, gap: f32) -> usize {
    let mut left = room;
    widths
        .iter()
        .take_while(|w| {
            left -= *w + gap;
            left >= 0.
        })
        .count()
}

/// The photo's menu button: "Photo" and a chevron, or `…` alone when not `wide`.
fn photo_menu_button(ui: &mut egui::Ui, wide: bool) -> egui::Response {
    let ui_language = crate::app::ui::i18n::language(ui.ctx());

    let palette = theme::palette(ui.ctx());
    let width = if wide { PHOTO_MENU_WIDTH } else { 32. };
    let response = toolbar_action(ui, "", width, false, true, 0).on_hover_text(
        ui_language.text("Photo: copy, paste and sync settings, presets and export"),
    );
    let color = palette.tone(if response.hovered() {
        Tone::STRONG
    } else {
        Tone::LABEL
    });
    let rect = response.rect;
    if !wide {
        crate::app::ui::icons::paint_at(ui.painter(), Icon::More, rect.center(), 15., color);
        return response;
    }
    ui.painter().text(
        rect.left_center() + Vec2::new(14., 0.),
        egui::Align2::LEFT_CENTER,
        ui_language.text("Photo"),
        egui::FontId::proportional(text::LABEL),
        color,
    );
    crate::app::ui::icons::paint_at(
        ui.painter(),
        Icon::ChevronDown,
        rect.right_center() - Vec2::new(16., 0.),
        11.,
        color,
    );
    response
}

#[cfg(test)]
mod overflow_tests {
    use super::shown_buttons;

    #[test]
    fn the_buttons_that_fit_show_in_order() {
        let widths = [32., 104., 84., 78.];
        // 32 + 104 + 84 + 78 and a gap of 8 after each.
        assert_eq!(shown_buttons(widths, 330., 8.), 4);
        assert_eq!(shown_buttons(widths, 329., 8.), 3);
        assert_eq!(shown_buttons(widths, 40. + 112., 8.), 2);
        assert_eq!(shown_buttons(widths, 39., 8.), 0);
        assert_eq!(shown_buttons(widths, -50., 8.), 0);
    }
}
