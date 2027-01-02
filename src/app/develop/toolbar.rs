use crate::app::Editor;
use crate::app::develop::before_after::Compare;
use crate::app::shell::dialogs::FileDialog;
use crate::app::ui::design::{Tone, size, space, text};
use crate::app::ui::icons::Icon;
use crate::app::ui::theme;
use crate::app::ui::widgets::{menu_item, menu_separator, toolbar_action, toolbar_divider};
use crate::model::recipe::Recipe;
use eframe::egui::{self, Stroke, Vec2};

impl Editor {
    pub(in crate::app) fn toolbar(&mut self, ui: &mut egui::Ui) {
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
                toolbar_style(ui, &palette);
                ui.horizontal(|ui| {
                    let gap = ui.spacing().item_spacing.x;
                    // Before always shows; short of room, as its icon. The
                    // zoom slider keeps its width on the right.
                    let labelled = ui.available_width() >= NARROW_TOOLBAR;
                    // Before's drop-down, Undo and Redo with their divider,
                    // and Clipping, in that order, as many as the room Before
                    // and the right side leave at their least; the rest are in
                    // the photo's menu. Each is as wide in every view, so
                    // showing Before or the reference never moves a button.
                    let before = crate::app::develop::view_controls::before_controls_width;
                    let shown = shown_buttons(
                        [
                            before(labelled, true) - before(labelled, false),
                            32. + gap + 32. + gap + 12.,
                            78.,
                        ],
                        ui.available_width() - RIGHT_LEAST - before(labelled, false) - gap,
                        gap,
                    );
                    let hidden = Hidden {
                        arrangements: shown < 1,
                        undo: shown < 2,
                        clipping: shown < 3,
                    };
                    if !hidden.undo
                        && toolbar_action(ui, "", 32., false, can_undo, 1)
                            .on_hover_text("Undo · Ctrl+Z")
                            .clicked()
                    {
                        self.undo();
                    }
                    if !hidden.undo
                        && toolbar_action(ui, "", 32., false, can_redo, 2)
                            .on_hover_text("Redo · Ctrl+Shift+Z")
                            .clicked()
                    {
                        self.redo();
                    }
                    if !hidden.undo {
                        toolbar_divider(ui);
                    }
                    self.before_controls(ui, labelled, !hidden.arrangements);
                    if !hidden.clipping
                        && toolbar_action(
                            ui,
                            "Clipping",
                            78.,
                            self.view.clipping.both_on(),
                            true,
                            0,
                        )
                        .on_hover_text("Show clipped shadows and highlights · J")
                        .clicked()
                    {
                        self.view.toggle_clipping_both();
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
                            if hidden.clipping {
                                self.hidden_toolbar_items(ui, hidden, can_undo, can_redo);
                                menu_separator(ui);
                            }
                            let (cmd, shift) = if cfg!(target_os = "macos") {
                                ("⌘ ", "Shift ")
                            } else {
                                ("Ctrl+", "Shift+")
                            };
                            let copy = format!("{cmd}{shift}C");
                            let paste = format!("{cmd}{shift}V");
                            if menu_item(ui, "Copy Settings…", &copy, true, false) {
                                self.open_copy_dialog(
                                    crate::app::develop::settings_transfer::Transfer::Copy,
                                );
                                ui.close();
                            }
                            if menu_item(
                                ui,
                                "Paste Settings",
                                &paste,
                                self.core.clipboard.is_some(),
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
                                "Paste Settings from Previous",
                                &previous,
                                self.core.previous_settings.is_some(),
                                false,
                            ) {
                                self.paste_previous();
                                ui.close();
                            }
                            let sync = format!("{cmd}{shift}S");
                            let targets = self.sync_targets().len();
                            if menu_item(ui, "Sync Scope…", &sync, true, false) {
                                self.open_sync_scope();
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
                                "Auto Sync",
                                &auto_sync,
                                true,
                                self.core.session.auto_sync,
                            ) {
                                self.toggle_auto_sync();
                                ui.close();
                            }
                            // Lightroom's Match Total Exposures, for the photos selected
                            // with this one, from their aperture, shutter speed and ISO.
                            let matchable = targets > 0
                                && !self.core.activity.is_busy()
                                && self
                                    .core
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
                            if menu_item(ui, "Match Total Exposures", &match_keys, matchable, false)
                            {
                                self.start_sync(
                                    crate::app::library::sync::BatchChange::MatchTotalExposures,
                                );
                                ui.close();
                            }
                            let marker_enabled =
                                self.batch_target_count() > 0 && !self.core.activity.is_busy();
                            if menu_item(
                                ui,
                                "Apply Camera Aspect Marker",
                                "",
                                marker_enabled,
                                false,
                            ) {
                                self.start_batch(
                                    crate::app::library::sync::BatchChange::ApplyAspectMarker,
                                );
                                ui.close();
                            }
                            let reset = format!("{cmd}{shift}R");
                            if menu_item(ui, "Reset All Settings", &reset, true, false) {
                                self.reset_settings();
                                ui.close();
                            }
                            let reference = self.reference_view();
                            if menu_item(ui, "Reference View", "Shift+R", true, reference) {
                                self.toggle_reference_view();
                                ui.close();
                            }
                            let thumbnail = self.view.compare == Compare::CameraThumbnail;
                            if menu_item(ui, "Camera Thumbnail", "Shift+\\", true, thumbnail) {
                                self.toggle_camera_thumbnail();
                                ui.close();
                            }
                            let keys = format!("{shift}K");
                            if menu_item(ui, "Slider Keys", &keys, true, self.view.slider_keys.on) {
                                self.toggle_slider_keys();
                                ui.close();
                            }
                            self.transfer_items(ui);
                            menu_separator(ui);
                            let new_preset = format!("{cmd}{shift}N");
                            if menu_item(ui, "New Develop Preset…", &new_preset, true, false) {
                                self.open_copy_dialog(
                                    crate::app::develop::settings_transfer::Transfer::NewPreset,
                                );
                                ui.close();
                            }
                            if menu_item(ui, "Save Preset File…", "", true, false) {
                                self.dialog(FileDialog::SavePreset, &ctx);
                                ui.close();
                            }
                            if menu_item(ui, "Load Preset File…", "", true, false) {
                                self.dialog(FileDialog::LoadPreset, &ctx);
                                ui.close();
                            }
                            menu_separator(ui);
                            // The photo open here, its file gone from where
                            // the catalog has it.
                            let offline = self.core.document.catalog_photo.filter(|_| {
                                self.core
                                    .document
                                    .path
                                    .as_ref()
                                    .is_some_and(|p| !p.exists())
                            });
                            if menu_item(ui, "Find on Disk…", "", offline.is_some(), false)
                                && let Some(photo) = offline
                            {
                                self.choose_file_on_disk(photo, &ctx);
                                ui.close();
                            }
                            menu_separator(ui);
                            let (export, previous) = crate::app::library::EXPORT_SHORTCUTS;
                            let photo = self.core.document.full().is_some();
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
                            if menu_item(ui, "Export…", export, photo, false) {
                                self.open_export_dialog();
                                ui.close();
                            }
                            if menu_item(ui, "Export with Previous", previous, photo, false) {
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
                            if menu_item(ui, "Preferences…", prefs, true, false) {
                                self.open_preferences(crate::app::preferences::Tab::General);
                                ui.close();
                            }
                        });
                        toolbar_divider(ui);
                        self.zoom_controls(ui, 32.);
                        if self.core.document.loading() || self.preview.task.is_running() {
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
                crate::app::view::navigator::ZoomChoice::Refit(level) => {
                    self.view.zoom.fit_keeping(level);
                    self.set_zoom(0.);
                }
            }
        }
        self.magnifier_controls(
            ui,
            magnifier == crate::app::view::magnifier::CONTROLS_WIDTH,
            height,
        );
    }
    /// The toolbar's buttons that found no room, as the photo menu's first
    /// items.
    fn hidden_toolbar_items(
        &mut self,
        ui: &mut egui::Ui,
        hidden: Hidden,
        can_undo: bool,
        can_redo: bool,
    ) {
        let (cmd, shift) = if cfg!(target_os = "macos") {
            ("⌘ ", "Shift ")
        } else {
            ("Ctrl+", "Shift+")
        };
        if hidden.undo {
            if menu_item(ui, "Undo", &format!("{cmd}Z"), can_undo, false) {
                self.undo();
                ui.close();
            }
            if menu_item(ui, "Redo", &format!("{cmd}{shift}Z"), can_redo, false) {
                self.redo();
                ui.close();
            }
            menu_separator(ui);
        }
        if hidden.arrangements {
            self.arrangement_items(ui);
        }
        let clipping = self.view.clipping.both_on();
        if menu_item(ui, "Show Clipping", "J", true, clipping) {
            self.view.toggle_clipping_both();
            ui.close();
        }
    }
    /// Back to the raw defaults, like Lightroom's Reset.
    pub(in crate::app) fn reset_settings(&mut self) {
        let step = crate::app::history::Step::new("Reset Settings", "");
        let Some(defaults) = self.photo_defaults() else {
            self.replace_edit(Recipe::default(), Some(step));
            return;
        };
        if let Some(note) = defaults.note {
            self.core.messages.note(note);
        }
        self.replace_edit(defaults.recipe, Some(step));
    }
}

/// The toolbar's buttons: framed, a tool's height, spaced as its own, for
/// Develop's toolbar and the Reference panel's header.
pub(in crate::app) fn toolbar_style(ui: &mut egui::Ui, palette: &theme::Palette) {
    ui.spacing_mut().button_padding = Vec2::new(space::L, space::M);
    ui.spacing_mut().interact_size.y = size::TOOL;
    ui.spacing_mut().item_spacing.x = space::M;
    ui.visuals_mut().button_frame = true;
    ui.visuals_mut().widgets.inactive.bg_fill = palette.tone(Tone::FIELD);
    ui.visuals_mut().widgets.inactive.weak_bg_fill = palette.tone(Tone::FIELD);
    ui.visuals_mut().widgets.inactive.bg_stroke = Stroke::new(1., palette.tone(Tone::OUTLINE));
    ui.visuals_mut().widgets.hovered.bg_fill = palette.tone(Tone::OUTLINE);
    ui.visuals_mut().widgets.hovered.weak_bg_fill = palette.tone(Tone::OUTLINE);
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
/// The least the toolbar's right side takes: the photo menu as its icon, the
/// divider, the zoom slider at its least and the magnifier without its level,
/// with the room [`Editor::zoom_controls`] keeps around them.
const RIGHT_LEAST: f32 = 32.
    + 12.
    + ZOOM_SLIDER.0
    + crate::app::view::magnifier::CONTROLS_NARROW_WIDTH
    + space::L * 2.
    + space::M * 2.;

/// Which of the toolbar's buttons found no room, and are in the photo menu.
/// Clipping goes first, then Undo and Redo, then Before's drop-down.
#[derive(Clone, Copy)]
struct Hidden {
    arrangements: bool,
    undo: bool,
    clipping: bool,
}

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
    let palette = theme::palette(ui.ctx());
    let width = if wide { PHOTO_MENU_WIDTH } else { 32. };
    let response = toolbar_action(ui, "", width, false, true, 0)
        .on_hover_text("Photo: copy, paste and sync settings, presets and export");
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
        "Photo",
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

#[cfg(test)]
mod view_tests {
    use crate::app::Editor;
    use crate::app::develop::before_after::{Axis, Compare};
    use crate::app::testing::{centre, press_and_release};
    use eframe::egui::{self, Pos2, Rect, accesskit};

    /// An editor whose toolbar is drawn by [`Toolbar::frame`], `width` wide.
    struct Toolbar {
        ctx: egui::Context,
        editor: Editor,
        width: f32,
        time: f64,
    }
    impl Toolbar {
        fn new(width: f32, compare: Compare) -> Self {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            ctx.all_styles_mut(|s| s.animation_time = 0.);
            let mut editor = Editor::with_context(&ctx, None, Default::default(), None);
            editor.set_compare(compare);
            let mut toolbar = Self {
                ctx,
                editor,
                width,
                time: 0.,
            };
            toolbar.frame(vec![]);
            toolbar
        }
        /// A frame given `events`, a tenth of a second after the last.
        fn frame(&mut self, events: Vec<egui::Event>) -> accesskit::TreeUpdate {
            self.time += 0.1;
            self.editor.egui_views.before_peek = false;
            let mut output = self.ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        Pos2::ZERO,
                        egui::vec2(self.width, 200.),
                    )),
                    time: Some(self.time),
                    events,
                    ..Default::default()
                },
                |ui| self.editor.toolbar(ui),
            );
            // As the window does after the toolbar.
            if !self.editor.egui_views.before_peek {
                self.editor.end_before_peek();
            }
            output.textures_delta.clear();
            output
                .platform_output
                .accesskit_update
                .expect("accessibility is on")
        }
        fn button(&mut self, name: &str) -> Option<accesskit::Node> {
            self.frame(vec![])
                .nodes
                .iter()
                .map(|(_, n)| n)
                .find(|n| n.role() == accesskit::Role::Button && n.label() == Some(name))
                .cloned()
        }
        /// Presses `name`, holds it for `frames` frames, and lets go.
        fn press(&mut self, name: &str, frames: usize) {
            let at = centre(&self.button(name).unwrap_or_else(|| panic!("{name}")));
            let [down, up] = press_and_release(at);
            self.frame(down);
            for _ in 0..frames {
                self.frame(vec![egui::Event::PointerMoved(at)]);
            }
            self.frame(up);
        }
        fn click(&mut self, name: &str) {
            self.press(name, 0);
        }
        /// Opens the arrangement drop-down and chooses `name` in it.
        fn arrange(&mut self, name: &str) {
            self.click("Arrange");
            self.click(name);
        }
    }

    /// Both parts of the magnifier's split button read as buttons: the loupe
    /// and the level drop-down, whose label is painted rather than given.
    #[test]
    fn the_magnifiers_level_reads_as_a_button() {
        let mut t = Toolbar::new(1300., Compare::Off);
        assert!(t.button("Magnifier").is_some());
        assert!(t.button("Magnifier level").is_some());
    }

    /// Short of room, Undo and Redo move to the photo menu before Before's
    /// drop-down does, so a narrow toolbar keeps it.
    #[test]
    fn a_narrow_toolbar_keeps_befores_arrangements() {
        let mut t = Toolbar::new(510., Compare::Split(Axis::LeftRight));
        assert!(t.button("Arrange").is_some());
        let before = t
            .button("Before")
            .expect("Before")
            .bounds()
            .expect("placed");
        assert!(before.x0 < 32., "Undo and Redo went first");
    }

    /// Before is one toggle: clicked again, it goes back to the edit alone, at
    /// any width and from any of its arrangements.
    #[test]
    fn before_toggles_back_to_the_edit_at_any_width() {
        for compare in [Compare::BeforeOnly, Compare::Split(Axis::TopBottom)] {
            for width in [460., 760., 1000., 1400.] {
                let mut t = Toolbar::new(width, compare);
                let before = t.button("Before").expect("Before");
                assert_eq!(
                    before.toggled(),
                    Some(accesskit::Toggled::True),
                    "{compare:?} at {width}"
                );
                t.click("Before");
                assert_eq!(
                    t.editor.view.compare,
                    Compare::Off,
                    "{compare:?} at {width}"
                );
                let before = t.button("Before").expect("Before");
                assert_eq!(
                    before.toggled(),
                    Some(accesskit::Toggled::False),
                    "{compare:?} at {width}"
                );
            }
        }
    }

    /// The toolbar has no Reference button: Reference View's controls are on
    /// its side of the photo, and the photo menu opens it.
    #[test]
    fn the_toolbar_has_no_reference_button() {
        for open in [false, true] {
            let mut t = Toolbar::new(1400., Compare::Off);
            if open {
                t.editor.open_reference_view();
            }
            for name in ["Reference", "After", "Lock"] {
                assert!(t.button(name).is_none(), "{name}, the pane open: {open}");
            }
        }
    }

    /// Before shows in the arrangement it was last shown in, chosen beside it
    /// or by its keys.
    #[test]
    fn before_comes_back_as_it_was_arranged() {
        let mut t = Toolbar::new(1400., Compare::Off);
        t.click("Before");
        assert_eq!(t.editor.view.compare, Compare::BeforeOnly, "alone at first");
        t.arrange("Split left and right");
        assert_eq!(t.editor.view.compare, Compare::Split(Axis::LeftRight));
        t.click("Before");
        assert_eq!(t.editor.view.compare, Compare::Off);
        t.click("Before");
        assert_eq!(t.editor.view.compare, Compare::Split(Axis::LeftRight));
        // Chosen while Before is off, an arrangement shows it.
        t.click("Before");
        t.arrange("Side by side, left and right");
        assert_eq!(t.editor.view.compare, Compare::SideBySide(Axis::LeftRight));
        // The reference's panel opened leaves Before beside the edit, and
        // Before goes and comes back as it was, the panel staying open.
        t.editor.set_compare(Compare::SideBySide(Axis::TopBottom));
        t.editor.toggle_reference_view();
        assert_eq!(t.editor.view.compare, Compare::SideBySide(Axis::TopBottom));
        t.click("Before");
        assert_eq!(t.editor.view.compare, Compare::Off);
        assert!(t.editor.reference_view());
        t.click("Before");
        assert_eq!(t.editor.view.compare, Compare::SideBySide(Axis::TopBottom));
        assert!(t.editor.reference_view(), "the panel stayed open");
    }

    /// The drop-down's side-by-side items are Lightroom's, each its own way
    /// whatever the window's shape.
    #[test]
    fn befores_side_by_side_items_are_lightrooms() {
        for width in [700., 1400.] {
            for (name, axis) in [
                ("Side by side, left and right", Axis::LeftRight),
                ("Side by side, top and bottom", Axis::TopBottom),
            ] {
                let mut t = Toolbar::new(width, Compare::Off);
                t.arrange(name);
                assert_eq!(t.editor.view.compare, Compare::SideBySide(axis), "{name}");
            }
        }
    }

    /// With the reference's panel open, every arrangement of Before can be
    /// chosen, and none closes the panel or says it has to be closed.
    #[test]
    fn beside_the_reference_every_arrangement_can_be_chosen() {
        let mut t = Toolbar::new(1400., Compare::Off);
        t.editor.open_reference_view();
        for (name, view) in [
            ("Split left and right", Compare::Split(Axis::LeftRight)),
            (
                "Side by side, left and right",
                Compare::SideBySide(Axis::LeftRight),
            ),
            ("Before alone", Compare::BeforeOnly),
        ] {
            t.click("Arrange");
            let nodes = t.frame(vec![]).nodes;
            assert!(
                !nodes.iter().any(|(_, n)| n
                    .label()
                    .is_some_and(|l| l.starts_with("Close the reference"))),
                "no note to close the reference"
            );
            t.click(name);
            assert_eq!(t.editor.view.compare, view, "{name}");
            assert!(t.editor.reference_view(), "{name} left the panel open");
        }
    }

    /// Held, Before shows only while it is down; clicked, it stays.
    #[test]
    fn holding_before_peeks_at_it() {
        let mut t = Toolbar::new(1400., Compare::Off);
        t.editor.open_reference_view();
        t.press("Before", 6);
        assert_eq!(t.editor.view.compare, Compare::Off);
        assert!(t.editor.reference_view());
        t.press("Before", 1);
        assert_eq!(t.editor.view.compare, Compare::BeforeOnly);
        assert!(t.editor.reference_view());
    }

    /// Held, and the toolbar hidden under it (Tab) before the release, the
    /// peek ends with the toolbar: Before goes, and the toolbar shown again
    /// later leaves Before as it is then.
    #[test]
    fn a_peek_ends_when_the_toolbar_goes() {
        let mut t = Toolbar::new(1400., Compare::Off);
        let at = centre(&t.button("Before").expect("Before"));
        let [down, up] = press_and_release(at);
        t.frame(down);
        for _ in 0..6 {
            t.frame(vec![egui::Event::PointerMoved(at)]);
        }
        assert_eq!(t.editor.view.compare, Compare::BeforeOnly);
        // A frame without the toolbar, as the window draws one with the
        // chrome hidden, and what the window does after it.
        let _ = t.ctx.run_ui(
            egui::RawInput {
                time: Some(t.time + 0.1),
                events: up,
                ..Default::default()
            },
            |_| {},
        );
        t.time += 0.1;
        t.editor.end_before_peek();
        assert_eq!(t.editor.view.compare, Compare::Off, "the peek ended");
        t.editor.set_compare(Compare::BeforeOnly);
        t.frame(vec![]);
        t.frame(vec![]);
        assert_eq!(
            t.editor.view.compare,
            Compare::BeforeOnly,
            "Before, shown since, stays"
        );
    }

    /// Ending a Before peek when the toolbar is not drawn (chrome hidden or
    /// Develop left) renders the edit again instead of leaving the Before
    /// texture on screen.
    #[test]
    fn ending_a_peek_without_the_toolbar_renders_the_edit_again() {
        let mut t = Toolbar::new(1400., Compare::Off);
        let photo = std::sync::Arc::new(crate::camera_data::CameraImage {
            recovered: Default::default(),
            width: 64,
            height: 48,
            pixels: vec![[0.25; 3]; 64 * 48].into(),
            metadata: crate::camera_data::Metadata {
                width: 64,
                height: 48,
                wb: [1.; 3],
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        });
        t.editor.core.document.set_image(photo);
        t.editor.view.viewport = egui::vec2(640., 480.);
        t.editor.core.document.edit.setup_mut().exposure = 1.;
        let at = centre(&t.button("Before").expect("Before"));
        let [down, _] = press_and_release(at);
        t.frame(down);
        assert_eq!(t.editor.view.compare, Compare::BeforeOnly);
        // Simulate the edit frame rendering Before while the peek is held.
        t.editor.schedule();
        let before_render = t.editor.preview.task.id();
        t.editor.preview.task.finish(before_render);
        assert_eq!(
            t.editor.preview.pending.recipe.as_ref().map(|r| r.exposure),
            Some(0.),
            "the Before render was scheduled"
        );
        // A frame without the toolbar (Tab / Library) ends the peek.
        t.time += 0.1;
        let mut output = t.ctx.run_ui(
            egui::RawInput {
                time: Some(t.time),
                ..Default::default()
            },
            |_| {},
        );
        output.textures_delta.clear();
        t.editor.end_before_peek();
        assert_eq!(t.editor.view.compare, Compare::Off);
        assert!(
            t.editor.preview.task.id() > before_render,
            "ending the peek scheduled a fresh render of the edit"
        );
        assert_eq!(
            t.editor.preview.pending.recipe.as_ref().map(|r| r.exposure),
            Some(1.),
            "the scheduled render is the edit, not Before"
        );
    }

    /// Held as the window loses focus, where its release may never arrive,
    /// the peek ends as on a release.
    #[test]
    fn a_peek_ends_when_the_window_loses_focus() {
        let mut t = Toolbar::new(1400., Compare::Off);
        let at = centre(&t.button("Before").expect("Before"));
        let [down, _] = press_and_release(at);
        t.frame(down);
        for _ in 0..6 {
            t.frame(vec![egui::Event::PointerMoved(at)]);
        }
        assert_eq!(t.editor.view.compare, Compare::BeforeOnly);
        t.time += 0.1;
        let mut output = t.ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1400., 200.))),
                time: Some(t.time),
                focused: false,
                events: vec![egui::Event::WindowFocused(false)],
                ..Default::default()
            },
            |ui| t.editor.toolbar(ui),
        );
        output.textures_delta.clear();
        assert_eq!(t.editor.view.compare, Compare::Off);
    }

    /// While held, Before shows.
    #[test]
    fn before_shows_as_soon_as_it_is_pressed() {
        let mut t = Toolbar::new(1400., Compare::Off);
        let at = centre(&t.button("Before").expect("Before"));
        let [down, up] = press_and_release(at);
        t.frame(down);
        assert_eq!(t.editor.view.compare, Compare::BeforeOnly);
        t.frame(vec![egui::Event::PointerMoved(at)]);
        assert_eq!(t.editor.view.compare, Compare::BeforeOnly);
        t.frame(up);
        assert_eq!(
            t.editor.view.compare,
            Compare::BeforeOnly,
            "a click keeps it"
        );
    }

    /// Before leaves the open tool open, peeked at or clicked, even when it
    /// was last shown beside the edit: it shows alone. Its arrangement beside
    /// the edit, chosen from its drop-down, still closes the tool.
    #[test]
    fn before_keeps_the_open_tool() {
        use crate::app::develop::state::Tool;
        let mut t = Toolbar::new(1400., Compare::SideBySide(Axis::LeftRight));
        t.click("Before");
        assert_eq!(t.editor.view.compare, Compare::Off);
        t.editor.view.set_tool(Tool::Crop);
        t.press("Before", 6);
        assert_eq!(t.editor.view.compare, Compare::Off);
        assert_eq!(t.editor.view.tool(), Tool::Crop, "the peek kept Crop");
        t.click("Before");
        assert_eq!(t.editor.view.compare, Compare::BeforeOnly);
        assert_eq!(t.editor.view.tool(), Tool::Crop, "the click kept Crop");
        t.click("Before");
        t.arrange("Side by side, left and right");
        assert_eq!(t.editor.view.compare, Compare::SideBySide(Axis::LeftRight));
        assert_eq!(t.editor.view.tool(), Tool::None);
    }

    /// Only the primary button chooses Before.
    #[test]
    fn a_right_click_on_before_does_nothing() {
        let mut t = Toolbar::new(1400., Compare::Off);
        let at = centre(&t.button("Before").expect("Before"));
        for pressed in [true, false] {
            t.frame(vec![
                egui::Event::PointerMoved(at),
                egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Secondary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
            assert_eq!(t.editor.view.compare, Compare::Off, "pressed {pressed}");
        }
    }

    /// Showing Before or the reference doesn't move the Before button, so the
    /// next click lands where it was aimed.
    #[test]
    fn before_stays_put_at_any_width() {
        for width in [460., 620., 700., 900., 1400.] {
            let left = |(compare, reference)| {
                let mut t = Toolbar::new(width, compare);
                if reference {
                    t.editor.open_reference_view();
                }
                t.button("Before")
                    .expect("Before")
                    .bounds()
                    .expect("placed")
                    .x0
            };
            let off = left((Compare::Off, false));
            for view in [
                (Compare::BeforeOnly, false),
                (Compare::Split(Axis::LeftRight), false),
                (Compare::Off, true),
                (Compare::BeforeOnly, true),
            ] {
                assert_eq!(left(view), off, "{view:?} at {width}");
            }
        }
    }
}

/// Before's drop-down open, for `RAWMAKASE_UI_SHOTS`
/// ([`crate::app::ui::shots`]): with Before split left and right, and with
/// Before off, where it shows the arrangement Before comes back in.
#[test]
fn shots_of_the_arrangement_menu() {
    use crate::app::develop::before_after::Axis;
    for (name, compare, reference, match_lens) in [
        (
            "develop-arrange-menu-split",
            Compare::Split(Axis::LeftRight),
            false,
            false,
        ),
        (
            "develop-arrange-menu-match-lens-profile",
            Compare::Split(Axis::LeftRight),
            false,
            true,
        ),
        ("develop-arrange-menu-off", Compare::Off, false, false),
        ("develop-arrange-menu-reference", Compare::Off, true, false),
    ] {
        crate::app::ui::shots::shot(
            name,
            egui::vec2(1000., 440.),
            move |e, _| {
                // Option+Y: side by side the other way than fits.
                e.set_compare(Compare::SideBySide(Axis::TopBottom));
                e.set_compare(compare);
                e.view.before_match_lens_profile = match_lens;
                if reference {
                    e.open_reference_view();
                }
            },
            move |e, ctx| {
                egui::Popup::open_id(ctx, crate::app::develop::view_controls::arrange_menu_id());
                crate::app::ui::shots::panel(ctx, 984., |ui| {
                    ui.set_height(424.);
                    e.toolbar(ui);
                });
            },
        );
    }
}

/// Develop's toolbar in each view, wide with labels and narrow with icons, for
/// `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]).
#[test]
fn shots_of_the_develop_toolbar_views() {
    use crate::app::develop::before_after::Axis;
    for (name, width, compare) in [
        ("develop-toolbar-edit", 1300., Compare::Off),
        ("develop-toolbar-before-alone", 1300., Compare::BeforeOnly),
        (
            "develop-toolbar-side-by-side",
            1300.,
            Compare::SideBySide(Axis::LeftRight),
        ),
        (
            "develop-toolbar-split-top-bottom",
            1300.,
            Compare::Split(Axis::TopBottom),
        ),
        (
            "develop-toolbar-camera-thumbnail",
            1300.,
            Compare::CameraThumbnail,
        ),
        (
            "develop-toolbar-split-narrow",
            900.,
            Compare::Split(Axis::LeftRight),
        ),
        ("develop-toolbar-edit-narrow", 900., Compare::Off),
        (
            "develop-toolbar-before-narrowest",
            540.,
            Compare::SideBySide(Axis::LeftRight),
        ),
        (
            "develop-toolbar-thinnest",
            460.,
            Compare::SideBySide(Axis::LeftRight),
        ),
    ] {
        crate::app::ui::shots::shot(
            name,
            egui::vec2(width, 64.),
            move |e, _| e.set_compare(compare),
            move |e, ctx| {
                crate::app::ui::shots::panel(ctx, width - 16., |ui| {
                    ui.set_height(48.);
                    e.toolbar(ui);
                });
            },
        );
    }
}

/// The magnifier's split button, joined as Before's is: off and on, wide with
/// its level and narrow with the chevron alone, at 100% with the level
/// Adapt to Zoom Changes shows dotted, and at 0.125×, its longest name, for `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]).
#[test]
fn shots_of_the_magnifier_control() {
    use crate::app::develop::before_after::Axis;
    for (name, width, on, zoomed) in [
        ("develop-toolbar-magnifier-off", 1300., false, false),
        ("develop-toolbar-magnifier-on", 1300., true, false),
        ("develop-toolbar-magnifier-narrow", 460., true, false),
        ("develop-toolbar-magnifier-raised", 1300., true, true),
        ("develop-toolbar-magnifier-eighth", 1300., true, false),
    ] {
        crate::app::ui::shots::shot(
            name,
            egui::vec2(width, 64.),
            move |e, _| {
                e.set_compare(Compare::Split(Axis::LeftRight));
                e.view.zoom.on = zoomed;
                e.view.zoom.level = 1.;
                if name.ends_with("-eighth") {
                    e.view.magnifier.set_level(0.125);
                }
                if on {
                    e.toggle_magnifier();
                }
            },
            move |e, ctx| {
                crate::app::ui::shots::panel(ctx, width - 16., |ui| {
                    ui.set_height(48.);
                    e.toolbar(ui);
                });
            },
        );
    }
}

/// The magnifier's level menu open, at Fit and zoomed to 100%, where Adapt to Zoom Changes
/// shows 2× for the 1× chosen, and with Adapt to Zoom Changes off, for
/// `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]).
#[test]
fn shots_of_the_magnifier_menu() {
    for (name, zoomed, raise) in [
        ("develop-toolbar-magnifier-menu", false, true),
        ("develop-toolbar-magnifier-menu-zoomed", true, true),
        ("develop-toolbar-magnifier-menu-zoomed-exact", true, false),
    ] {
        crate::app::ui::shots::shot_clicking(
            name,
            egui::vec2(1300., 220.),
            &["Magnifier level"],
            None,
            move |e, _| {
                e.view.zoom.on = zoomed;
                e.view.zoom.level = 1.;
                e.view.magnifier.set_raise(raise);
                e.toggle_magnifier();
            },
            |e, ctx| {
                crate::app::ui::shots::panel(ctx, 1284., |ui| {
                    ui.set_height(204.);
                    e.toolbar(ui);
                });
            },
        );
    }
}

/// The hover tips of Before and its drop-down, labelled and as icons, for
/// `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]).
#[test]
fn shots_of_the_compare_tips() {
    for (name, width, x) in [
        ("develop-tip-before", 1300., 180.),
        ("develop-tip-arrange", 1300., 220.),
        ("develop-tip-before-icon", 900., 150.),
    ] {
        crate::app::ui::shots::shot_hovering(
            name,
            egui::vec2(width, 140.),
            Some(egui::pos2(x, 36.)),
            |_, _| {},
            move |e, ctx| {
                crate::app::ui::shots::panel(ctx, width - 16., |ui| {
                    ui.set_height(48.);
                    e.toolbar(ui);
                });
            },
        );
    }
}
