//! Application preferences, apart from the photo's develop settings. Laid out
//! like Lightroom's Preferences and Catalog Settings: tabs on the left, one
//! fixed-size page on the right so switching tabs never moves the window.
use crate::app::Editor;
use crate::app::shell::dialogs::{CatalogDialog, FileDialog};
use crate::app::ui::design::{Tone, button, radius, size, space, text};
use crate::app::ui::icons::{self, Icon};
use crate::app::ui::theme;
use crate::app::ui::widgets::{form_row, modal_frame, plural, pretty_path, primary_button};
use crate::catalog::CatalogLocation;
use crate::catalog::preview_cache::PreviewKind;
use eframe::egui::{self, Color32, Sense, Stroke, Vec2};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Default, PartialEq)]
pub(in crate::app) enum Tab {
    #[default]
    General,
    Catalog,
    Profiles,
    ExternalEditing,
    Performance,
    Display,
    Shortcuts,
    Extensions,
}
impl Tab {
    const ALL: [Tab; 8] = [
        Tab::General,
        Tab::Catalog,
        Tab::Profiles,
        Tab::ExternalEditing,
        Tab::Performance,
        Tab::Display,
        Tab::Shortcuts,
        Tab::Extensions,
    ];
    fn title(self) -> &'static str {
        match self {
            Tab::General => "General",
            Tab::Catalog => "Catalog",
            Tab::Profiles => "Profiles & Presets",
            Tab::Performance => "Performance",
            Tab::Display => "Display",
            Tab::ExternalEditing => "External Editing",
            Tab::Shortcuts => "Shortcuts",
            Tab::Extensions => "Extensions",
        }
    }
    fn icon(self) -> Icon {
        match self {
            Tab::General => Icon::Settings,
            Tab::Catalog => Icon::Catalog,
            Tab::Profiles => Icon::Presets,
            Tab::Performance => Icon::Performance,
            Tab::Display => Icon::Monitor,
            Tab::ExternalEditing => Icon::ExternalEditing,
            Tab::Shortcuts => Icon::Keyboard,
            Tab::Extensions => Icon::Extensions,
        }
    }
}

/// Disk usage shown on the pages, measured when the window opens, when a tab
/// is chosen and after an import or a purge, never every frame.
#[derive(Default)]
struct Usage {
    camera_profiles: usize,
    lens_profiles: usize,
    decode_cache: (usize, u64),
    /// AI Denoise results: entries and bytes.
    ai_cache: (usize, u64),
    /// AI Upscale results: entries and bytes.
    ai_upscale_cache: (usize, u64),
    /// The preview cache's file, and what each kind of preview holds of it.
    previews: u64,
    preview_kinds: Option<crate::catalog::preview_cache::PreviewUsage>,
    catalog: Option<u64>,
    folders: Option<usize>,
}

#[derive(Default)]
pub(in crate::app) struct Preferences {
    pub(in crate::app) open: bool,
    tab: Tab,
    usage: Usage,
    /// Measured with a file dialog open, so its import is counted on close.
    stale: bool,
    /// Remove was clicked for Lensfun's profiles, waiting for the confirmation.
    lensfun_remove: bool,
    /// The status line when the window opened; only later messages are shown.
    status_at_open: String,
    /// Default Creator and Copyright for photos added from folders, as typed.
    defaults: crate::catalog::MetadataDefaults,
    /// Typed and not saved yet: saved when the field is left, or when the
    /// page or window is.
    defaults_dirty: bool,
    /// Saving failed; tried again after the next edit, not every frame.
    defaults_failed: bool,
    /// What is done with photos added from folders (Stack Camera Bursts),
    /// saved as it is changed.
    import: crate::catalog::ImportOptions,
    /// Raw Defaults' camera rows.
    pub(in crate::app) raw_defaults: crate::app::preferences::raw_defaults::Form,
    /// Folder locations, read when the Catalog page first shows.
    pub(in crate::app) locations: Option<crate::app::catalog::folder_locations::LocationsView>,
    /// The Shortcuts page's search and the key it waits for.
    shortcuts: shortcuts::Page,
    #[cfg(test)]
    pub(in crate::app) scroll_for_tests: Option<f32>,
    /// Delete All Face Data was clicked, waiting for the confirmation; forgotten
    /// once the page, the window or the catalog is left.
    delete_faces: bool,
}

#[cfg(test)]
impl Preferences {
    /// The page shown.
    pub(in crate::app) fn tab(&self) -> Tab {
        self.tab
    }
}

const WIDTH: f32 = 860.;
const HEIGHT: f32 = 600.;
const SIDEBAR: f32 = 196.;
/// The height of the bar over the page.
const BAR: f32 = 52.;

/// The folders the libraries import into: camera profiles, lens profiles and
/// presets. None while a library has no folder.
fn import_folders(libraries: &crate::libraries::Libraries) -> [Option<PathBuf>; 3] {
    [
        libraries.profiles.destination(),
        libraries.lenses.destination(),
        libraries.presets.destination(),
    ]
    .map(|dir| dir.map(Path::to_path_buf))
}

/// Files under `dir` (with one of `extensions`, if any) and their total size.
fn files(dir: &Path, extensions: &[&str]) -> (usize, u64) {
    let mut out = (0, 0);
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                stack.push(path);
            } else if extensions.is_empty()
                || path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| extensions.iter().any(|x| e.eq_ignore_ascii_case(x)))
            {
                out.0 += 1;
                out.1 += meta.len();
            }
        }
    }
    out
}
fn bytes(n: u64) -> String {
    const GB: f64 = (1u64 << 30) as f64;
    const MB: f64 = (1u64 << 20) as f64;
    let n = n as f64;
    if n >= GB {
        format!("{:.1} GB", n / GB)
    } else if n >= MB {
        format!("{:.0} MB", n / MB)
    } else if n > 0. {
        format!("{:.0} KB", (n / 1024.).max(1.))
    } else {
        "Empty".into()
    }
}

impl Editor {
    /// A catalog opened, another or this one again: what was read of its folder
    /// locations is read again, and Delete All Face Data is asked again.
    pub(in crate::app) fn preferences_catalog_changed(&mut self) {
        self.preferences.locations = None;
        self.preferences.delete_faces = false;
    }
    pub(in crate::app) fn open_preferences(&mut self, tab: Tab) {
        self.preferences.open = true;
        self.preferences.shortcuts.stop_capturing();
        self.preferences.delete_faces = false;
        self.preferences.tab = tab;
        self.preferences.status_at_open = self.core.messages.line().to_string();
        // Edits not saved yet are kept, not replaced by the file's.
        if !self.preferences.defaults_dirty {
            self.preferences.defaults =
                crate::catalog::MetadataDefaults::load_in(&crate::environment::data_dir());
        }
        self.preferences.import =
            crate::catalog::ImportOptions::load_in(&crate::environment::data_dir());
        self.measure_usage();
        self.measure_raw_defaults();
        if tab == Tab::Extensions {
            self.extensions_page_opened();
        }
    }
    fn measure_usage(&mut self) {
        let catalog = self.core.library.as_ref().map(|l| l.session.catalog());
        let [profiles, lenses, _] = import_folders(&self.core.libraries);
        let count = |dir: Option<PathBuf>, kinds| dir.map_or(0, |dir| files(&dir, kinds).0);
        self.preferences.usage = Usage {
            camera_profiles: count(profiles, &["dcp", "xmp"]),
            lens_profiles: count(lenses, &["lcp"]),
            decode_cache: files(&self.core.libraries.decoded.dir(), &["decoded"]),
            ai_cache: files(&self.ai_denoise_cache().dir(), &["aidenoise"]),
            ai_upscale_cache: files(&self.ai_upscale_cache().dir(), &["aiupscale"]),
            previews: std::fs::metadata(crate::catalog_environment::previews().path())
                .map_or(0, |m| m.len()),
            preview_kinds: (crate::catalog_environment::previews().open())
                .and_then(|cache| cache.usage())
                .ok(),
            catalog: catalog.and_then(|c| {
                let CatalogLocation::File(path) = c.location();
                std::fs::metadata(path).ok().map(|m| m.len())
            }),
            folders: catalog.and_then(|c| c.folders().ok().map(|f| f.len())),
        };
        self.preferences.stale = self.core.activity.is_dialog();
        self.save_computer_name();
        self.preferences.locations = None;
    }
    /// ⌘, (Ctrl+, elsewhere) opens Preferences, as in Lightroom.
    pub(in crate::app) fn preferences_shortcut(&mut self, ctx: &egui::Context) {
        use crate::app::shell::commands::registry::bindings;
        let keys = self.keys(ctx);
        if !self.preferences.open
            && !self.core.activity.is_busy()
            && keys.take(&bindings::PREFERENCES).is_some()
        {
            self.open_preferences(Tab::General);
        }
        // Lightroom's Cmd+/: the keyboard shortcuts.
        if keys.take(&bindings::SHORTCUTS).is_some() {
            self.view.shortcuts = !self.view.shortcuts;
        }
    }
    /// Saves defaults still being typed, once their page is left.
    fn save_defaults(&mut self) {
        if !self.preferences.defaults_dirty || self.preferences.defaults_failed {
            return;
        }
        match self
            .preferences
            .defaults
            .save_in(&crate::environment::data_dir())
        {
            Ok(()) => self.preferences.defaults_dirty = false,
            Err(e) => {
                self.preferences.defaults_failed = true;
                self.core
                    .messages
                    .fail(format!("Metadata defaults not saved: {e:#}"));
            }
        }
    }
    pub(in crate::app) fn preferences_window(&mut self, ctx: &egui::Context) {
        let palette = theme::palette(ctx);
        let closing = ctx.input(|i| i.viewport().close_requested());
        if !self.preferences.open || self.preferences.tab != Tab::Catalog || closing {
            self.save_defaults();
            self.save_computer_name();
        }
        if self.preferences.open && closing {
            self.commit_extension_drafts();
        }
        if !self.preferences.open {
            return;
        }
        if self.preferences.stale && !self.core.activity.is_dialog() {
            self.measure_usage();
        }
        let response = egui::Modal::new(egui::Id::new("preferences"))
            .backdrop_color(Color32::from_black_alpha(140))
            .frame(modal_frame(&palette))
            .show(ctx, |ui| {
                crate::app::ui::widgets::name_dialog(ui, "Preferences");
                let avail = ctx.content_rect().size() - Vec2::splat(32.);
                let width = WIDTH.min(avail.x.max(520.));
                let height = HEIGHT.min(avail.y.max(360.));
                let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
                let sidebar = egui::Rect::from_min_size(rect.min, Vec2::new(SIDEBAR, height));
                ui.painter().rect_filled(
                    sidebar,
                    egui::CornerRadius {
                        nw: 10,
                        sw: 10,
                        ne: 0,
                        se: 0,
                    },
                    palette.tone(Tone::BAR),
                );
                ui.painter().vline(
                    sidebar.right(),
                    sidebar.y_range(),
                    Stroke::new(1., palette.tone(Tone::RAISED)),
                );
                // The first tab sits level with the top bar.
                let mut side = ui.new_child(
                    egui::UiBuilder::new().max_rect(
                        sidebar
                            .with_min_y(sidebar.top() + (BAR - 32.) / 2.)
                            .shrink2(Vec2::new(12., 0.)),
                    ),
                );
                self.preferences_tabs(&mut side);
                let (close, back) = self.preferences_bar(ui, rect.with_min_x(sidebar.right()));
                if back {
                    self.leave_extension_page();
                }
                let page_margin = if width < WIDTH { 16. } else { 32. };
                let page = egui::Rect::from_min_max(
                    egui::pos2(sidebar.right() + page_margin, rect.top() + BAR + 20.),
                    egui::pos2(rect.right() - page_margin, rect.bottom() - 72.),
                );
                let mut content = ui.new_child(egui::UiBuilder::new().max_rect(page));
                content.set_clip_rect(page.expand(4.));
                content.spacing_mut().item_spacing = Vec2::new(space::M, space::L);
                content.spacing_mut().button_padding = Vec2::new(space::L, space::S);
                content.spacing_mut().interact_size.y = size::FIELD;
                // A test can draw a long page scrolled down.
                let scroll = egui::ScrollArea::vertical().auto_shrink(false);
                #[cfg(test)]
                let scroll = match self.preferences.scroll_for_tests {
                    Some(y) => scroll.vertical_scroll_offset(y),
                    None => scroll,
                };
                match self.preferences.tab {
                    Tab::General => {
                        scroll.show(&mut content, |ui| cards(ui, |ui| self.general_page(ui)));
                    }
                    Tab::Catalog => {
                        scroll.show(&mut content, |ui| cards(ui, |ui| self.catalog_page(ui)));
                    }
                    Tab::Profiles => {
                        egui::ScrollArea::vertical()
                            .auto_shrink(false)
                            .show(&mut content, |ui| cards(ui, |ui| self.profiles_page(ui)));
                    }
                    // Taller than the window while a chosen folder is missing.
                    Tab::Performance => {
                        egui::ScrollArea::vertical()
                            .auto_shrink(false)
                            .show(&mut content, |ui| cards(ui, |ui| self.performance_page(ui)));
                    }
                    Tab::Display => {
                        scroll.show(&mut content, |ui| cards(ui, |ui| self.display_page(ui)));
                    }
                    Tab::ExternalEditing => {
                        egui::ScrollArea::vertical()
                            .auto_shrink(false)
                            .show(&mut content, |ui| {
                                cards(ui, |ui| self.external_editing_page(ui))
                            });
                    }
                    Tab::Shortcuts => self.shortcuts_page(&mut content),
                    Tab::Extensions => {
                        egui::ScrollArea::vertical()
                            .auto_shrink(false)
                            .show(&mut content, |ui| cards(ui, |ui| self.extensions_page(ui)));
                    }
                }
                let footer = egui::Rect::from_min_max(
                    egui::pos2(sidebar.right() + 32., rect.bottom() - 56.),
                    egui::pos2(rect.right() - 24., rect.bottom() - 16.),
                );
                ui.painter().hline(
                    (sidebar.right() + 1.)..=rect.right(),
                    rect.bottom() - 64.,
                    Stroke::new(1., palette.tone(Tone::RAISED)),
                );
                let mut bar = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(footer)
                        .layout(egui::Layout::right_to_left(egui::Align::Center)),
                );
                bar.spacing_mut().button_padding = button::DIALOG;
                let done = primary_button(&mut bar, "Done").clicked();
                // Only what happened while the window was open, e.g. an import.
                // The bar is behind this window, so a problem is said here too.
                if self.core.messages.line() != self.preferences.status_at_open {
                    bar.add_space(space::XL);
                    bar.add(
                        egui::Label::new(
                            egui::RichText::new(self.core.messages.line())
                                .size(text::LABEL)
                                .color(palette.tone(Tone::SECONDARY)),
                        )
                        .truncate(),
                    );
                }
                done || close
            });
        // Escape on an extension's own page goes back to the list, as its
        // back button does; on any other page it closes the window.
        let back = self.preferences.tab == Tab::Extensions
            && self.extension_page.opened().is_some()
            && response.is_top_modal
            && !response.any_popup_open
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if back {
            self.leave_extension_page();
        }
        if response.inner || response.should_close() {
            self.commit_extension_drafts();
            self.preferences.raw_defaults.cancel_profile_loads();
            self.preferences.open = false;
        }
    }
    /// The bar over the page: where you are, "Preferences / Catalog", and a
    /// close button. On an extension's own page, "Preferences / Extensions /
    /// MIDI" with a back button, and Extensions takes you back too. Returns
    /// whether close, then back, was clicked.
    fn preferences_bar(&self, ui: &mut egui::Ui, area: egui::Rect) -> (bool, bool) {
        let palette = theme::palette(ui.ctx());
        let bar = area.with_max_y(area.top() + BAR);
        ui.painter().hline(
            (bar.left() + 1.)..=bar.right(),
            bar.bottom(),
            Stroke::new(1., palette.tone(Tone::RAISED)),
        );
        let font = egui::FontId::proportional(text::LARGE);
        let extension = (self.preferences.tab == Tab::Extensions)
            .then(|| self.extension_crumb())
            .flatten();
        let mut back = false;
        let mut x = bar.left() + 32.;
        if extension.is_some() {
            let button = egui::Rect::from_min_size(
                egui::pos2(bar.left() + 20., bar.center().y - 13.),
                Vec2::splat(26.),
            );
            back = ui
                .scope_builder(egui::UiBuilder::new().max_rect(button), |ui| {
                    crate::app::shell::shortcuts::icon_button(ui, Icon::ChevronLeft, "Back · Esc")
                        .clicked()
                })
                .inner;
            x = button.right() + 8.;
        }
        let mut crumbs = vec![
            ("Preferences", Tone::MUTED),
            ("/", Tone::DISABLED),
            (
                self.preferences.tab.title(),
                if extension.is_some() {
                    Tone::MUTED
                } else {
                    Tone::STRONG
                },
            ),
        ];
        if let Some(name) = extension {
            crumbs.extend([("/", Tone::DISABLED), (name, Tone::STRONG)]);
        }
        for (i, (text, tone)) in crumbs.into_iter().enumerate() {
            let galley =
                ui.painter()
                    .layout_no_wrap(text.to_string(), font.clone(), palette.tone(tone));
            let rect =
                egui::Align2::LEFT_CENTER.anchor_size(egui::pos2(x, bar.center().y), galley.size());
            // The tab's name leads back from an extension's page.
            let hovered = if i == 2 && extension.is_some() {
                let response = ui
                    .interact(rect, ui.id().with("extensions-crumb"), Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                back |= response.clicked();
                response.hovered()
            } else {
                false
            };
            if hovered {
                ui.painter().galley_with_override_text_color(
                    rect.min,
                    galley,
                    palette.tone(Tone::STRONG),
                );
            } else {
                ui.painter().galley(rect.min, galley, Color32::PLACEHOLDER);
            }
            x = rect.right() + 10.;
        }
        let button = egui::Rect::from_center_size(
            egui::pos2(bar.right() - 30., bar.center().y),
            Vec2::splat(26.),
        );
        let close = ui
            .scope_builder(egui::UiBuilder::new().max_rect(button), |ui| {
                crate::app::shell::shortcuts::icon_button(ui, Icon::Close, "Close · Esc").clicked()
            })
            .inner;
        (close, back)
    }
    fn preferences_tabs(&mut self, ui: &mut egui::Ui) {
        let palette = theme::palette(ui.ctx());
        ui.spacing_mut().item_spacing.y = space::XXS;
        for tab in Tab::ALL {
            let (rect, response) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.), Sense::click());
            let selected = self.preferences.tab == tab;
            if selected {
                ui.painter()
                    .rect_filled(rect, radius::CARD, palette.tone(Tone::RAISED));
            } else if response.hovered() {
                ui.painter()
                    .rect_filled(rect, radius::CARD, palette.tone(Tone::PANEL));
            }
            let tint = palette.tone(if selected { Tone::STRONG } else { Tone::LABEL });
            icons::paint_at(
                ui.painter(),
                tab.icon(),
                rect.left_center() + Vec2::new(20., 0.),
                15.,
                if selected { palette.accent() } else { tint },
            );
            ui.painter().text(
                rect.left_center() + Vec2::new(38., 0.),
                egui::Align2::LEFT_CENTER,
                tab.title(),
                egui::FontId::proportional(text::BODY),
                tint,
            );
            let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, tab.title())
            });
            // Extensions, chosen again from an extension's page, goes back
            // to the list.
            if response.clicked() && selected && tab == Tab::Extensions {
                self.leave_extension_page();
            }
            if response.clicked() && !selected {
                self.commit_extension_drafts();
                self.preferences.tab = tab;
                self.preferences.shortcuts.stop_capturing();
                self.preferences.delete_faces = false;
                self.measure_usage();
                if tab == Tab::Profiles {
                    self.measure_raw_defaults();
                }
                if tab == Tab::Extensions {
                    self.extensions_page_opened();
                }
            }
        }
    }

    /// Holds HDR previews to the display's peak or not and saves the session.
    pub(in crate::app) fn set_hdr_limit_to_display(&mut self, on: bool) {
        self.core.session.hdr_limit_to_display = on;
        if let Err(e) = self.save_session() {
            self.core
                .messages
                .fail(format!("HDR highlights not saved: {e:#}"));
        }
    }
    /// Updates the HDR-to-SDR rendition preference, saves the session,
    /// invalidates HDR previews in the Library, and schedules a Develop refresh.
    pub(in crate::app) fn set_sdr_rendition(&mut self, mode: crate::model::hdr::SdrRenditionMode) {
        if self.core.session.sdr_rendition == mode {
            return;
        }
        self.core.session.sdr_rendition = mode;
        let _ = self.save_session();
        self.preview.library_thumbnail = None;
        if let Some(library) = &mut self.core.library {
            library.set_sdr_rendition(mode);
        }
        self.schedule();
    }
    /// Turns the reduced previews before slow renders on or off and saves the session.
    pub(in crate::app) fn set_draft_previews(&mut self, on: bool) {
        self.core.session.draft_previews = on;
        if let Err(e) = self.save_session() {
            self.core
                .messages
                .fail(format!("Slow edits not saved: {e:#}"));
        }
    }
    fn general_page(&mut self, ui: &mut egui::Ui) {
        group(ui, "About");
        form_row(ui, "RAWmakase", |ui| {
            value(ui, crate::updates::config().current_version);
            ui.add_space(space::M);
            self.update_status(ui);
        });
        form_row(ui, "RAW decoder", |ui| {
            value(ui, &crate::raw::version());
        });
        form_row(ui, "Updates", |ui| self.automatic_updates_checkbox(ui));
        form_row(ui, "Quitting", |ui| {
            let mut confirm_quit = self.core.close.confirm_quit();
            if ui
                .checkbox(&mut confirm_quit, "Ask before quitting")
                .changed()
            {
                self.core.close.set_confirm_quit(confirm_quit);
                let _ = self.save_session();
            }
        });
        for (name, credit) in third_party_models() {
            form_row(ui, name, |ui| {
                ui.add(egui::Label::new(egui::RichText::new(credit).size(text::SMALL)).wrap());
            });
        }
        gap(ui);
        group(ui, "Develop");
        form_row(ui, "Crop", |ui| {
            if ui
                .checkbox(
                    &mut self.view.remember_aspect,
                    "Crop uncropped photos to the last aspect chosen",
                )
                .changed()
            {
                let _ = self.save_session();
            }
        });
        form_row(ui, "", |ui| {
            hint(
                ui,
                "Opening the Crop tool on an uncropped photo crops it to the aspect last picked from its menu. Moving to another photo with the tool open never crops it.",
            );
        });
        form_row(ui, "Slow edits", |ui| {
            let mut on = self.core.session.draft_previews;
            if ui
                .checkbox(&mut on, "Show a low-resolution preview first")
                .changed()
            {
                self.set_draft_previews(on);
            }
        });
        form_row(ui, "", |ui| {
            hint(
                ui,
                "Keeps sliders responsive on a computer slower than they move. Off, the photo stays at full quality until the next render is ready, and a thin bar above it shows that one is on its way.",
            );
        });
        let mut sdr_rendition = self.core.session.sdr_rendition;
        form_row(ui, "SDR rendition", |ui| {
            crate::app::ui::widgets::named_menu(
                crate::app::ui::widgets::dropdown(ui, "sdr-rendition-mode")
                    .width(180.)
                    .selected_text(sdr_rendition.label())
                    .show_ui(ui, |ui| {
                        for choice in crate::model::hdr::SdrRenditionMode::ALL {
                            ui.selectable_value(&mut sdr_rendition, choice, choice.label());
                        }
                    }),
                "SDR rendition",
            );
        });
        form_row(ui, "", |ui| {
            hint(
                ui,
                "How edits with High Dynamic Range on render in SDR previews, Library thumbnails, plain SDR exports and gain-map bases. Camera Raw matches Lightroom Classic's local tone map; HDR-off renders the edit with HDR switched off. Can be overridden per export.",
            );
        });
        if sdr_rendition != self.core.session.sdr_rendition {
            self.set_sdr_rendition(sdr_rendition);
        }
        if cfg!(windows) {
            form_row(ui, "HDR highlights", |ui| {
                // Develop renders again by itself, as for a display change
                // (`Editor::follow_hdr_display`).
                let mut on = self.core.session.hdr_limit_to_display;
                if ui
                    .checkbox(&mut on, "Limit to the peak this display reports")
                    .changed()
                {
                    self.set_hdr_limit_to_display(on);
                }
            });
            form_row(ui, "", |ui| {
                hint(
                    ui,
                    "Off, Develop sends highlights as edited, up to 10,000 nits, and the display decides what to do with those it can't reach. Exports are the same either way.",
                );
            });
        }
        gap(ui);
        group(ui, "Locations");
        let data = crate::environment::data_dir();
        form_row(ui, "App data", |ui| path_value(ui, &data));
        form_row(ui, "", |ui| reveal_button(ui, &data));
        gap(ui);
        // Shown on the MCP extension's page too: MCP clients reach the editor
        // the same way.
        group(ui, "Scripting");
        self.local_access_rows(ui, "Ready for scripts and MCP clients");
        gap(ui);
        self.map_rows(ui);
        gap(ui);
        group(ui, "Help");
        form_row(ui, "", |ui| {
            if ui.button("Keyboard Shortcuts").clicked() {
                self.view.shortcuts = true;
                self.preferences.open = false;
            }

            if ui.button("Import from Lightroom").clicked() {
                self.preferences.open = false;
                self.open_onboarding();
            }
        });
        form_row(ui, "", |ui| {
            if ui.button("Report an Issue…").clicked() {
                self.open_report_issue();
            }
        });
    }

    fn catalog_page(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let usage = &self.preferences.usage;
        let (mut paused, mut pause_changed) = (self.core.session.checksums_paused, false);
        if let Some(library) = &self.core.library {
            let location = library.session.catalog().location().clone();
            group(ui, "Current catalog");
            form_row(ui, "Name", |ui| value(ui, &location.name()));
            let CatalogLocation::File(path) = location;
            form_row(ui, "Location", |ui| path_value(ui, &path));
            form_row(ui, "", |ui| reveal_button(ui, &path));
            form_row(ui, "Photos", |ui| {
                value(ui, &library.session.photos().len().to_string());
            });
            form_row(ui, "Folders", |ui| {
                value(ui, &usage.folders.map_or("–".into(), |n| n.to_string()));
            });
            form_row(ui, "Catalog size", |ui| {
                value(ui, &usage.catalog.map_or("–".into(), bytes));
            });
            let (read, masters) = library.session.checksum_count();
            form_row(ui, "Checksums", |ui| {
                value(ui, &format!("{read} of {masters} photos"));
            });
            form_row(ui, "", |ui| {
                pause_changed = ui
                    .checkbox(&mut paused, "Pause reading checksums")
                    .changed();
            });
            form_row(ui, "", |ui| {
                hint(
                    ui,
                    "Read in the background, to find photos moved or renamed outside RAWmakase.",
                );
            });
        } else {
            group(ui, "Current catalog");
            form_row(ui, "", |ui| {
                value(ui, "No catalog is open.");
            });
        }
        if pause_changed {
            self.core.session.checksums_paused = paused;
            let _ = self.save_session();
        }
        if let Some(library) = &self.core.library {
            let current = library.session.sidecar_settings();
            let mut next = current;
            let deferred = library.sidecar_deferred_count();
            let mut retry_now = false;
            gap(ui);
            group(ui, "Metadata sidecars");
            form_row(ui, "", |ui| {
                ui.checkbox(
                    &mut next.auto_write,
                    "Automatically write changes to XMP sidecars",
                );
            });
            form_row(ui, "", |ui| {
                ui.checkbox(
                    &mut next.write_develop,
                    "Include Develop settings in XMP sidecars",
                );
            });
            let naming_label = |naming| match naming {
                crate::catalog::SidecarNaming::FullExtension => {
                    "IMG_1234.ARW.xmp (digiKam, darktable)"
                }
                crate::catalog::SidecarNaming::StemForRaw => "IMG_1234.xmp (Lightroom)",
            };
            form_row(ui, "New sidecar names", |ui| {
                crate::app::ui::widgets::named_menu(
                    crate::app::ui::widgets::dropdown(ui, "sidecar-naming")
                        .width(260.)
                        .selected_text(naming_label(next.naming))
                        .show_ui(ui, |ui| {
                            for choice in [
                                crate::catalog::SidecarNaming::FullExtension,
                                crate::catalog::SidecarNaming::StemForRaw,
                            ] {
                                ui.selectable_value(&mut next.naming, choice, naming_label(choice));
                            }
                        }),
                    "New sidecar names",
                );
            });
            if next.auto_write && deferred > 0 {
                form_row(ui, "Pending writes", |ui| {
                    value(
                        ui,
                        &format!(
                            "{} deferred (offline or failed)",
                            crate::app::ui::widgets::plural(deferred, "photo", "photos")
                        ),
                    );
                    ui.add_space(crate::app::ui::design::space::S);
                    if ui.button("Retry Now").clicked() {
                        retry_now = true;
                    }
                });
            }
            form_row(ui, "", |ui| {
                hint(
                    ui,
                    "Writes rating, pick/reject flag, color label, keywords, title, caption, \
                     creator, copyright, capture time, and location to sidecars beside master \
                     photos without touching original image files.",
                );
            });
            form_row(ui, "", |ui| {
                hint(
                    ui,
                    "When Develop settings are included, automatic writes and Save Metadata to \
                     Files also write Camera Raw adjustments, crop, orientation, profiles, lens \
                     corrections, spots, red eye, and procedural masks. AI masks, AI Denoise, AI \
                     Remove, negative/dust tools, History, and snapshots stay in the catalog.",
                );
            });
            form_row(ui, "", |ui| {
                hint(
                    ui,
                    "Existing sidecars are updated in place, patching only changed fields on \
                     automatic writes and preserving tags written by other apps. Virtual copies \
                     are skipped.",
                );
            });
            if next != current
                && let Some(library) = &mut self.core.library
                && let Err(e) = library.set_sidecar_settings(next)
            {
                self.core
                    .messages
                    .fail(format!("Sidecar settings not saved: {e:#}"));
            }
            if retry_now && let Some(library) = &mut self.core.library {
                library.retry_pending_sidecars();
            }
        }
        gap(ui);
        group(ui, "Previews");
        form_row(ui, "Size", |ui| {
            value(ui, &bytes(usage.previews));
        });
        let preview_kinds = usage.preview_kinds;
        if let Some(kinds) = preview_kinds {
            form_row(ui, "", |ui| {
                hint(
                    ui,
                    &format!(
                        "Thumbnails {} · Standard {} · 1:1 {}",
                        bytes(kinds.thumbnails),
                        bytes(kinds.standard),
                        bytes(kinds.one_to_one)
                    ),
                );
            });
        }
        let mut size = self.core.preview_builds.standard_size;
        let auto_px = crate::app::library::preview_build::StandardPreviewSize::Auto
            .resolve(self.core.preview_builds.display_long_edge());
        let size_label = |choice| match choice {
            crate::app::library::preview_build::StandardPreviewSize::Auto => {
                format!("Auto ({auto_px} pixels)")
            }
            crate::app::library::preview_build::StandardPreviewSize::Pixels(px) => {
                format!("{px} pixels")
            }
        };
        form_row(ui, "Standard Preview Size", |ui| {
            crate::app::ui::widgets::named_menu(
                crate::app::ui::widgets::dropdown(ui, "standard-preview-size")
                    .width(160.)
                    .selected_text(size_label(size))
                    .show_ui(ui, |ui| {
                        let auto = crate::app::library::preview_build::StandardPreviewSize::Auto;
                        ui.selectable_value(&mut size, auto, size_label(auto));
                        for choice in crate::app::library::preview_build::STANDARD_SIZES {
                            let choice =
                                crate::app::library::preview_build::StandardPreviewSize::Pixels(
                                    choice,
                                );
                            ui.selectable_value(&mut size, choice, size_label(choice));
                        }
                    }),
                "Standard Preview Size",
            );
        });
        if size != self.core.preview_builds.standard_size {
            self.core.preview_builds.standard_size = size;
            let _ = self.save_session();
        }
        let mut discard = self.core.preview_builds.discard_one_to_one_after;
        form_row(ui, "Discard 1:1 Previews", |ui| {
            let name = |days| {
                crate::app::library::preview_build::DISCARD_CHOICES
                    .iter()
                    .find(|(d, _)| *d == days)
                    .map_or("", |(_, name)| name)
            };
            crate::app::ui::widgets::named_menu(
                crate::app::ui::widgets::dropdown(ui, "discard-one-to-one")
                    .width(160.)
                    .selected_text(name(discard))
                    .show_ui(ui, |ui| {
                        for (days, title) in crate::app::library::preview_build::DISCARD_CHOICES {
                            ui.selectable_value(&mut discard, days, title);
                        }
                    }),
                "Discard 1:1 Previews",
            );
        });
        if discard != self.core.preview_builds.discard_one_to_one_after {
            self.core.preview_builds.discard_one_to_one_after = discard;
            let _ = self.save_session();
            self.expire_previews();
        }
        let mut clear = None;
        form_row(ui, "", |ui| {
            if ui
                .add_enabled(
                    preview_kinds.is_some_and(|k| k.standard > 0),
                    egui::Button::new("Clear Standard Previews"),
                )
                .clicked()
            {
                clear = Some(PreviewKind::Standard);
            }
            if ui
                .add_enabled(
                    preview_kinds.is_some_and(|k| k.one_to_one > 0),
                    egui::Button::new("Clear 1:1 Previews"),
                )
                .clicked()
            {
                clear = Some(PreviewKind::OneToOne);
            }
        });
        form_row(ui, "", |ui| {
            hint(
                ui,
                "Build previews from a photo's menu. Standard previews show in the Library Loupe and while a photo opens in Develop; 1:1 previews let the Loupe zoom to 100% without rendering the RAW.",
            );
        });
        if let Some(kind) = clear {
            self.clear_previews(kind);
            let text: String = match kind {
                PreviewKind::Standard => "Standard previews cleared",
                PreviewKind::OneToOne => "1:1 previews cleared",
            }
            .into();
            self.core.messages.done(text);
            self.preferences.usage.preview_kinds = preview_kinds.map(|kinds| match kind {
                PreviewKind::Standard => crate::catalog::preview_cache::PreviewUsage {
                    standard: 0,
                    ..kinds
                },
                PreviewKind::OneToOne => crate::catalog::preview_cache::PreviewUsage {
                    one_to_one: 0,
                    ..kinds
                },
            });
        }
        gap(ui);
        group(ui, "Decoded images");
        let mut cache_size = (self.core.libraries.decoded.limit() >> 30) as u32;
        let mut field = None;
        form_row(ui, "Cache size limit", |ui| {
            // A typed size applies once entered, so a cache write while typing
            // 128 never trims to 1 GiB.
            field = Some(crate::app::ui::widgets::named(
                ui.add(
                    egui::DragValue::new(&mut cache_size)
                        .range(crate::app::preferences::session::DECODED_CACHE_SIZE_RANGE)
                        .suffix(" GiB")
                        .update_while_editing(false),
                ),
                "Cache size limit",
            ));
        });
        if u64::from(cache_size) << 30 != self.core.libraries.decoded.limit() {
            self.core
                .libraries
                .decoded
                .set_limit(u64::from(cache_size) << 30);
        }
        // A drag changes the size every frame; the session is written once it ends.
        if field.is_some_and(|r| r.drag_stopped() || (r.changed() && !r.dragged())) {
            let _ = self.save_session();
        }
        form_row(ui, "", |ui| {
            hint(
                ui,
                "Keeps decoded RAWs for faster reopening. Shared by all catalogs; default 4 GiB.",
            );
        });
        form_row(ui, "", |ui| {
            hint(
                ui,
                "A smaller limit removes older entries on the next cache write.",
            );
        });
        gap(ui);
        self.folder_locations_block(ui);
        group(ui, "Metadata defaults");
        let defaults = &mut self.preferences.defaults;
        let mut left = false;
        for (label, text) in [
            ("Creator", &mut defaults.creator),
            ("Copyright", &mut defaults.copyright),
        ] {
            form_row(ui, label, |ui| {
                let field = crate::app::ui::widgets::named(
                    ui.add(egui::TextEdit::singleline(text).desired_width(320.)),
                    label,
                );
                if field.changed() {
                    self.preferences.defaults_dirty = true;
                    self.preferences.defaults_failed = false;
                }
                left |= field.lost_focus();
            });
        }
        form_row(ui, "", |ui| {
            hint(
                ui,
                "For photos added from folders, when neither the file nor its sidecar has one.",
            );
        });
        if left {
            self.save_defaults();
        }
        gap(ui);
        group(ui, "Adding photos");
        let import = &mut self.preferences.import;
        form_row(ui, "", |ui| {
            if ui
                .checkbox(&mut import.stack_bursts, "Stack camera bursts")
                .changed()
                && let Err(e) = import.save_in(&crate::environment::data_dir())
            {
                self.core
                    .messages
                    .fail(format!("Preferences not saved: {e:#}"));
            }
        });
        form_row(ui, "", |ui| {
            hint(
                ui,
                "For photos added from folders or by Synchronize Folder: once their files are \
                 read, each burst or bracket their camera numbered or shot in continuous drive \
                 becomes a stack. Photos whose camera says nothing are left alone.",
            );
        });
        form_row(ui, "", |ui| {
            if ui
                .checkbox(
                    &mut import.treat_jpeg_next_to_raw_as_separate,
                    "Treat JPEG files next to raw files as separate photos",
                )
                .changed()
                && let Err(e) = import.save_in(&crate::environment::data_dir())
            {
                self.core
                    .messages
                    .fail(format!("Preferences not saved: {e:#}"));
            }
        });
        form_row(ui, "", |ui| {
            hint(
                ui,
                "When off, a JPEG beside a same-stem RAW is paired as a sidecar and moves, \
                 renames, and trashes with it. Changing this applies to future imports and \
                 Synchronize Folder without changing existing catalog photos automatically.",
            );
        });
        gap(ui);
        self.people_block(ui);
        gap(ui);
        group(ui, "Catalogs");
        form_row(ui, "", |ui| {
            for (kind, label) in [
                (CatalogDialog::Open, "Open…"),
                (CatalogDialog::Create, "New…"),
                (CatalogDialog::ImportLightroom, "Import Lightroom Catalog…"),
            ] {
                if ui.button(label).clicked() {
                    self.catalog_dialog(kind, &ctx);
                }
            }
        });
    }

    /// Finding people for this catalog: the setting, the face models' download, what
    /// was found, and deleting it.
    fn people_block(&mut self, ui: &mut egui::Ui) {
        group(ui, "People");
        let Some(library) = &mut self.core.library else {
            form_row(ui, "", |ui| hint(ui, "For the catalog that is open."));
            return;
        };
        let mut on = library.finds_people();
        let mut changed = false;
        form_row(ui, "", |ui| {
            changed = ui.checkbox(&mut on, "Find people in photos").changed();
        });
        form_row(ui, "", |ui| {
            hint(
                ui,
                "Finds faces in the photos' previews in the background and groups them by \
                 person, on this computer alone; name people in the Library's People view. \
                 Faces stay in this catalog; people's names are keywords, and exports carry \
                 them and the faces named unless Remove Person Info is on.",
            );
        });
        if changed {
            match library.set_finds_people(on) {
                Ok(())
                    if on
                        && !self.core.faces_model.installed()
                        && !self.core.faces_model.busy() =>
                {
                    let (tx, wake) = (self.core.tx.clone(), self.core.wake.clone());
                    self.core.faces_model.install(None, tx, wake);
                }
                Ok(()) => {}
                Err(e) => self
                    .core
                    .messages
                    .fail(format!("Preferences not saved: {e:#}")),
            }
        }
        self.face_models_rows(ui, on);
        let Some(library) = &mut self.core.library else {
            return;
        };
        let mut after_import = library.names_people_after_import();
        let mut asked = false;
        form_row(ui, "", |ui| {
            ui.add_enabled_ui(on, |ui| {
                asked = ui
                    .checkbox(&mut after_import, "Offer to name people after an import")
                    .changed();
            });
        });
        form_row(ui, "", |ui| {
            hint(
                ui,
                "After Import Photos, once the new photos' faces are found, the Library \
                 offers to show just those faces in the People view, ready to name.",
            );
        });
        if asked && let Err(e) = library.set_names_people_after_import(after_import) {
            self.core
                .messages
                .fail(format!("Preferences not saved: {e:#}"));
        }
        let Some(library) = &mut self.core.library else {
            return;
        };
        let model = rawmakase_faces::FACES.key();
        let photos = library
            .session
            .photos()
            .iter()
            .filter(|p| p.master.is_none())
            .count();
        if let Ok((scanned, faces, people)) = library.session.catalog().face_counts(&model) {
            form_row(ui, "Found", |ui| {
                value(
                    ui,
                    &format!(
                        "{} of {} scanned · {} · {}",
                        scanned.min(photos),
                        plural(photos, "photo", "photos"),
                        plural(faces, "face", "faces"),
                        plural(people, "person", "people"),
                    ),
                );
            });
        }
        if self.preferences.delete_faces {
            let mut answer = None;
            form_row(ui, "", |ui| {
                value(ui, "Delete every face and person found in this catalog?");
            });
            form_row(ui, "", |ui| {
                hint(
                    ui,
                    "People's keywords stay, on the photos too. This can't be undone, and \
                     finding people turns off.",
                );
            });
            form_row(ui, "", |ui| {
                if ui.button("Delete Face Data").clicked() {
                    answer = Some(true);
                }
                if ui.button("Cancel").clicked() {
                    answer = Some(false);
                }
            });
            match answer {
                Some(true) => {
                    self.preferences.delete_faces = false;
                    match self.delete_face_data() {
                        Ok(()) => self
                            .core
                            .messages
                            .done("Face data deleted; finding people is off"),
                        Err(e) => self
                            .core
                            .messages
                            .fail(format!("Face data not deleted: {e:#}")),
                    }
                }
                Some(false) => self.preferences.delete_faces = false,
                None => {}
            }
        } else {
            form_row(ui, "", |ui| {
                if ui.button("Delete All Face Data…").clicked() {
                    self.preferences.delete_faces = true;
                }
            });
        }
    }

    /// The face models: their download, and why they stopped finding people.
    fn face_models_rows(&mut self, ui: &mut egui::Ui, on: bool) {
        let failure = self
            .core
            .library
            .as_ref()
            .and_then(|l| l.people_failure())
            .map(str::to_string);
        self.face_pack_rows(ui, on);
        if on {
            self.face_failure_rows(ui, failure.as_deref());
        }
    }

    /// Why the face models stopped finding people, and Try Again, while it is on.
    fn face_failure_rows(&mut self, ui: &mut egui::Ui, failure: Option<&str>) {
        let Some(why) = failure else {
            return;
        };
        let mut retry = false;
        // Wrapped: the reason may name a file and what its graph holds.
        form_row(ui, "", |ui| {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(format!("Stopped: {why}"))
                        .color(theme::palette(ui.ctx()).tone(Tone::TEXT)),
                )
                .wrap(),
            );
        });
        form_row(ui, "", |ui| {
            retry = ui.button("Try Again").clicked();
        });
        if retry && let Some(library) = &mut self.core.library {
            library.resume_finding_people();
        }
    }

    /// The pack's download: under way, failed, or still to do; offered (Download,
    /// Retry) only while finding people is `on`.
    fn face_pack_rows(&mut self, ui: &mut egui::Ui, on: bool) {
        if let Some((fetched, total)) = self.core.faces_model.progress() {
            let mut cancel = false;
            form_row(ui, "Face models", |ui| {
                value(
                    ui,
                    &format!(
                        "Downloading… {} of {} MB",
                        fetched.div_ceil(1_000_000),
                        total.div_ceil(1_000_000)
                    ),
                );
                cancel = ui.button("Cancel").clicked();
            });
            if cancel {
                self.core.faces_model.cancel();
            }
        } else if let Some(why) = self.core.faces_model.failure().map(str::to_string) {
            let mut retry = false;
            form_row(ui, "Face models", |ui| {
                value(ui, &format!("Not downloaded: {why}"));
                if on {
                    retry = ui.button("Retry").clicked();
                }
            });
            if retry {
                let (tx, wake) = (self.core.tx.clone(), self.core.wake.clone());
                self.core.faces_model.install(None, tx, wake);
            }
        } else if !self.core.faces_model.installed() {
            let mut download = false;
            form_row(ui, "Face models", |ui| {
                value(ui, "Not downloaded");
                if on {
                    download = ui.button("Download").clicked();
                }
            });
            if download {
                let (tx, wake) = (self.core.tx.clone(), self.core.wake.clone());
                self.core.faces_model.install(None, tx, wake);
            }
        } else {
            form_row(ui, "Face models", |ui| {
                value(ui, "Downloaded");
            });
        }
        form_row(ui, "", |ui| {
            hint(
                ui,
                "YuNet (MIT) and SFace (Apache-2.0) from OpenCV Zoo, about 39 MB, \
                 downloaded once for this computer.",
            );
        });
    }

    fn profiles_page(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        // First, as in Lightroom's Presets preferences.
        self.raw_defaults_block(ui);
        gap(ui);
        group(ui, "Black & white");
        form_row(ui, "", |ui| {
            let mut auto = self.core.session.first_conversion
                == crate::app::develop::treatment::FirstConversion::AutoMix;
            if ui
                .checkbox(
                    &mut auto,
                    "Apply auto mix when first converting to black and white",
                )
                .changed()
            {
                self.core.session.first_conversion = if auto {
                    crate::app::develop::treatment::FirstConversion::AutoMix
                } else {
                    crate::app::develop::treatment::FirstConversion::KeepMix
                };
                let _ = self.save_session();
            }
        });
        gap(ui);
        let usage = &self.preferences.usage;
        let (cameras, lenses) = (usage.camera_profiles, usage.lens_profiles);
        let presets = self.core.presets.library.presets.len();
        let [profiles_dir, lenses_dir, presets_dir] = import_folders(&self.core.libraries);
        let mut chosen = None;
        let mut luts = false;
        let mut manage = false;
        group(ui, "Camera profiles");
        form_row(ui, "Imported", |ui| {
            value(ui, &plural(cameras, "profile", "profiles"));
        });
        form_row(ui, "", |ui| {
            if ui.button("Import Profiles…").clicked() {
                chosen = Some(FileDialog::CameraProfile);
            }
            if let Some(dir) = &profiles_dir {
                reveal_button(ui, dir);
            }
        });
        // On a row of its own: with the folder's button beside it, the row is too
        // wide where that button is "Show in File Manager".
        form_row(ui, "", |ui| {
            if ui.button("Import LUTs…").clicked() {
                luts = true;
            }
            if ui
                .button("Manage Profiles…")
                .on_hover_text("Rename, regroup or remove imported profiles and LUTs, hide groups from the Profile menu and choose favorites")
                .clicked()
            {
                manage = true;
            }
        });
        gap(ui);
        group(ui, "Lens profiles");
        form_row(ui, "Imported", |ui| {
            value(ui, &plural(lenses, "profile", "profiles"));
        });
        form_row(ui, "", |ui| {
            if ui.button("Import Lens Profiles…").clicked() {
                chosen = Some(FileDialog::LensProfile);
            }
            if let Some(dir) = &lenses_dir {
                reveal_button(ui, dir);
            }
        });
        gap(ui);
        self.lensfun_block(ui);
        gap(ui);
        group(ui, "Develop presets");
        form_row(ui, "Installed", |ui| {
            value(ui, &plural(presets, "preset", "presets"));
        });
        form_row(ui, "", |ui| {
            if ui.button("Import Preset…").clicked() {
                chosen = Some(FileDialog::ImportXmp);
            }
            if let Some(dir) = &presets_dir {
                reveal_button(ui, dir);
            }
        });
        form_row(ui, "", |ui| {
            hint(
                ui,
                "The Setup Assistant finds Lightroom's own profiles and presets on this Mac.",
            );
        });
        if let Some(kind) = chosen {
            self.dialog(kind, &ctx);
            self.preferences.stale = true;
        }
        if luts {
            self.open_lut_import();
            self.preferences.stale = true;
        }
        if manage {
            self.open_profile_manager(&ctx);
            self.preferences.stale = true;
        }
    }

    /// Lensfun's community lens profiles: installed or not, checking for and
    /// installing a newer database, removing it, and Lens Corrections' suggestions.
    fn lensfun_block(&mut self, ui: &mut egui::Ui) {
        use crate::app::develop::lensfun::Job;
        group(ui, "Lensfun profiles");
        let installed = self.core.lensfun.installed();
        let running = self.core.lensfun.running();
        let mut start = None;
        form_row(ui, "Installed", |ui| match &installed {
            Some(m) => value(
                ui,
                &format!(
                    "Version {} · {}",
                    m.date(),
                    plural(m.lenses, "lens", "lenses")
                ),
            ),
            None => value(ui, "Not installed"),
        });
        if let Some(job) = running {
            form_row(ui, "", |ui| {
                match (job, self.core.lensfun.progress()) {
                    (Job::Install, Some((done, total))) if total > 0 => {
                        ui.add(
                            egui::ProgressBar::new(done as f32 / total as f32)
                                .desired_width(160.)
                                .text(format!("{:.1} MB", done as f32 / 1e6)),
                        );
                    }
                    _ => {
                        crate::app::ui::widgets::spinner(ui, 14.);
                    }
                }
                if ui.button("Cancel").clicked() {
                    self.core.lensfun.cancel();
                }
            });
        } else if installed.is_none() {
            form_row(ui, "", |ui| {
                if ui
                    .button(format!(
                        "Download ({:.1} MB)",
                        crate::lensfun_install::ABOUT_MEGABYTES
                    ))
                    .clicked()
                {
                    start = Some(Job::Install);
                }
            });
        } else if self.preferences.lensfun_remove {
            form_row(ui, "", |ui| {
                hint(
                    ui,
                    "Remove Lensfun profiles? Edits that use a Lensfun lens keep their corrections.",
                );
            });
            form_row(ui, "", |ui| {
                if ui.button("Remove").clicked() {
                    start = Some(Job::Remove);
                    self.preferences.lensfun_remove = false;
                }
                if ui.button("Cancel").clicked() {
                    self.preferences.lensfun_remove = false;
                }
            });
        } else {
            form_row(ui, "", |ui| {
                match self.core.lensfun.newer() {
                    Some(newer) => {
                        let [y, m, d, ..] = crate::time::utc(newer);
                        if ui
                            .button(format!("Update to {y:04}-{m:02}-{d:02}"))
                            .clicked()
                        {
                            start = Some(Job::Install);
                        }
                    }
                    None => {
                        if ui.button("Check for Updates").clicked() {
                            start = Some(Job::Check);
                        }
                    }
                }
                if ui.button("Remove…").clicked() {
                    self.preferences.lensfun_remove = true;
                }
                if let Some(dir) = self.core.lensfun.dir() {
                    reveal_button(ui, &dir);
                }
            });
            if self.core.lensfun.up_to_date() {
                form_row(ui, "", |ui| hint(ui, "Up to date"));
            }
        }
        for job in [Job::Install, Job::Check, Job::Remove] {
            if let Some(why) = self.core.lensfun.failure(job) {
                form_row(ui, "", |ui| hint(ui, why));
            }
        }
        form_row(ui, "", |ui| {
            let mut suggest = self.core.lensfun.suggest;
            if ui
                .checkbox(&mut suggest, "Suggest Lensfun profiles in Lens Corrections")
                .changed()
            {
                self.core.lensfun.suggest = suggest;
                let _ = self.save_session();
            }
        });
        form_row(ui, "", |ui| {
            hint(
                ui,
                "Community lens profiles, downloaded from Lensfun on request; never applied unless you choose one. Edits keep a copy of the calibration they use.",
            );
        });
        form_row(
            ui,
            "",
            crate::app::develop::panels::inspector::lensfun_terms,
        );
        if let Some(job) = start {
            self.core
                .lensfun
                .start(job, self.core.tx.clone(), self.core.wake.clone());
        }
    }

    fn performance_page(&mut self, ui: &mut egui::Ui) {
        group(ui, "Decoded photo cache");
        let (entries, size) = self.preferences.usage.decode_cache;
        let dir = self.core.libraries.decoded.dir();
        let folder = self.core.libraries.decoded.folder();
        form_row(ui, "Location", |ui| path_value(ui, &dir));
        form_row(ui, "Size", |ui| {
            value(
                ui,
                &format!(
                    "{} of {} GiB · {}",
                    bytes(size),
                    self.core.libraries.decoded.limit() >> 30,
                    plural(entries, "photo", "photos")
                ),
            );
        });
        let (ai_entries, ai_size) = self.preferences.usage.ai_cache;
        form_row(ui, "AI Denoise", |ui| {
            value(
                ui,
                &format!(
                    "{} of {} GiB · {}",
                    bytes(ai_size),
                    self.ai_denoise_cache().limit() >> 30,
                    plural(ai_entries, "result", "results")
                ),
            );
        });
        let (upscale_entries, upscale_size) = self.preferences.usage.ai_upscale_cache;
        form_row(ui, "AI Upscale", |ui| {
            value(
                ui,
                &format!(
                    "{} of {} GiB · {}",
                    bytes(upscale_size),
                    self.ai_upscale_cache().limit() >> 30,
                    plural(upscale_entries, "result", "results")
                ),
            );
        });
        let (mut purge, mut choose, mut default) = (false, false, false);
        form_row(ui, "", |ui| {
            choose = ui.button("Choose Folder…").clicked();
            default = ui
                .add_enabled(folder.is_some(), egui::Button::new("Use Default"))
                .clicked();
        });
        form_row(ui, "", |ui| {
            purge = ui
                .add_enabled(
                    entries + ai_entries + upscale_entries > 0,
                    egui::Button::new("Purge Cache"),
                )
                .clicked();
            reveal_button(ui, &dir);
        });
        if let Some(folder) = folder.as_deref().filter(|f| !f.is_dir()) {
            form_row(ui, "", |ui| {
                hint(
                    ui,
                    &format!(
                        "{} is not available, so photos are not cached until it is.",
                        pretty_path(folder)
                    ),
                );
            });
        }
        form_row(ui, "", |ui| {
            hint(
                ui,
                "Reopening a photo skips decoding while it is cached. Choose a folder on another drive to save space on this one; moving the cache removes the decoded copies in the old location. Purging only removes decoded copies, never photos or edits.",
            );
        });
        if purge {
            let removed = self.core.libraries.decoded.purge();
            let denoised = self.ai_denoise_cache().purge();
            let upscaled = self.ai_upscale_cache().purge();
            self.core.messages.done(format!(
                "Purged {}, {} and {} from the cache",
                plural(removed, "photo", "photos"),
                plural(denoised, "AI Denoise result", "AI Denoise results"),
                plural(upscaled, "AI Upscale result", "AI Upscale results")
            ));
            self.measure_usage();
        }
        if choose {
            self.dialog(FileDialog::DecodeCacheFolder, &ui.ctx().clone());
        }
        if default {
            self.move_decode_cache(None);
        }
        if crate::ai_denoise::neural_engine_offered() {
            gap(ui);
            group(ui, "AI Denoise");
            form_row(ui, "", |ui| {
                let mut on = self.core.ai_denoise().neural_engine();
                if ui.checkbox(&mut on, "Use the Neural Engine").changed() {
                    self.core.ai_denoise().set_neural_engine(on);
                    let _ = self.save_session();
                }
            });
            form_row(ui, "", |ui| {
                hint(
                    ui,
                    "Runs AI Denoise on this Mac's Neural Engine instead of the GPU: faster, in half precision. The first time, RAWmakase converts the AI Denoise model for it, in a few seconds. Photos denoised before are denoised again.",
                );
            });
        }
        gap(ui);
        group(ui, "Thumbnail cache");
        let thumbnail_budget = crate::catalog_environment::previews().thumbnail_budget();
        let mut budget = thumbnail_budget;
        form_row(ui, "Size limit", |ui| {
            crate::app::ui::widgets::named_menu(
                crate::app::ui::widgets::dropdown(ui, "thumbnail-cache-size")
                    .width(120.)
                    .selected_text(bytes(budget))
                    .show_ui(ui, |ui| {
                        // A size saved by another release, not offered here, stays
                        // until another is chosen.
                        let offered =
                            session::THUMBNAIL_CACHE_SIZES.map(|mib| u64::from(mib) << 20);
                        if !offered.contains(&thumbnail_budget) {
                            ui.selectable_value(
                                &mut budget,
                                thumbnail_budget,
                                bytes(thumbnail_budget),
                            );
                        }
                        for choice in offered {
                            ui.selectable_value(&mut budget, choice, bytes(choice));
                        }
                    }),
                "Thumbnail cache size limit",
            );
        });
        form_row(ui, "", |ui| {
            hint(
                ui,
                "The Library's thumbnails are kept up to this size, the least recently shown going first; one shown again is made again from its photo. For a large catalog on a network drive, choose more.",
            );
        });
        if budget != thumbnail_budget {
            crate::catalog_environment::previews().set_thumbnail_budget(budget);
            let _ = self.save_session();
            if budget < thumbnail_budget {
                // Opening a writer prunes to the budget. Give the freed space
                // back to the disk, off the UI thread: for gigabytes that takes
                // a minute or more. Each step is its own write, so quitting
                // meanwhile loses nothing; what is left is given back by later
                // prunes. Nothing waits for this thread, and a failure leaves the
                // file as large as it was.
                std::thread::spawn(|| {
                    if let Ok(mut cache) = crate::catalog_environment::previews().open_writer() {
                        let _ = cache.release_free_space();
                    }
                });
            }
        }
    }
    /// Caches decoded images in `folder`, or the default directory for `None`,
    /// and removes those in the old location: moving is usually meant to free
    /// that drive. A folder that cannot be written keeps the cache where it is.
    pub(in crate::app) fn move_decode_cache(&mut self, folder: Option<PathBuf>) {
        // Validate every cache destination before moving any cache so a blocked
        // AI Denoise or AI Upscale subfolder never leaves a mismatched shared
        // folder saved in the session.
        let check = self
            .core
            .libraries
            .decoded
            .check_relocate(folder.as_deref())
            .and_then(|()| self.ai_denoise_cache().check_relocate(folder.as_deref()))
            .and_then(|()| self.ai_upscale_cache().check_relocate(folder.as_deref()));
        if let Err(e) = check {
            self.core
                .messages
                .fail(format!("The cache can't be moved there: {e}"));
            return;
        }
        let previous = self.core.libraries.decoded.folder();
        let removed = match self.core.libraries.decoded.relocate(folder.as_deref()) {
            Ok(removed) => removed,
            Err(e) => {
                self.core
                    .messages
                    .fail(format!("The cache can't be moved there: {e}"));
                return;
            }
        };
        // AI Denoise's and AI Upscale's results follow, each in a subfolder of its own.
        let mut partial_failure = None;
        if let Err(e) = self.ai_denoise_cache().relocate(folder.as_deref()) {
            partial_failure = Some(format!(
                "AI Denoise results stay in {}: {e}",
                self.ai_denoise_cache().dir().display()
            ));
        }
        if partial_failure.is_none()
            && let Err(e) = self.ai_upscale_cache().relocate(folder.as_deref())
        {
            partial_failure = Some(format!(
                "AI Upscale results stay in {}: {e}",
                self.ai_upscale_cache().dir().display()
            ));
        }
        if let Some(why) = partial_failure {
            // Keep the active cache directories and saved preference aligned.
            self.core.libraries.decoded.set_folder(previous.as_deref());
            self.ai_denoise_cache().set_folder(previous.as_deref());
            self.ai_upscale_cache().set_folder(previous.as_deref());
            self.core.messages.fail(why);
            self.measure_usage();
            return;
        }
        let saved = self.save_session();
        let moved = match &saved {
            Ok(()) if removed > 0 => format!(
                "Photos are now cached in {}; {} removed from the old location",
                self.core.libraries.decoded.dir().display(),
                plural(removed, "decoded photo", "decoded photos")
            ),
            Ok(()) => format!(
                "Photos are now cached in {}",
                self.core.libraries.decoded.dir().display()
            ),
            Err(e) => format!("Cache folder not saved: {e:#}"),
        };
        if saved.is_ok() {
            self.core.messages.done(moved);
        } else {
            self.core.messages.fail(moved);
        }
        self.measure_usage();
    }

    fn display_page(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        // Match all three pickers on this page: 220 pt normally, shrinking
        // together on narrow zoomed windows so their right edges still align.
        let dropdown_width =
            (ui.available_width() - 150. - ui.spacing().item_spacing.x).clamp(120., 220.);
        group(ui, "Interface");
        let choices = self.themes.choices();
        let name = |file: &Option<String>| match file {
            None => "RAWmakase".to_string(),
            Some(file) => choices.iter().find(|(f, _)| f == file).map_or_else(
                || fastframe_theme::display_name(file).to_string(),
                |(_, n)| n.clone(),
            ),
        };
        let selected = self.themes.selected();
        let mut chosen = selected.clone();
        form_row(ui, "Theme", |ui| {
            crate::app::ui::widgets::named_menu(
                crate::app::ui::widgets::dropdown(ui, "interface-theme")
                    .width(dropdown_width)
                    .selected_text(name(&chosen))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut chosen, None, "RAWmakase");
                        for (file, label) in &choices {
                            ui.selectable_value(&mut chosen, Some(file.clone()), label);
                        }
                    }),
                "Theme",
            );
        });
        // On its own row: beside the picker it is wider than the page.
        form_row(ui, "", |ui| {
            reveal_button(ui, &crate::app::ui::theme::Themes::folder())
        });
        form_row(ui, "", |ui| {
            hint(
                ui,
                &self.themes.status().unwrap_or_else(|| {
                    "Palette files in the themes folder are listed here. On Omarchy the desktop's theme is followed until you choose another.".into()
                }),
            );
        });
        if chosen != selected {
            self.themes.choose(chosen);
            let _ = self.save_session();
        }
        ui.add_space(space::XS);
        let current_scale = self.ui_scale.choice();
        let mut scale = current_scale;
        let desktop_pct = (self.ui_scale.desktop_scale() * 100.).round() as u32;
        let scale_label = |choice| match choice {
            crate::session::InterfaceScale::Auto if desktop_pct != 100 => {
                format!("Auto ({desktop_pct}%)")
            }
            crate::session::InterfaceScale::Auto => "Auto".to_string(),
            crate::session::InterfaceScale::Percent(pct) => format!("{pct}%"),
        };
        let mut picked = false;
        form_row(ui, "Scale", |ui| {
            crate::app::ui::widgets::named_menu(
                crate::app::ui::widgets::dropdown(ui, "interface-scale")
                    .width(dropdown_width)
                    .selected_text(scale_label(scale))
                    .show_ui(ui, |ui| {
                        let auto = crate::session::InterfaceScale::Auto;
                        picked |= ui
                            .selectable_value(&mut scale, auto, scale_label(auto))
                            .clicked();
                        for pct in crate::session::INTERFACE_SCALES {
                            let choice = crate::session::InterfaceScale::Percent(pct);
                            picked |= ui
                                .selectable_value(&mut scale, choice, scale_label(choice))
                                .clicked();
                        }
                    }),
                "Scale",
            );
        });
        form_row(ui, "", |ui| {
            hint(
                ui,
                if cfg!(all(unix, not(target_os = "macos"))) {
                    "Scales the interface on top of your display's DPI scaling. Auto follows the desktop's text size on Wayland."
                } else {
                    "Scales the interface on top of your display's scaling. Auto matches your system display scaling."
                },
            );
        });
        if picked || scale != current_scale {
            const SCALE_SAVE_FAILURE: &str = "Interface scale not saved:";
            if scale != current_scale {
                self.ui_scale.choose(scale, &ctx);
            }
            match self.save_session() {
                Ok(()) => {
                    let had_failure = self
                        .core
                        .messages
                        .entries()
                        .iter()
                        .any(|entry| entry.text.starts_with(SCALE_SAVE_FAILURE))
                        || self.core.messages.line().starts_with(SCALE_SAVE_FAILURE);
                    self.core
                        .messages
                        .dismiss(|entry| entry.text.starts_with(SCALE_SAVE_FAILURE));
                    if had_failure {
                        self.core.messages.done("Interface scale saved");
                    }
                }
                Err(error) => {
                    self.core
                        .messages
                        .fail(format!("{SCALE_SAVE_FAILURE} {error:#}"));
                }
            }
        }
        gap(ui);
        // Lightroom's Interface › Background: the color behind the photo in
        // Develop and the Loupe, also chosen with a right click there.
        group(ui, "Background");
        let mut backdrop = self.view.backdrop;
        form_row(ui, "Fill Color", |ui| {
            crate::app::ui::widgets::named_menu(
                crate::app::ui::widgets::dropdown(ui, "backdrop-fill")
                    .width(dropdown_width)
                    .selected_text(backdrop.label())
                    .show_ui(ui, |ui| {
                        for choice in crate::app::view::backdrop::Backdrop::ALL {
                            ui.selectable_value(&mut backdrop, choice, choice.label());
                        }
                    }),
                "Fill Color",
            );
        });
        form_row(ui, "", |ui| {
            hint(
                ui,
                "Behind the photo in Develop and the Loupe. Default follows the theme. Right-click around the photo to change it there.",
            );
        });
        self.set_backdrop(backdrop);
        gap(ui);
        group(ui, "Monitor profile");
        use crate::app::preferences::monitor::MonitorProfile;
        let monitor = self.view.monitor.clone();
        form_row(ui, "Profile", |ui| {
            value(
                ui,
                &crate::app::preferences::monitor::describe(
                    &monitor,
                    self.view.system_display.display(),
                ),
            )
        });
        let mut choose = false;
        let mut chosen = None;
        form_row(ui, "", |ui| {
            ui.horizontal_wrapped(|ui| {
                choose = ui.button("Choose Profile…").clicked();
                for (choice, label) in [
                    (MonitorProfile::System, "Use System Profile"),
                    (MonitorProfile::Srgb, "Use sRGB"),
                ] {
                    if ui
                        .add_enabled(monitor != choice, egui::Button::new(label))
                        .clicked()
                    {
                        chosen = Some(choice);
                    }
                }
            });
        });
        form_row(ui, "", |ui| {
            hint(
                ui,
                if cfg!(target_os = "macos") {
                    "The system profile lets macOS match colors to the current display. A chosen profile, or sRGB for a display set to sRGB, is applied instead with no matching by macOS."
                } else if cfg!(windows) {
                    "The system profile is the one Windows assigns to the display the window is on, unless Windows manages color itself. Choose another ICC profile, or sRGB for a display set to sRGB."
                } else {
                    "The system profile is not read on Linux yet, so photos are shown as sRGB. Choose your display's calibrated ICC profile."
                },
            );
        });
        if choose {
            self.dialog(FileDialog::MonitorProfile, &ctx);
        }
        if let Some(choice) = chosen {
            self.view.monitor = choice;
            let _ = self.save_session();
            self.schedule();
        }
    }
}

/// The room between a card's edge and what it holds.
const CARD_INSET: f32 = space::XL;
const CARD_PAD: f32 = 10.;

/// A card under way: its background, drawn once its rows are known.
#[derive(Clone, Copy)]
struct OpenCard {
    layer: egui::LayerId,
    clip: egui::Rect,
    background: egui::layers::ShapeIdx,
    x: egui::Rangef,
    top: f32,
}
fn card_id() -> egui::Id {
    egui::Id::new("preferences-open-card")
}

/// Lays out a page as titled cards: each [`group`] starts one, which the next
/// group, a [`gap`] or the page's end closes. The page's rows sit inset in
/// the cards.
pub(in crate::app) fn cards(ui: &mut egui::Ui, page: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .inner_margin(egui::Margin {
            left: CARD_INSET as i8,
            right: CARD_INSET as i8 + 4,
            top: 0,
            bottom: 12,
        })
        .show(ui, |ui| {
            page(ui);
            close_card(ui);
        });
}
/// A section's title, and the card its rows sit on.
pub(in crate::app) fn group(ui: &mut egui::Ui, title: &str) {
    close_card(ui);
    // Over the card's edge, in line with the page's title.
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.), Sense::hover());
    ui.painter().text(
        egui::pos2(rect.left() - CARD_INSET + 2., rect.center().y),
        egui::Align2::LEFT_CENTER,
        title,
        egui::FontId::proportional(text::LABEL),
        theme::palette(ui.ctx()).tone(Tone::SOFT),
    );
    let top = rect.bottom() + 6.;
    let card = OpenCard {
        layer: ui.layer_id(),
        clip: ui.clip_rect(),
        background: ui.painter().add(egui::Shape::Noop),
        x: ui.max_rect().x_range().expand(CARD_INSET),
        top,
    };
    ui.ctx().data_mut(|d| d.insert_temp(card_id(), card));
    ui.add_space(space::S + CARD_PAD - ui.spacing().item_spacing.y);
}
/// The space between sections; it ends the open card.
pub(in crate::app) fn gap(ui: &mut egui::Ui) {
    close_card(ui);
    ui.add_space(space::XL);
}
fn close_card(ui: &mut egui::Ui) {
    let Some(card) = ui.ctx().data_mut(|d| {
        let card = d.get_temp::<OpenCard>(card_id());
        d.remove::<OpenCard>(card_id());
        card
    }) else {
        return;
    };
    let palette = theme::palette(ui.ctx());
    let bottom = ui.cursor().top() - ui.spacing().item_spacing.y + CARD_PAD;
    let rect = egui::Rect::from_x_y_ranges(card.x, card.top..=bottom);
    egui::Painter::new(ui.ctx().clone(), card.layer, card.clip).set(
        card.background,
        egui::epaint::RectShape::new(
            rect,
            8.,
            palette.tone(Tone::CARD),
            Stroke::new(1., palette.tone(Tone::RAISED)),
            egui::StrokeKind::Inside,
        ),
    );
    ui.add_space(CARD_PAD);
}
fn value(ui: &mut egui::Ui, text: &str) {
    ui.add(
        egui::Label::new(
            egui::RichText::new(text).color(theme::palette(ui.ctx()).tone(Tone::TEXT)),
        )
        .truncate(),
    );
}
fn path_value(ui: &mut egui::Ui, path: &Path) {
    ui.add(
        egui::Label::new(
            egui::RichText::new(pretty_path(path)).color(theme::palette(ui.ctx()).tone(Tone::TEXT)),
        )
        .truncate(),
    )
    .on_hover_text(path.display().to_string());
}
pub(in crate::app) fn hint(ui: &mut egui::Ui, text: &str) {
    ui.add(
        egui::Label::new(
            egui::RichText::new(text)
                .size(text::LABEL)
                .color(theme::palette(ui.ctx()).tone(Tone::MUTED)),
        )
        .wrap(),
    );
}
fn reveal_button(ui: &mut egui::Ui, path: &Path) {
    let exists = path.exists();
    if ui
        .add_enabled(exists, egui::Button::new(crate::platform::reveal::LABEL))
        .clicked()
    {
        let _ = crate::platform::reveal::reveal(path);
    }
}
/// The workspace bar's Preferences button: a gear in a 28 px slot.
pub(in crate::app) fn gear_button(ui: &mut egui::Ui) -> egui::Response {
    let palette = theme::palette(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(28.), Sense::click());
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, radius::CONTROL, palette.tone(Tone::FIELD));
    }
    let color = palette.tone(if response.hovered() {
        Tone::STRONG
    } else {
        Tone::LABEL
    });
    crate::app::ui::icons::paint_at(
        ui.painter(),
        crate::app::ui::icons::Icon::Settings,
        rect.center(),
        15.,
        color,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoded_cache_preference_is_loaded_and_saved_with_the_session() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        let session = crate::app::preferences::session::Session {
            decoded_cache_size_gib: Some(32),
            ..Default::default()
        };
        let mut e = Editor::with_context(&egui::Context::default(), None, session, None);
        e.core.session.set_file(Some(path.clone()));
        assert_eq!(e.core.libraries.decoded.limit(), 32 << 30);
        e.core.libraries.decoded.set_limit(1 << 50);
        e.save_session().unwrap();
        let saved: crate::app::preferences::session::Session =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(saved.decoded_cache_size_gib(), 1_048_576);
    }

    /// Issue 609: decoded images can move to another drive. The old location's
    /// entries go, the choice reaches the workers' cache and survives a restart,
    /// and Use Default moves them back.
    #[test]
    fn the_decoded_cache_moves_to_a_chosen_folder_and_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        let ctx = egui::Context::default();
        let mut e = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        e.core.session.set_file(Some(path.clone()));
        // Set, not relocated: relocating would purge the user's real caches.
        let old = dir.path().join("old");
        e.core.libraries.decoded.set_folder(Some(&old));
        e.ai_denoise_cache().set_folder(Some(&old));
        e.ai_upscale_cache().set_folder(Some(&old));
        std::fs::create_dir(&old).unwrap();
        std::fs::create_dir(e.core.libraries.decoded.dir()).unwrap();
        let entry = e
            .core
            .libraries
            .decoded
            .dir()
            .join("0123456789abcdef.decoded");
        std::fs::write(&entry, "pixels").unwrap();
        let worker = e.core.libraries.decoded.clone();
        let chosen = dir.path().join("other drive");
        std::fs::create_dir(&chosen).unwrap();
        e.move_decode_cache(Some(chosen.clone()));
        assert!(!entry.exists(), "{}", e.core.messages.line());
        assert_eq!(
            worker.dir(),
            chosen.join(crate::decode_cache::CHOSEN_SUBFOLDER)
        );
        let saved: crate::app::preferences::session::Session =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            saved.decoded_cache_folder.as_deref(),
            Some(chosen.as_path())
        );
        let restarted = Editor::with_context(&ctx, None, saved, None);
        assert_eq!(restarted.core.libraries.decoded.dir(), worker.dir());

        // Moving back purges only the chosen folder, never the default one.
        e.move_decode_cache(None);
        assert_eq!(worker.folder(), None);
        let saved: crate::app::preferences::session::Session =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved.decoded_cache_folder, None);
    }

    /// A folder that cannot be written keeps the cache, and its entries, where
    /// they are.
    #[test]
    fn an_unwritable_cache_folder_keeps_the_cache_where_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let mut e = Editor::with_context(
            &egui::Context::default(),
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        let current = dir.path().join("current");
        std::fs::create_dir(&current).unwrap();
        e.core.libraries.decoded.set_folder(Some(&current));
        e.ai_denoise_cache().set_folder(Some(&current));
        e.ai_upscale_cache().set_folder(Some(&current));
        e.move_decode_cache(Some(dir.path().join("missing")));
        assert_eq!(e.core.libraries.decoded.folder(), Some(current.clone()));
        assert!(
            e.core.messages.line().contains("can't be moved"),
            "{}",
            e.core.messages.line()
        );

        // If the chosen folder has a regular file colliding with the AI Upscale
        // subfolder, none of the caches move and the broken folder is not saved.
        let blocked = dir.path().join("blocked");
        std::fs::create_dir(&blocked).unwrap();
        std::fs::write(blocked.join("RAWmakase AI Upscale"), b"not a dir").unwrap();
        let prev_upscale_dir = e.ai_upscale_cache().dir();
        e.move_decode_cache(Some(blocked));
        assert_eq!(e.core.libraries.decoded.folder(), Some(current));
        assert_eq!(e.ai_upscale_cache().dir(), prev_upscale_dir);
        assert!(
            e.core.messages.line().contains("can't be moved"),
            "{}",
            e.core.messages.line()
        );
    }

    #[test]
    fn a_cache_size_applies_once_entered_and_is_saved_once_a_drag_ends() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        let ctx = egui::Context::default();
        let mut e = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        e.core.session.set_file(Some(path.clone()));
        e.onboarding.visible = false;
        e.preferences.open = true;
        e.preferences.tab = Tab::Catalog;
        let frame = |e: &mut Editor, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(1600., 1000.),
                )),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| e.preferences_window(ui.ctx()));
            out.textures_delta.clear();
            out.shapes
        };
        let saved = || {
            std::fs::read(&path).ok().map(|bytes| {
                serde_json::from_slice::<crate::app::preferences::session::Session>(&bytes)
                    .unwrap()
                    .decoded_cache_size_gib()
            })
        };
        let mut field = None;
        for _ in 0..3 {
            field = frame(&mut e, vec![])
                .into_iter()
                .find_map(|s| match s.shape {
                    egui::Shape::Text(t) if t.galley.text().contains("GiB") => {
                        Some(t.visual_bounding_rect().center())
                    }
                    _ => None,
                });
        }
        let pos = field.expect("the cache size field is shown");
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(&mut e, vec![egui::Event::PointerMoved(pos), button(true)]);
        frame(&mut e, vec![button(false)]);
        frame(&mut e, vec![]);
        // Part way through typing 128, neither 1 GiB nor 12 GiB evicts or is saved.
        for text in ["1", "2"] {
            frame(&mut e, vec![egui::Event::Text(text.into())]);
            assert_eq!(e.core.libraries.decoded.limit(), 4 << 30);
            assert!(saved().is_none_or(|size| size == 4));
        }
        frame(&mut e, vec![egui::Event::Text("8".into())]);
        frame(
            &mut e,
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            }],
        );
        frame(&mut e, vec![]);
        assert_eq!(e.core.libraries.decoded.limit(), 128 << 30);
        assert_eq!(saved(), Some(128));
        // A drag applies as it goes and is saved when released.
        frame(&mut e, vec![egui::Event::PointerMoved(pos), button(true)]);
        for x in 1..=10 {
            let to = pos + Vec2::new(x as f32 * 5., 0.);
            frame(&mut e, vec![egui::Event::PointerMoved(to)]);
        }
        let dragged = e.core.libraries.decoded.limit() >> 30;
        assert!(dragged > 128);
        assert_eq!(saved(), Some(128));
        frame(
            &mut e,
            vec![egui::Event::PointerButton {
                pos: pos + Vec2::new(50., 0.),
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Default::default(),
            }],
        );
        assert_eq!(saved(), Some(dragged as u32));
    }

    /// What a page paints past the right edge it is clipped to: text or
    /// controls cut off by the window.
    fn cut_off(tab: Tab) -> Vec<String> {
        cut_off_in(tab, |_| {})
    }
    fn cut_off_in(tab: Tab, prepare: impl FnOnce(&mut Editor)) -> Vec<String> {
        let ctx = egui::Context::default();
        let mut e = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        prepare(&mut e);
        e.onboarding.visible = false;
        e.preferences.open = true;
        e.preferences.tab = tab;
        let input = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                Vec2::new(1600., 1000.),
            )),
            ..Default::default()
        };
        let mut shapes = Vec::new();
        for _ in 0..3 {
            let mut out = ctx.run_ui(input(), |ui| e.preferences_window(ui.ctx()));
            out.textures_delta.clear();
            shapes = out.shapes;
        }
        shapes
            .into_iter()
            .filter(|s| s.shape.visual_bounding_rect().right() > s.clip_rect.right() + 0.5)
            .map(|s| match s.shape {
                egui::Shape::Text(text) => text.galley.text().to_string(),
                shape => format!("{:?}", shape.visual_bounding_rect()),
            })
            .collect()
    }

    #[test]
    fn no_preferences_page_cuts_off_its_contents() {
        for tab in Tab::ALL {
            assert_eq!(cut_off(tab), Vec::<String>::new(), "{}", tab.title());
        }
        // Extensions with one loaded: its page, settings, commands and panel
        // (whose program can't start here, which the page says).
        let dir = tempfile::tempdir().unwrap();
        let shown = cut_off_in(Tab::Extensions, |e| {
            e.core.extensions = crate::app::extensions::Host::with_example_for_tests(dir.path());
        });
        assert_eq!(shown, Vec::<String>::new(), "Extensions with one loaded");
        // The example's own page, each of its tabs.
        use crate::app::extensions::Section;
        for section in [Section::Settings, Section::Commands, Section::About] {
            let shown = cut_off_in(Tab::Extensions, |e| {
                e.core.extensions =
                    crate::app::extensions::Host::with_example_for_tests(dir.path());
                e.extension_page.select("dev.rawmakase.example");
                e.extension_page.show(section);
            });
            assert_eq!(shown, Vec::<String>::new(), "the example's {section:?}");
        }
        // Catalog page with a catalog open (including Metadata sidecars and pending writes).
        let catalog_dir = tempfile::tempdir().unwrap();
        let catalog_path = catalog_dir.path().join("test.rawmakase");
        crate::catalog::Catalog::create(&catalog_path).unwrap();
        let shown = cut_off_in(Tab::Catalog, |e| {
            let mut lib =
                crate::app::library::Library::load(&catalog_path, e.context.clone()).unwrap();
            lib.set_sidecar_settings(crate::catalog::SidecarSettings {
                auto_write: true,
                write_develop: true,
                naming: crate::catalog::SidecarNaming::FullExtension,
            })
            .unwrap();
            lib.sidecar_writer_mut_for_tests()
                .set_deferred_count_for_tests(3);
            e.set_library(lib);
        });
        assert_eq!(shown, Vec::<String>::new(), "Catalog with sidecars");
    }

    #[test]
    fn preferences_catalog_sidecars_alignment() {
        use egui::accesskit::Role;
        let dir = tempfile::tempdir().unwrap();
        let catalog_path = dir.path().join("test.rawmakase");
        crate::catalog::Catalog::create(&catalog_path).unwrap();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        ctx.all_styles_mut(|s| s.animation_time = 0.);
        let mut e = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        let mut lib = crate::app::library::Library::load(&catalog_path, ctx.clone()).unwrap();
        lib.set_sidecar_settings(crate::catalog::SidecarSettings {
            auto_write: true,
            write_develop: true,
            naming: crate::catalog::SidecarNaming::FullExtension,
        })
        .unwrap();
        lib.sidecar_writer_mut_for_tests()
            .set_deferred_count_for_tests(3);
        e.set_library(lib);
        e.onboarding.visible = false;
        e.preferences.open = true;
        e.preferences.tab = Tab::Catalog;
        e.preferences.scroll_for_tests = Some(360.);
        let input = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                Vec2::new(1100., 950.),
            )),
            ..Default::default()
        };
        let mut update = None;
        let mut shapes = Vec::new();
        for _ in 0..3 {
            let mut out = ctx.run_ui(input(), |ui| e.preferences_window(ui.ctx()));
            out.textures_delta.clear();
            update = out.platform_output.accesskit_update;
            shapes = out.shapes;
        }
        let update = update.expect("accesskit enabled");
        let find = |role: Option<Role>, text: &str| {
            update
                .nodes
                .iter()
                .map(|(_, n)| n)
                .find(|n| {
                    role.is_none_or(|r| n.role() == r)
                        && (n.label() == Some(text) || n.value() == Some(text))
                })
                .cloned()
                .unwrap_or_else(|| panic!("no node matching {role:?} {text:?}"))
        };
        let text_rect = |text: &str| {
            shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == text => {
                        Some(t.visual_bounding_rect())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("no text shape {text:?}"))
        };
        let label_naming = text_rect("New sidecar names");
        let combo_naming = find(Some(Role::ComboBox), "New sidecar names");
        let label_pending = text_rect("Pending writes");
        let pending_value = text_rect("3 photos deferred (offline or failed)");
        let retry_btn = find(Some(Role::Button), "Retry Now");
        let checkbox = find(
            Some(Role::CheckBox),
            "Automatically write changes to XMP sidecars",
        );
        let develop_checkbox = find(
            Some(Role::CheckBox),
            "Include Develop settings in XMP sidecars",
        );

        let mid_y = |n: &egui::accesskit::Node| {
            let b = n.bounds().expect("bounds");
            ((b.y0 + b.y1) / 2.) as f32
        };
        assert!(
            (label_naming.center().y - mid_y(&combo_naming)).abs() < 2.0,
            "New sidecar names label at {}, dropdown at {}",
            label_naming.center().y,
            mid_y(&combo_naming)
        );
        assert!(
            (label_pending.center().y - mid_y(&retry_btn)).abs() < 2.0,
            "Pending writes label at {}, Retry Now button at {}",
            label_pending.center().y,
            mid_y(&retry_btn)
        );
        assert!(
            (pending_value.center().y - mid_y(&retry_btn)).abs() < 2.0,
            "Pending writes value at {}, Retry Now button at {}",
            pending_value.center().y,
            mid_y(&retry_btn)
        );
        let x0 = |n: &egui::accesskit::Node| n.bounds().expect("bounds").x0 as f32;
        assert!(
            (x0(&checkbox) - x0(&combo_naming)).abs() < 2.0,
            "checkbox left {} vs dropdown left {}",
            x0(&checkbox),
            x0(&combo_naming)
        );
        assert!(
            (x0(&develop_checkbox) - x0(&combo_naming)).abs() < 2.0,
            "develop checkbox left {} vs dropdown left {}",
            x0(&develop_checkbox),
            x0(&combo_naming)
        );
        assert!(
            (pending_value.left() - x0(&combo_naming)).abs() < 2.0,
            "pending value left {} vs dropdown left {}",
            pending_value.left(),
            x0(&combo_naming)
        );
    }
    /// Preferences > General > Develop's HDR highlights, off as by default and on.
    #[test]
    #[cfg(windows)]
    fn shots_of_the_hdr_highlights_preference() {
        for (name, on) in [
            ("preferences-general-hdr-highlights", false),
            ("preferences-general-hdr-highlights-on", true),
        ] {
            crate::app::ui::shots::shot(
                name,
                Vec2::new(1100., 900.),
                move |e, _| {
                    e.core.session.hdr_limit_to_display = on;
                    e.preferences.scroll_for_tests = Some(620.);
                    e.onboarding.visible = false;
                    e.open_preferences(Tab::General);
                },
                |e, ctx| {
                    e.preferences_window(ctx);
                },
            );
        }
    }

    /// Visual shots of the HDR-to-SDR rendition preference in Preferences > General >
    /// Develop, in both `HDR-off` and `Camera Raw` states.
    #[test]
    fn shots_of_sdr_rendition_preference() {
        use crate::model::hdr::SdrRenditionMode;
        for (name, mode) in [
            ("preferences-general-sdr-hdr-off", SdrRenditionMode::HdrOff),
            (
                "preferences-general-sdr-camera-raw",
                SdrRenditionMode::CameraRaw,
            ),
        ] {
            crate::app::ui::shots::shot(
                name,
                Vec2::new(1100., 900.),
                move |e, _| {
                    e.view.remember_aspect = true;
                    e.core.session.sdr_rendition = mode;
                    e.preferences.scroll_for_tests = Some(330.);
                    e.onboarding.visible = false;
                    e.open_preferences(Tab::General);
                },
                |e, ctx| {
                    e.preferences_window(ctx);
                },
            );
        }
    }

    /// Preferences > General > Develop's Slow edits, off as by default and on.
    #[test]
    fn shots_of_the_slow_edits_preference() {
        for (name, on) in [
            ("preferences-general-slow-edits", false),
            ("preferences-general-slow-edits-on", true),
        ] {
            crate::app::ui::shots::shot(
                name,
                Vec2::new(1100., 900.),
                move |e, _| {
                    e.core.session.draft_previews = on;
                    e.preferences.scroll_for_tests = Some(480.);
                    e.onboarding.visible = false;
                    e.open_preferences(Tab::General);
                },
                |e, ctx| {
                    e.preferences_window(ctx);
                },
            );
        }
    }

    /// The Preferences pages with drop-downs, for `RAWMAKASE_UI_SHOTS`
    /// ([`crate::app::ui::shots`]): General with Crop's remembered aspect on,
    /// Catalog's previews, Performance's thumbnail cache, Display's theme,
    /// Profiles' Raw Defaults with camera overrides on and a camera's default,
    /// and Shortcuts searched for Space.
    #[test]
    fn shots_of_preferences() {
        use crate::raw_defaults::{CameraDefault, DefaultChoice, DevelopDefaults, RawDefaults};
        for (name, tab) in [
            ("preferences-general", Tab::General),
            ("preferences-catalog", Tab::Catalog),
            ("preferences-performance", Tab::Performance),
            // AI Denoise on the Neural Engine chosen (shown on Apple Silicon only).
            ("preferences-performance-neural-engine", Tab::Performance),
            ("preferences-display", Tab::Display),
            ("preferences-external-editing-empty", Tab::ExternalEditing),
            ("preferences-profiles", Tab::Profiles),
            // Searched for Space, whose fixed rows sit in three groups.
            ("preferences-shortcuts-space", Tab::Shortcuts),
        ] {
            crate::app::ui::shots::shot(
                name,
                Vec2::new(1100., 900.),
                move |e, _| {
                    if tab == Tab::General {
                        // Scrolled down to the Develop group.
                        e.view.remember_aspect = true;
                        e.preferences.scroll_for_tests = Some(330.);
                    }
                    if name == "preferences-performance-neural-engine" {
                        e.core.ai_denoise().set_neural_engine(true);
                    }
                    if tab == Tab::Profiles {
                        e.core.set_raw_defaults(std::sync::Arc::new(
                            DevelopDefaults::with_presets(
                                RawDefaults {
                                    camera_overrides: true,
                                    cameras: vec![CameraDefault {
                                        camera: "Fujifilm X100F".into(),
                                        choice: DefaultChoice::Rawmakase,
                                    }],
                                    ..Default::default()
                                },
                                |_| None,
                            ),
                        ));
                        e.measure_raw_defaults();
                    }
                    e.onboarding.visible = false;
                    e.preferences.open = true;
                    e.preferences.tab = tab;
                    if tab == Tab::Shortcuts {
                        e.preferences.shortcuts.query = "space".into();
                    }
                },
                |e, ctx| e.preferences_window(ctx),
            );
        }
        let sidecar_dir = tempfile::tempdir().unwrap();
        let sidecar_catalog = sidecar_dir.path().join("My Photos.rawmakase");
        crate::catalog::Catalog::create(&sidecar_catalog).unwrap();
        for (name, auto_write, write_develop, naming, deferred) in [
            (
                "preferences-catalog-sidecars",
                false,
                false,
                crate::catalog::SidecarNaming::FullExtension,
                0usize,
            ),
            (
                "preferences-catalog-sidecars-pending",
                true,
                true,
                crate::catalog::SidecarNaming::StemForRaw,
                3usize,
            ),
        ] {
            let catalog_path = sidecar_catalog.clone();
            crate::app::ui::shots::shot(
                name,
                Vec2::new(1100., 950.),
                move |e, ctx| {
                    let mut lib =
                        crate::app::library::Library::load(&catalog_path, ctx.clone()).unwrap();
                    lib.set_sidecar_settings(crate::catalog::SidecarSettings {
                        auto_write,
                        write_develop,
                        naming,
                    })
                    .unwrap();
                    lib.sidecar_writer_mut_for_tests()
                        .set_deferred_count_for_tests(deferred);
                    e.set_library(lib);
                    e.onboarding.visible = false;
                    e.preferences.open = true;
                    e.preferences.tab = Tab::Catalog;
                    e.preferences.scroll_for_tests = Some(360.);
                },
                |e, ctx| e.preferences_window(ctx),
            );
        }
    }

    /// The People section's labels, drawn once.
    fn people_section(e: &mut Editor) -> egui::accesskit::TreeUpdate {
        let ctx = e.context.clone();
        ctx.enable_accesskit();
        let mut out = ctx.run_ui(Default::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| e.people_block(ui));
        });
        out.textures_delta.clear();
        out.platform_output
            .accesskit_update
            .expect("accessibility is on")
    }

    /// With finding people off, the People section offers neither Retry for the face
    /// models' download nor Try Again for models that failed to load: both would find
    /// people while it is off. On, it offers them.
    #[test]
    fn people_offers_no_retry_while_finding_people_is_off() -> anyhow::Result<()> {
        use crate::app::testing::labelled;
        let (_d, mut e, _) = crate::app::testing::editor_with_catalog(&["a.RAF"])?;
        let models = tempfile::tempdir()?;
        e.core.faces_model =
            crate::app::develop::model_installer::Installer::faces(models.path().to_path_buf());
        e.core
            .faces_model
            .finished(&Err(crate::model_install::InstallError::Failed(
                "offline".into(),
            )));
        let fail = |e: &mut Editor| {
            e.core
                .library
                .as_mut()
                .unwrap()
                .fail_people_models("the face models could not be loaded");
        };
        fail(&mut e);
        e.core.library.as_mut().unwrap().set_finds_people(false)?;
        let tree = people_section(&mut e);
        assert!(labelled(&tree, "Retry").is_none(), "Retry while off");
        assert!(
            labelled(&tree, "Try Again").is_none(),
            "Try Again while off"
        );
        e.core.library.as_mut().unwrap().set_finds_people(true)?;
        fail(&mut e);
        let tree = people_section(&mut e);
        assert!(labelled(&tree, "Retry").is_some());
        assert!(labelled(&tree, "Try Again").is_some());
        Ok(())
    }

    /// Delete All Face Data… asked about is forgotten once the question is left: on
    /// closing Preferences and opening it again, on leaving the Catalog page, and when
    /// another catalog opens, whose faces it never asked about.
    #[test]
    fn delete_all_face_data_is_asked_again_once_left() -> anyhow::Result<()> {
        use crate::app::testing::{centre, labelled, press_and_release};
        let (d, mut e, _) = crate::app::testing::editor_with_catalog(&["a.RAF"])?;
        e.onboarding.visible = false;
        let ctx = e.context.clone();
        ctx.enable_accesskit();
        let frame = |e: &mut Editor, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(1400., 1000.),
                )),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| e.preferences_window(ui.ctx()));
            out.textures_delta.clear();
            out.platform_output
                .accesskit_update
                .expect("accessibility is on")
        };
        let click = |e: &mut Editor, label: &str| {
            let tree = frame(e, vec![]);
            let at = centre(labelled(&tree, label).unwrap_or_else(|| panic!("no {label}")));
            for events in press_and_release(at) {
                frame(e, events);
            }
        };
        let asked = |e: &mut Editor| e.preferences.delete_faces;
        e.open_preferences(Tab::Catalog);
        frame(&mut e, vec![]);
        e.preferences.delete_faces = true;
        e.preferences.open = false;
        e.open_preferences(Tab::Catalog);
        assert!(!asked(&mut e), "still asked after Preferences closed");
        e.preferences.delete_faces = true;
        click(&mut e, "General");
        click(&mut e, "Catalog");
        assert!(!asked(&mut e), "still asked after the page was left");
        // Another catalog opens while Preferences shows.
        e.preferences.delete_faces = true;
        let other = d.path().join("other.rawmakase");
        crate::catalog::Catalog::create(&other)?;
        let library = crate::app::library::Library::load(&other, ctx.clone())?;
        e.catalog_arrived(Ok(library.core), None);
        assert!(!asked(&mut e), "still asked for the other catalog");
        Ok(())
    }

    /// The Catalog page's People section with finding people on: the models still to
    /// download, Delete All Face Data asked about, and models that failed to load, for
    /// `RAWMAKASE_UI_SHOTS`.
    #[test]
    fn shots_of_the_people_preferences() {
        if std::env::var_os("RAWMAKASE_UI_SHOTS").is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let photos = dir.path().join("photos");
        std::fs::create_dir(&photos).unwrap();
        std::fs::write(photos.join("a.jpg"), b"fixture").unwrap();
        let path = dir.path().join("people.rawmakase");
        let mut catalog = crate::catalog::Catalog::create(&path).unwrap();
        catalog.add_folder(&photos).unwrap();
        catalog.set_finds_people(true).unwrap();
        drop(catalog);
        for (name, state) in [
            ("preferences-people", 0),
            ("preferences-people-delete", 1),
            ("preferences-people-failed", 2),
        ] {
            let path = path.clone();
            crate::app::ui::shots::shot(
                name,
                Vec2::new(760., 470.),
                move |e, ctx| {
                    let mut library =
                        crate::app::library::Library::load(&path, ctx.clone()).unwrap();
                    e.preferences.delete_faces = state == 1;
                    if state == 2 {
                        library.fail_people_models(
                            "the face models failed on 3 photos in a row: inference failed: \
                             Non-zero status code returned while running Conv node. Name: \
                             'Conv_12' Status Message: out of memory",
                        );
                    }
                    e.set_library(library);
                },
                |e, ctx| crate::app::ui::shots::panel(ctx, 700., |ui| e.people_block(ui)),
            );
        }
    }

    /// An extension's settings with a drop-down among a slider and a switch,
    /// drawn in Preferences, for `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]).
    #[test]
    fn shots_of_an_extensions_settings() {
        const MANIFEST: &str = r#"
    [extension]
    id = "dev.rawmakase.film"
    name = "Film Look"
    version = "0.1.0"
    rawmakase = ">=0.1"
    api = 1
    authors = ["RAWmakase"]
    license = "MIT"
    description = "Applies a film stock's tone and grain."

    [program]
    path = "rawmakase-film"
    start = "on-demand"

    [[setting]]
    id = "stock"
    name = "Film Stock"
    help = "The stock whose tone the look follows."
    control = { choice = ["Tri-X 400", "HP5 Plus", "Portra 400"] }
    default = "HP5 Plus"

    [[setting]]
    id = "strength"
    name = "Strength"
    control = { slider = [0, 100] }
    default = 50

    [[setting]]
    id = "grain"
    name = "Grain"
    control = "toggle"
    default = true
    "#;
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("film");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join(rawmakase_extensions::protocol::manifest::FILE),
            MANIFEST,
        )
        .unwrap();
        let data = dir.path().join("data");
        rawmakase_extensions::store::Store::new(&data)
            .add_developer(&folder)
            .unwrap();
        let program = dir.path().join("no-such-program");
        crate::app::ui::shots::shot(
            "extension-settings",
            Vec2::new(1100., 800.),
            move |e, _| {
                let missing = rawmakase_extensions::session::Launch {
                    program,
                    args: Vec::new(),
                    dir: std::path::PathBuf::new(),
                    env: Vec::new(),
                    log: std::path::PathBuf::new(),
                };
                e.core.extensions = crate::app::extensions::Host::start_for_tests(
                    &data,
                    missing,
                    rawmakase_extensions::session::REQUEST_DEADLINE,
                );
                e.extension_page.select("dev.rawmakase.film");
                e.extension_page
                    .show(crate::app::extensions::Section::Settings);
                e.onboarding.visible = false;
                e.preferences.open = true;
                e.preferences.tab = Tab::Extensions;
            },
            |e, ctx| e.preferences_window(ctx),
        );
    }

    #[test]
    fn shots_of_catalog_adding_photos_preferences() {
        for (name, separate) in [
            ("preferences-catalog-adding-photos-paired", false),
            ("preferences-catalog-adding-photos-separate", true),
        ] {
            crate::app::ui::shots::shot(
                name,
                Vec2::new(1100., 900.),
                move |e, _| {
                    e.onboarding.visible = false;
                    e.preferences.open = true;
                    e.preferences.tab = Tab::Catalog;
                    e.preferences.import.treat_jpeg_next_to_raw_as_separate = separate;
                    e.preferences.scroll_for_tests = Some(580.);
                },
                |e, ctx| e.preferences_window(ctx),
            );
        }
    }

    #[test]
    fn interface_scale_preference_loads_applies_and_saves_with_the_session() {
        use crate::session::InterfaceScale;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        let ctx = egui::Context::default();
        let session = crate::app::preferences::session::Session {
            interface_scale: InterfaceScale::Percent(125).to_session(),
            ..Default::default()
        };
        let mut e = Editor::with_context(&ctx, None, session, None);
        e.core.session.set_file(Some(path.clone()));
        assert_eq!(e.ui_scale.choice(), InterfaceScale::Percent(125));
        let mut out = ctx.run_ui(Default::default(), |_| {});
        out.textures_delta.clear();
        assert_eq!(ctx.zoom_factor(), 1.25);

        e.ui_scale.choose(InterfaceScale::Percent(150), &ctx);
        e.save_session().unwrap();
        let mut out = ctx.run_ui(Default::default(), |_| {});
        out.textures_delta.clear();
        assert_eq!(ctx.zoom_factor(), 1.5);
        let saved: crate::app::preferences::session::Session =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved.interface_scale(), InterfaceScale::Percent(150));

        // Restarting from the saved session restores the fixed scale.
        let restart_ctx = egui::Context::default();
        let restarted = Editor::with_context(&restart_ctx, None, saved, None);
        assert_eq!(restarted.ui_scale.choice(), InterfaceScale::Percent(150));
        let mut out = restart_ctx.run_ui(Default::default(), |_| {});
        out.textures_delta.clear();
        assert_eq!(restart_ctx.zoom_factor(), 1.5);

        // Returning to Auto omits interface_scale from session.json and restores
        // the desktop text scale.
        e.ui_scale.choose(InterfaceScale::Auto, &ctx);
        e.save_session().unwrap();
        let mut out = ctx.run_ui(Default::default(), |_| {});
        out.textures_delta.clear();
        assert_eq!(ctx.zoom_factor(), 1.0);
        let raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(raw.get("interface_scale").is_none());
    }

    #[test]
    fn interface_scale_coordinates_fixed_choice_with_live_desktop_text_scale() {
        use crate::session::InterfaceScale;
        let ctx = egui::Context::default();
        let mut e = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        e.onboarding.visible = false;
        let tick = |e: &mut Editor| {
            for _ in 0..2 {
                let mut out = ctx.run_ui(Default::default(), |ui| e.draw(ui));
                out.textures_delta.clear();
            }
        };

        tick(&mut e);
        assert_eq!(ctx.zoom_factor(), 1.0);

        // In Auto, desktop text scale updates flow straight to zoom_factor.
        e.ui_scale.set_desktop_scale(1.25);
        tick(&mut e);
        assert_eq!(ctx.zoom_factor(), 1.25);

        // Choosing a fixed scale locks zoom_factor; subsequent desktop text
        // scale updates are recorded without clobbering the fixed choice.
        e.ui_scale.choose(InterfaceScale::Percent(150), &ctx);
        tick(&mut e);
        assert_eq!(ctx.zoom_factor(), 1.5);

        e.ui_scale.set_desktop_scale(1.1);
        tick(&mut e);
        assert_eq!(ctx.zoom_factor(), 1.5);

        // Switching back to Auto immediately applies the latest desktop scale.
        e.ui_scale.choose(InterfaceScale::Auto, &ctx);
        tick(&mut e);
        assert!((ctx.zoom_factor() - 1.1).abs() < 1e-6);

        // Non-finite or non-positive desktop scales fall back safely to 1.0.
        e.ui_scale.set_desktop_scale(0.0);
        tick(&mut e);
        assert_eq!(ctx.zoom_factor(), 1.0);
        e.ui_scale.set_desktop_scale(f32::NAN);
        tick(&mut e);
        assert_eq!(ctx.zoom_factor(), 1.0);
    }

    #[test]
    fn interface_scale_control_aligns_updates_on_click_and_fits_zoomed_window() {
        use crate::session::InterfaceScale;
        use egui_kittest::kittest::Queryable;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        let path_for_setup = path.clone();

        let mut harness = egui_kittest::Harness::builder()
            .with_size(Vec2::new(1100., 900.))
            .build_ui_state(
                move |ui, editor: &mut Option<Editor>| {
                    let editor = editor.get_or_insert_with(|| {
                        let mut e = Editor::with_context(
                            ui.ctx(),
                            None,
                            crate::app::preferences::session::Session::default(),
                            None,
                        );
                        e.core.session.set_file(Some(path_for_setup.clone()));
                        e.onboarding.visible = false;
                        e.preferences.open = true;
                        e.preferences.tab = Tab::Display;
                        e
                    });
                    editor.preferences_window(ui.ctx());
                },
                None,
            );
        harness.run_steps(4);

        // Alignment: Scale dropdown lines up vertically with Theme and Fill Color
        // (same left edge and width) and sits between them.
        let theme_rect = harness.get_by_label("Theme").rect();
        let scale_rect = harness.get_by_label("Scale").rect();
        let fill_rect = harness.get_by_label("Fill Color").rect();
        assert!(
            (scale_rect.min.x - theme_rect.min.x).abs() <= 1.,
            "Scale left {} != Theme left {}",
            scale_rect.min.x,
            theme_rect.min.x
        );
        assert!(
            (scale_rect.width() - theme_rect.width()).abs() <= 1.,
            "Scale width {} != Theme width {}",
            scale_rect.width(),
            theme_rect.width()
        );
        assert!(
            (scale_rect.min.x - fill_rect.min.x).abs() <= 1.,
            "Scale left {} != Fill Color left {}",
            scale_rect.min.x,
            fill_rect.min.x
        );
        assert!(
            scale_rect.min.y > theme_rect.max.y && scale_rect.max.y < fill_rect.min.y,
            "Scale ({scale_rect:?}) should sit between Theme ({theme_rect:?}) and Fill Color ({fill_rect:?})"
        );

        // Selecting 125% from the dropdown applies zoom_factor and saves session.json.
        harness.get_by_label("Scale").click();
        harness.run_steps(2);
        harness.get_by_label("125%").click();
        harness.run_steps(3);

        let editor = harness.state().as_ref().unwrap();
        assert_eq!(editor.ui_scale.choice(), InterfaceScale::Percent(125));
        assert_eq!(harness.ctx.zoom_factor(), 1.25);
        let saved: crate::app::preferences::session::Session =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved.interface_scale(), InterfaceScale::Percent(125));

        // At 150% scale on both a 1280×720 window (853×480 zoomed logical pt)
        // and the minimum 900×650 window (600×433 zoomed logical pt), the modal
        // clamps so Scale and Done stay inside the viewport without clipping,
        // and Frame 0 uses the real window size rather than egui's 10_000/zoom
        // placeholder.
        for viewport in [Vec2::new(853., 480.), Vec2::new(600., 433.)] {
            let small_ctx = egui::Context::default();
            small_ctx.enable_accesskit();
            let mut small = Editor::with_context(
                &small_ctx,
                None,
                crate::app::preferences::session::Session {
                    interface_scale: InterfaceScale::Percent(150).to_session(),
                    ..Default::default()
                },
                None,
            );
            small.onboarding.visible = false;
            small.preferences.open = true;
            small.preferences.tab = Tab::Display;
            let mut frame0_rect = None;
            let mut tree = None;
            for pass in 0..4 {
                let mut out = small_ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, viewport)),
                        ..Default::default()
                    },
                    |ui| {
                        if pass == 0 {
                            frame0_rect = Some(ui.ctx().content_rect());
                        }
                        small.preferences_window(ui.ctx());
                    },
                );
                out.textures_delta.clear();
                tree = out.platform_output.accesskit_update;
            }
            assert_eq!(
                frame0_rect,
                Some(egui::Rect::from_min_size(egui::Pos2::ZERO, viewport)),
                "Frame 0 screen_rect should not be overwritten by 10_000 / zoom_factor"
            );
            let tree = tree.expect("accesskit enabled");
            let node_bounds = |label: &str| {
                tree.nodes
                    .iter()
                    .find(|(_, n)| n.label() == Some(label))
                    .and_then(|(_, n)| n.bounds())
                    .unwrap_or_else(|| panic!("missing AccessKit node '{label}'"))
            };
            let done = node_bounds("Done");
            let scale = node_bounds("Scale");
            assert!(
                done.y0 >= 0. && done.y1 <= f64::from(viewport.y) + 0.5,
                "Done button {done:?} clipped vertically outside {viewport:?}"
            );
            assert!(
                done.x0 >= 0. && done.x1 <= f64::from(viewport.x) + 0.5,
                "Done button {done:?} clipped horizontally outside {viewport:?}"
            );
            assert!(
                scale.y0 >= 0. && scale.y1 <= f64::from(viewport.y) + 0.5,
                "Scale dropdown {scale:?} clipped vertically outside {viewport:?}"
            );
            // Both tested viewports clamp width = viewport.x - 32 (< WIDTH)
            // with page_margin = 16, so page.right() = viewport.x - 32 and
            // content's clip rect (`page.expand(4.)`) ends at viewport.x - 28.
            let page_clip_right = f64::from(viewport.x) - 28.;
            assert!(
                scale.x0 >= 0. && scale.x1 <= page_clip_right,
                "Scale dropdown {scale:?} clipped horizontally past {page_clip_right} in {viewport:?}"
            );

            // Scrolling to Monitor profile keeps all three action buttons inside
            // the page clip even on the narrowest 600×433 zoomed viewport.
            small.preferences.scroll_for_tests = Some(300.);
            let mut scrolled_tree = None;
            for _ in 0..3 {
                let mut out = small_ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, viewport)),
                        ..Default::default()
                    },
                    |ui| small.preferences_window(ui.ctx()),
                );
                out.textures_delta.clear();
                scrolled_tree = out.platform_output.accesskit_update;
            }
            let scrolled_tree = scrolled_tree.expect("accesskit enabled");
            for label in ["Choose Profile…", "Use System Profile", "Use sRGB"] {
                let bounds = scrolled_tree
                    .nodes
                    .iter()
                    .find(|(_, n)| n.label() == Some(label))
                    .and_then(|(_, n)| n.bounds())
                    .unwrap_or_else(|| panic!("missing AccessKit node '{label}'"));
                assert!(
                    bounds.x0 >= 0. && bounds.x1 <= page_clip_right,
                    "Monitor profile button '{label}' {bounds:?} clipped past {page_clip_right} in {viewport:?}"
                );
            }
        }
    }

    #[test]
    fn interface_scale_save_failure_is_reported_and_retried_on_reselect() {
        use crate::session::InterfaceScale;
        use egui_kittest::kittest::Queryable;

        let dir = tempfile::tempdir().unwrap();
        let unwritable = dir.path().to_path_buf();
        let writable = dir.path().join("session.json");

        let mut harness = egui_kittest::Harness::builder()
            .with_size(Vec2::new(1100., 900.))
            .build_ui_state(
                move |ui, editor: &mut Option<Editor>| {
                    let editor = editor.get_or_insert_with(|| {
                        let mut e = Editor::with_context(
                            ui.ctx(),
                            None,
                            crate::app::preferences::session::Session::default(),
                            None,
                        );
                        e.core.session.set_file(Some(unwritable.clone()));
                        e.onboarding.visible = false;
                        e.preferences.open = true;
                        e.preferences.tab = Tab::Display;
                        e
                    });
                    editor.preferences_window(ui.ctx());
                },
                None,
            );
        harness.run_steps(4);

        // Selecting 125% while session.json cannot be written keeps 125% active
        // and reports the failure via core.messages.
        harness.get_by_label("Scale").click();
        harness.run_steps(2);
        harness.get_by_label("125%").click();
        harness.run_steps(3);

        let editor = harness.state().as_ref().unwrap();
        assert_eq!(editor.ui_scale.choice(), InterfaceScale::Percent(125));
        assert_eq!(harness.ctx.zoom_factor(), 1.25);
        assert!(
            editor
                .core
                .messages
                .line()
                .contains("Interface scale not saved:"),
            "expected failure message, got {:?}",
            editor.core.messages.line()
        );

        // Once the session file is writable again, re-selecting 125% retries
        // persistence even though the chosen scale did not change.
        harness
            .state_mut()
            .as_mut()
            .unwrap()
            .core
            .session
            .set_file(Some(writable.clone()));
        harness.get_by_label("Scale").click();
        harness.run_steps(2);
        harness.get_by_label("125%").click();
        harness.run_steps(2);

        let saved: crate::app::preferences::session::Session =
            serde_json::from_slice(&std::fs::read(&writable).unwrap()).unwrap();
        assert_eq!(saved.interface_scale(), InterfaceScale::Percent(125));
        let editor = harness.state().as_ref().unwrap();
        assert!(
            !editor
                .core
                .messages
                .has_entry_with("Interface scale not saved:"),
            "stale failure entry should be dismissed after successful retry"
        );
        assert_eq!(editor.core.messages.line(), "Interface scale saved");
    }

    #[test]
    fn zoom_transition_does_not_corrupt_auto_standard_preview_size() {
        use crate::session::InterfaceScale;

        let ctx = egui::Context::default();
        let mut e = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        e.onboarding.visible = false;

        let run_with_monitor =
            |e: &mut Editor, native_ppp: f32, monitor_logical: Vec2, discard_first_pass: bool| {
                let mut input = egui::RawInput::default();
                let vp = input.viewports.entry(egui::ViewportId::ROOT).or_default();
                vp.native_pixels_per_point = Some(native_ppp);
                vp.monitor_size = Some(monitor_logical);
                let mut out = ctx.run_ui(input, |ui| {
                    e.draw(ui);
                    if discard_first_pass && ui.ctx().current_pass_index() == 0 {
                        ui.ctx().request_discard("layout pass");
                    }
                });
                out.textures_delta.clear();
                out.viewport_output[&egui::ViewportId::ROOT].repaint_delay
            };

        // 3840×2160 monitor at native 2.0× and zoom 1.0× => monitor_size = 1920×1080.
        run_with_monitor(&mut e, 2.0, Vec2::new(1920., 1080.), false);
        assert_eq!(e.core.preview_builds.resolved_standard_size(), 3840);

        // User switches Scale to 150%. On the transition frame, egui-winit
        // still reports monitor_size computed at the previous zoom (1920×1080)
        // while ctx.begin_pass switches zoom_factor to 1.5 (ppp = 3.0). Even
        // when Pass 0 calls request_discard (triggering Pass 1 in the same
        // frame with the same stale monitor_size), display_long_edge stays 3840.
        e.ui_scale.choose(InterfaceScale::Percent(150), &ctx);
        let delay = run_with_monitor(&mut e, 2.0, Vec2::new(1920., 1080.), true);
        assert_eq!(ctx.zoom_factor(), 1.5);
        assert_eq!(
            e.core.preview_builds.resolved_standard_size(),
            3840,
            "multi-pass transition frame must not inflate display_long_edge to 5760/5120"
        );
        assert!(
            delay.is_zero(),
            "transition frame must request an immediate repaint so egui-winit refreshes monitor_size"
        );

        // Next frame: egui-winit computes monitor_size at ppp = 3.0 => 1280×720.
        run_with_monitor(&mut e, 2.0, Vec2::new(1280., 720.), false);
        assert_eq!(e.core.preview_builds.resolved_standard_size(), 3840);
    }

    #[test]
    fn shots_of_interface_scale_preference() {
        use crate::session::InterfaceScale;

        crate::app::ui::shots::shot(
            "preferences-display-scale-auto",
            Vec2::new(1100., 900.),
            |e, _| {
                e.onboarding.visible = false;
                e.preferences.open = true;
                e.preferences.tab = Tab::Display;
            },
            |e, ctx| e.preferences_window(ctx),
        );

        crate::app::ui::shots::shot_clicking(
            "preferences-display-scale-menu-open",
            Vec2::new(1100., 900.),
            &["Scale"],
            None,
            |e, _| {
                e.onboarding.visible = false;
                e.preferences.open = true;
                e.preferences.tab = Tab::Display;
            },
            |e, ctx| e.preferences_window(ctx),
        );

        crate::app::ui::shots::shot(
            "preferences-display-scale-auto-wayland",
            Vec2::new(1200., 900.),
            |e, ctx| {
                e.ui_scale.set_desktop_scale(1.25);
                e.ui_scale.sync(ctx);
                e.onboarding.visible = false;
                e.preferences.open = true;
                e.preferences.tab = Tab::Display;
            },
            |e, ctx| e.preferences_window(ctx),
        );

        crate::app::ui::shots::shot(
            "preferences-display-scale-150",
            Vec2::new(1440., 960.),
            |e, ctx| {
                e.ui_scale.choose(InterfaceScale::Percent(150), ctx);
                e.onboarding.visible = false;
                e.preferences.open = true;
                e.preferences.tab = Tab::Display;
            },
            |e, ctx| e.preferences_window(ctx),
        );

        crate::app::ui::shots::shot(
            "preferences-display-scale-150-compact",
            Vec2::new(1280., 720.),
            |e, ctx| {
                e.ui_scale.choose(InterfaceScale::Percent(150), ctx);
                e.onboarding.visible = false;
                e.preferences.open = true;
                e.preferences.tab = Tab::Display;
            },
            |e, ctx| e.preferences_window(ctx),
        );

        crate::app::ui::shots::shot(
            "preferences-display-scale-150-min",
            Vec2::new(900., 650.),
            |e, ctx| {
                e.ui_scale.choose(InterfaceScale::Percent(150), ctx);
                e.onboarding.visible = false;
                e.preferences.open = true;
                e.preferences.tab = Tab::Display;
            },
            |e, ctx| e.preferences_window(ctx),
        );

        crate::app::ui::shots::shot(
            "preferences-display-scale-150-min-scrolled",
            Vec2::new(900., 650.),
            |e, ctx| {
                e.ui_scale.choose(InterfaceScale::Percent(150), ctx);
                e.onboarding.visible = false;
                e.preferences.open = true;
                e.preferences.tab = Tab::Display;
                e.preferences.scroll_for_tests = Some(600.);
            },
            |e, ctx| e.preferences_window(ctx),
        );

        crate::app::ui::shots::shot(
            "preferences-display-scrolled",
            Vec2::new(1100., 900.),
            |e, _| {
                e.onboarding.visible = false;
                e.preferences.open = true;
                e.preferences.tab = Tab::Display;
                e.preferences.scroll_for_tests = Some(200.);
            },
            |e, ctx| e.preferences_window(ctx),
        );
    }
}

/// The models RAWmakase downloads on request that ask for credit wherever they are used,
/// each with the manifest's credit text: listed in About.
pub(in crate::app) fn third_party_models() -> [(&'static str, &'static str); 2] {
    [
        ("AI Denoise model", rawmakase_inference::RAWNIND.attribution),
        ("AI Upscale model", rawmakase_inference::SPAN_X2.attribution),
    ]
}

#[cfg(test)]
mod third_party_tests {
    #[test]
    fn about_credits_ai_denoises_model_with_the_manifests_text() {
        assert!(
            super::third_party_models()
                .iter()
                .any(|(_, credit)| *credit == rawmakase_inference::RAWNIND.attribution)
        );
        assert!(
            super::third_party_models()
                .iter()
                .any(|(_, credit)| *credit == rawmakase_inference::SPAN_X2.attribution)
        );
    }
}

pub(in crate::app) use rawmakase_app::app::preferences::display_profile;
mod external_editing;
mod map;
pub(in crate::app) mod monitor;
pub(in crate::app) mod raw_defaults;
pub(in crate::app) use rawmakase_app::app::preferences::raw_defaults_data;
pub(crate) use rawmakase_app::app::preferences::session;
#[cfg(test)]
mod session_editor_tests;
mod shortcuts;
