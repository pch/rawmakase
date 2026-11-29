//! Preferences > Extensions: a table of the loaded extensions with their
//! version, source, state and available update, each turned on or off in its
//! row; each extension's own page, opened from its row, with its settings and
//! panels, its commands, and what it declares, its last errors and its log;
//! installing from GitHub, from a file or, in developer mode, from a folder;
//! and the extensions RAWmakase lists but doesn't bundle ([`AVAILABLE`]), each
//! installed through Install from GitHub with its confirmation and Not
//! reviewed mark.
//!
//! Every change goes through the host, which writes `extensions.json` first
//! and leaves the session as it was when that fails. Downloads, installs and
//! update checks run on a thread of their own ([`Editor::extension_work`]),
//! and the page says it is busy until they report, however they end.
use super::{Extension, Origin, PathTarget, official, panels, source_label};
use crate::app::Editor;
use crate::app::preferences::{gap, group, hint};
use crate::app::shell::automation::LocalAccess;
use crate::app::ui::design::{Tone, button, inset, space, text};
use crate::app::ui::icons::{self, Icon};
use crate::app::ui::theme;
use crate::app::ui::widgets::{form_row, menu_item, modal_frame, primary_button};
use eframe::egui::{self, Color32, Sense, Stroke, Vec2};
use rawmakase_extensions::github;
use rawmakase_extensions::protocol::manifest::{Files, PanelPlace, Setting, SettingControl};
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// How often developer mode looks for a changed manifest or program.
const WATCH: Duration = Duration::from_secs(1);

/// What an installed extension's page and an offer say of its trust.
const NOT_REVIEWED: &str = "RAWmakase hasn't reviewed this extension. It runs with your \
     permissions.";
/// What an [`official`] extension's page and install dialog say in its place.
const OFFICIAL: &str = "An official extension: RAWmakase lists it, and this copy comes from \
     the repository listed for it. It runs with your permissions.";

/// The bundled MCP extension: its clients reach the editor through local
/// access, which its page shows as its settings.
const MCP: &str = "rawmakase.mcp";

/// A row of the extensions table, in points.
const ROW: f32 = 48.;
/// The Version and Status columns' width.
const COLUMN: f32 = 86.;

/// An extension RAWmakase lists for installing, without bundling it.
pub(in crate::app) struct Available {
    pub(in crate::app) id: &'static str,
    pub(in crate::app) name: &'static str,
    /// One line of what it does.
    pub(in crate::app) line: &'static str,
    /// The GitHub repository whose releases it installs from.
    pub(in crate::app) repository: &'static str,
}

/// What the extensions table says of where `e` came from, and whether that
/// is a warning: an installed extension is Not reviewed unless it is an
/// [`official`] one.
pub(in crate::app) fn badge(e: &Extension) -> (&'static str, bool) {
    match e.origin {
        Origin::Installed if official(e) => ("Official", false),
        Origin::Installed => ("Not reviewed", true),
        _ => (source_label(e), false),
    }
}

/// The extensions Preferences > Extensions offers to install, while they
/// aren't installed.
pub(in crate::app) const AVAILABLE: &[Available] = &[Available {
    id: "dev.pch.ai-remove",
    name: "AI Retouch",
    line: "Experimental: AI Remove and AI Replace in an AI Retouch tool, with a hosted \
           model and your own API key (fal.ai or Replicate).",
    repository: "https://github.com/pch/rawmakase-ai-retouch",
}];

/// What the page keeps between frames.
#[derive(Default)]
pub(in crate::app) struct Page {
    /// The extension whose own page shows in place of the list.
    open: Option<String>,
    /// The part of that page shown.
    section: Section,
    /// Background work runs; its buttons wait.
    pub busy: bool,
    /// A package downloaded from GitHub or chosen as a file, inspected and
    /// waiting for the user to install it.
    pub offer: Option<Offered>,
    /// The updates Check for Updates found.
    pub updates: Vec<github::Update>,
    /// The repository typed for Install from GitHub….
    repository: String,
    /// Install from GitHub…'s sheet is open.
    github: bool,
    /// Uninstall was clicked for this extension, waiting for the
    /// confirmation.
    uninstall: Option<String>,
    /// What couldn't be loaded when the page opened, such as an installed
    /// extension whose manifest this version can't read.
    problems: Vec<String>,
    /// Load from Folder… and the folder watch are offered.
    developer: bool,
    watched: Option<Instant>,
    /// Its extensions' settings being typed or dragged.
    form: SettingForm,
    /// Secret settings being typed, by extension and setting: never filled
    /// from what is kept, and forgotten once saved.
    secrets: HashMap<(String, String), String>,
}

/// What a form of `[[setting]]` controls holds while a value is typed or
/// dragged, before it is committed: each window drawing such a form keeps
/// its own ([`Editor::setting_control`]).
#[derive(Debug, Default)]
pub(in crate::app) struct SettingForm {
    /// Text being typed, by owner (an extension, or an export destination
    /// as `<extension>/<destination>`) and setting.
    drafts: HashMap<(String, String), String>,
    /// Number and Angle values being dragged, by owner and setting
    /// ([`number_control`]).
    numbers: HashMap<(String, String), f64>,
}

impl SettingForm {
    /// Takes the text being typed into `owner`'s fields, by setting.
    pub(in crate::app) fn take_drafts(&mut self, owner: &str) -> Vec<(String, String)> {
        let keys: Vec<_> = self
            .drafts
            .keys()
            .filter(|(o, _)| o == owner)
            .cloned()
            .collect();
        keys.into_iter()
            .filter_map(|key| self.drafts.remove(&key).map(|text| (key.1, text)))
            .collect()
    }
    /// Forgets the text typed into `owner`'s field `id`, once its value is
    /// kept.
    pub(in crate::app) fn forget_draft(&mut self, owner: &str, id: &str) {
        self.drafts.remove(&(owner.to_string(), id.to_string()));
    }
}

/// Which window's [`SettingForm`] a control is drawn in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) enum FormOf {
    /// An extension's own page.
    Page,
    /// The Export dialog's destination options.
    Export,
}

/// The parts of an extension's own page, each a tab. A part the extension
/// declares nothing for has no tab.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::app) enum Section {
    /// Its `[[setting]]`s, its Preferences panels and its photo sources.
    #[default]
    Settings,
    /// Its commands, each with Run.
    Commands,
    /// What it is and reaches, its last errors, its log and Uninstall.
    About,
}

impl Section {
    fn title(self) -> &'static str {
        match self {
            Section::Settings => "Settings",
            Section::Commands => "Commands",
            Section::About => "About",
        }
    }
    /// The parts `m` has something to show in, in tab order. About always
    /// has.
    fn of(m: &rawmakase_extensions::Manifest) -> Vec<Section> {
        let mut out = Vec::new();
        let app_settings = m.extension.id == MCP;
        if app_settings || !m.settings.is_empty() || !m.panels.is_empty() || !m.sources.is_empty() {
            out.push(Section::Settings);
        }
        if !m.commands.is_empty() {
            out.push(Section::Commands);
        }
        out.push(Section::About);
        out
    }
}

/// A package inspected for the user to review before it is installed: its
/// manifest, its access and the Not reviewed warning are shown first.
pub(in crate::app) enum Offered {
    /// Downloaded from a repository's releases.
    Github(Box<github::Offer>),
    /// A `.rmext` file chosen with Install from File….
    File {
        path: PathBuf,
        manifest: Box<rawmakase_extensions::Manifest>,
    },
}

impl Offered {
    fn manifest(&self) -> &rawmakase_extensions::Manifest {
        match self {
            Self::Github(offer) => &offer.manifest,
            Self::File { manifest, .. } => manifest,
        }
    }
}

impl Page {
    /// Shows extension `id`'s own page, at its first part, the next time the
    /// page is drawn.
    pub(in crate::app) fn select(&mut self, id: &str) {
        self.open = Some(id.to_string());
        self.section = Section::default();
    }
    /// Shows `section` of the open extension's page.
    pub(in crate::app) fn show(&mut self, section: Section) {
        self.section = section;
    }
    /// What couldn't be loaded when the page opened.
    #[cfg(test)]
    pub(in crate::app) fn problems(&self) -> &[String] {
        &self.problems
    }
    /// Back from an extension's page to the list.
    pub(in crate::app) fn back(&mut self) {
        self.open = None;
    }
    /// The extension whose own page shows, if one does.
    pub(in crate::app) fn opened(&self) -> Option<&str> {
        self.open.as_deref()
    }
}

/// What a row of the extensions table shows.
struct Row {
    id: String,
    name: String,
    description: String,
    version: String,
    /// The version Check for Updates found.
    update: Option<String>,
    /// Where it came from, or that it isn't reviewed.
    badge: (&'static str, bool),
    status: Status,
    /// What the status means for it, shown on hover.
    why: String,
    enabled: bool,
}

/// What a row was clicked for.
enum RowClick {
    Open,
    Switch,
}

impl Editor {
    /// Extension `id`'s status as its row says it.
    #[cfg(test)]
    pub(in crate::app) fn extension_status(&self, id: &str) -> &'static str {
        let e = self.extensions.get(id).expect("loaded");
        Status::of(e, self.local_access()).text()
    }

    /// Commits what is being typed on the open extension's page. A text
    /// field commits when it loses focus, which it hears a frame later, so a
    /// tab or page left before then (another tab, Back, Escape, another
    /// Preferences page, closing Preferences) would no longer draw it to hear
    /// it, and the edit would stay a draft.
    pub(in crate::app) fn commit_extension_drafts(&mut self) {
        // A draft stays until it is saved, so one that fails shows again
        // when its page does.
        let drafts: Vec<_> = self
            .extension_page
            .form
            .drafts
            .iter()
            .map(|(key, text)| (key.clone(), text.clone()))
            .collect();
        for ((extension, setting), text) in drafts {
            let saved = self
                .extensions
                .get(&extension)
                .and_then(|e| e.settings().get(&setting).cloned());
            let value = Value::from(text);
            let result = if saved.as_ref() == Some(&value) {
                Ok(())
            } else {
                self.extensions.set_setting(&extension, &setting, value)
            };
            match result {
                Ok(()) => {
                    self.extension_page
                        .form
                        .drafts
                        .remove(&(extension, setting));
                }
                Err(why) => self.messages.fail(why),
            }
        }
        let Some(id) = self.extension_page.open.clone() else {
            return;
        };
        let panels: Vec<String> = self
            .extensions
            .get(&id)
            .map(|e| e.manifest.panels.iter().map(|p| p.id.clone()).collect())
            .unwrap_or_default();
        for panel in panels {
            // Sent drafts stay until the program answers with a new tree, as
            // they do when a field commits on its own.
            let unsent = self
                .extensions
                .panel(&id, &panel)
                .map(panels::unsent)
                .unwrap_or_default();
            for (control, value) in unsent {
                if let Err(why) = self.extensions.panel_changed(&id, &panel, &control, value) {
                    self.messages.fail(why);
                }
            }
        }
    }

    /// Back from an extension's page to the list, keeping what was typed
    /// there.
    pub(in crate::app) fn leave_extension_page(&mut self) {
        self.commit_extension_drafts();
        self.extension_page.back();
    }

    /// The page was opened: `extensions.json` is read again, so what the
    /// command line changed meanwhile shows.
    pub(in crate::app) fn extensions_page_opened(&mut self) {
        self.extensions.reload();
        self.sync_extension_commands();
        // Said on the page, in full, rather than cut short in the status line.
        self.extension_page.problems = self.extensions.take_errors();
    }

    /// The name of the extension whose own page shows, for the bar over the
    /// page: "Preferences / Extensions / MIDI".
    pub(in crate::app) fn extension_crumb(&self) -> Option<&str> {
        let id = self.extension_page.opened()?;
        self.extensions.get(id).map(Extension::name)
    }

    pub(in crate::app) fn extensions_page(&mut self, ui: &mut egui::Ui) {
        if !self.extensions.active() {
            group(ui, "Extensions");
            hint(ui, "Extensions are off in this editor.");
            return;
        }
        if self.extension_page.developer {
            let due = self
                .extension_page
                .watched
                .is_none_or(|at| at.elapsed() >= WATCH);
            if due {
                self.extension_page.watched = Some(Instant::now());
                self.extensions.reload_changed_folders();
                self.sync_extension_commands();
            }
            ui.ctx().request_repaint_after(WATCH);
        }
        if let Some(offer) = self.extension_page.offer.take() {
            self.extension_offer(ui.ctx(), offer);
        } else if self.extension_page.github {
            self.github_sheet(ui.ctx());
        } else if let Some(id) = self.extension_page.uninstall.clone() {
            self.uninstall_confirmation(ui.ctx(), &id);
        }
        // An extension uninstalled, or gone from its folder, leaves the list.
        let open = self
            .extension_page
            .open
            .clone()
            .filter(|id| self.extensions.get(id).is_some());
        self.extension_page.open.clone_from(&open);
        match open {
            Some(id) => self.extension_detail(ui, &id),
            None => self.extension_list(ui),
        }
    }

    /// The list: Check for Updates and Add Extension over a table of the
    /// extensions, and developer mode under it.
    fn extension_list(&mut self, ui: &mut egui::Ui) {
        let ui_language = crate::app::ui::i18n::language(ui.ctx());

        let busy = self.extension_page.busy || self.activity.is_busy();
        let count = self.extensions.extensions().len();
        flush(ui, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    self.add_extension_menu(ui, busy);
                    if ui
                        .add_enabled(
                            !busy,
                            egui::Button::new(ui_language.text("Check for Updates")),
                        )
                        .clicked()
                    {
                        self.check_extension_updates();
                    }
                    if self.extension_page.busy {
                        ui.spinner();
                    }
                });
            });
        });
        ui.add_space(space::S);
        self.extensions_available(ui);
        group(ui, "Installed");
        if count == 0 {
            hint(
                ui,
                "No extensions yet. Install one from GitHub or from a .rmext file.",
            );
        } else {
            let access = self.local_access();
            let rows: Vec<Row> = self
                .extensions
                .extensions()
                .iter()
                .map(|e| Row {
                    id: e.id().to_string(),
                    name: e.name().to_string(),
                    description: e.manifest.extension.description.clone().unwrap_or_default(),
                    version: e.manifest.extension.version.to_string(),
                    update: self
                        .extension_page
                        .updates
                        .iter()
                        .find(|u| u.id == e.id())
                        .map(|u| u.offer.manifest.extension.version.to_string()),
                    badge: badge(e),
                    status: Status::of(e, access),
                    why: Status::of(e, access).explain(e, access),
                    enabled: e.enabled(),
                })
                .collect();
            let mut clicked = None;
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                table_header(ui);
                let last = rows.len() - 1;
                for (i, row) in rows.iter().enumerate() {
                    if let Some(click) = table_row(ui, row, i == last) {
                        clicked = Some((row, click));
                    }
                }
            });
            match clicked {
                Some((row, RowClick::Open)) => self.extension_page.select(&row.id),
                Some((row, RowClick::Switch)) => {
                    self.set_extension_enabled(&row.id, !row.enabled);
                }
                None => {}
            }
        }
        gap(ui);
        if !self.extension_page.problems.is_empty() {
            group(ui, "Couldn't load");
            for problem in &self.extension_page.problems {
                hint(ui, &home_as_tilde(problem));
            }
            gap(ui);
        }
        ui.horizontal(|ui| {
            let developer = self.extension_page.developer;
            let toggled = crate::app::ui::widgets::switch(ui, developer, "Developer mode")
                .clicked()
                | ui.add(
                    egui::Label::new(ui_language.text("Developer mode")).sense(Sense::click()),
                )
                .clicked();
            if toggled {
                self.extension_page.developer = !developer;
            }
            hint(ui, "Load extensions from folders, reloaded as they change");
        });
    }

    /// Add Extension: from GitHub, from a file and, in developer mode, from
    /// a folder.
    fn add_extension_menu(&mut self, ui: &mut egui::Ui, busy: bool) {
        let ui_language = crate::app::ui::i18n::language(ui.ctx());

        let palette = theme::palette(ui.ctx());
        let add = egui::Button::new(
            egui::RichText::new(ui_language.text("Add Extension")).color(palette.on_accent()),
        )
        .fill(palette.accent());
        ui.add_enabled_ui(!busy, |ui| {
            egui::containers::menu::MenuButton::from_button(add).ui(ui, |ui| {
                crate::app::ui::widgets::menu_width(ui, 190.);
                if menu_item(ui, ui_language.text("From GitHub…"), "", true, false) {
                    self.extension_page.github = true;
                    ui.close();
                }
                if menu_item(ui, ui_language.text("From File…"), "", true, false) {
                    self.extension_dialog(PathTarget::Package);
                    ui.close();
                }
                if self.extension_page.developer
                    && menu_item(ui, ui_language.text("From Folder…"), "", true, false)
                {
                    self.extension_dialog(PathTarget::Folder);
                    ui.close();
                }
            });
        });
    }

    /// Install from GitHub…: the repository to look in.
    fn github_sheet(&mut self, ctx: &egui::Context) {
        let ui_language = crate::app::ui::i18n::language(ctx);

        let palette = theme::palette(ctx);
        let busy = self.extension_page.busy || self.activity.is_busy();
        let (mut find, mut cancel) = (false, false);
        let response = egui::Modal::new(egui::Id::new("extension-github"))
            .frame(
                modal_frame(&palette)
                    .inner_margin(crate::app::ui::design::margin_same(inset::DIALOG)),
            )
            .show(ctx, |ui| {
                crate::app::ui::widgets::name_dialog(ui, "Install from GitHub");
                ui.set_width(440.);
                ui.label(
                    egui::RichText::new(ui_language.text("Install from GitHub"))
                        .size(text::TITLE)
                        .color(palette.tone(Tone::STRONG)),
                );
                ui.add_space(space::S);
                hint(
                    ui,
                    "The repository's latest release is downloaded and shown to you before \
                     anything is installed.",
                );
                ui.add_space(space::L);
                let field = ui.add(
                    egui::TextEdit::singleline(&mut self.extension_page.repository)
                        .hint_text("https://github.com/owner/repository")
                        .desired_width(f32::INFINITY),
                );
                if !field.has_focus() && self.extension_page.repository.is_empty() {
                    field.request_focus();
                }
                let typed = !self.extension_page.repository.trim().is_empty();
                find = typed
                    && !busy
                    && field.lost_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.add_space(space::XXL);
                ui.horizontal(|ui| {
                    ui.spacing_mut().button_padding = button::DIALOG;
                    cancel = ui.button(ui_language.text("Cancel")).clicked();
                    ui.add_enabled_ui(typed && !busy, |ui| {
                        find |= primary_button(ui, "Find").clicked();
                    });
                });
            });
        if find {
            self.extension_page.github = false;
            self.inspect_repository();
        } else if cancel || response.should_close() {
            self.extension_page.github = false;
        }
    }

    /// Uninstall…'s question; the extension is uninstalled only once it is
    /// answered with Uninstall.
    fn uninstall_confirmation(&mut self, ctx: &egui::Context, id: &str) {
        let Some(e) = self.extensions.get(id) else {
            self.extension_page.uninstall = None;
            return;
        };
        let what = match e.origin {
            Origin::Developer => {
                "RAWmakase forgets its folder, which stays where it is, and its saved keys."
            }
            _ => {
                "Its program, its settings and its saved keys are removed. Photos it added \
                 stay in the catalog."
            }
        };
        let title = format!("Uninstall {}?", e.name());
        let lines = [what.to_string()];
        match crate::app::ui::widgets::destructive_choice(
            ctx,
            "uninstall-extension",
            &title,
            &lines,
            "Cancel",
            &["Uninstall"],
        ) {
            None => {}
            Some(choice) => {
                self.extension_page.uninstall = None;
                if choice.is_some() {
                    self.uninstall_extension(id);
                }
            }
        }
    }

    /// The listed extensions not installed yet, each with Install, which
    /// finds its latest release as Install from GitHub… does and shows it
    /// for the user to confirm.
    fn extensions_available(&mut self, ui: &mut egui::Ui) {
        let ui_language = crate::app::ui::i18n::language(ui.ctx());

        let missing: Vec<&Available> = AVAILABLE
            .iter()
            .filter(|a| self.extensions.get(a.id).is_none())
            .collect();
        if missing.is_empty() {
            return;
        }
        group(ui, "Available");
        let busy = self.extension_page.busy || self.activity.is_busy();
        for available in missing {
            crate::app::ui::widgets::form_row_verbatim(ui, available.name, |ui| {
                if ui
                    .add_enabled(!busy, egui::Button::new(ui_language.text("Install…")))
                    .on_hover_text(available.repository)
                    .clicked()
                {
                    self.extension_page.repository = available.repository.to_string();
                    self.inspect_repository();
                }
                hint(ui, available.line);
            });
        }
        form_row(ui, "", |ui| {
            hint(
                ui,
                "Official extensions, not bundled with RAWmakase: each installs from \
                 its own repository's GitHub releases.",
            );
        });
        gap(ui);
    }

    fn inspect_repository(&mut self) {
        let Some(store) = self.extensions.store().cloned() else {
            return;
        };
        let app = self.extensions.app_version().clone();
        let url = self.extension_page.repository.trim().to_string();
        self.extension_work(
            move || {
                super::Done::Offered(
                    github::inspect(&store, &github::Https, &url, &app)
                        .map(Box::new)
                        .map_err(|e| e.to_string()),
                )
            },
            |why| super::Done::Offered(Err(why)),
        );
    }

    fn check_extension_updates(&mut self) {
        let Some(store) = self.extensions.store().cloned() else {
            return;
        };
        let app = self.extensions.app_version().clone();
        self.extension_work(
            move || {
                super::Done::Checked(
                    github::check_updates(&store, &github::Https, &app)
                        .map(Box::new)
                        .map_err(|e| e.to_string()),
                )
            },
            |why| super::Done::Checked(Err(why)),
        );
    }

    /// A downloaded or chosen package with its manifest and the trust
    /// warning, to install or drop.
    fn extension_offer(&mut self, ctx: &egui::Context, offer: Offered) {
        let ui_language = crate::app::ui::i18n::language(ctx);

        let palette = theme::palette(ctx);
        let (mut install, mut cancel) = (false, false);
        let response = egui::Modal::new(egui::Id::new("extension-offer"))
            .frame(
                modal_frame(&palette)
                    .inner_margin(crate::app::ui::design::margin_same(inset::DIALOG)),
            )
            .show(ctx, |ui| {
                ui.set_width(480.);
                let m = offer.manifest();
                let title = format!("Install {} {}?", m.extension.name, m.extension.version);
                crate::app::ui::widgets::name_dialog(ui, &title);
                ui.label(
                    egui::RichText::new(title)
                        .size(text::TITLE)
                        .color(palette.tone(Tone::STRONG)),
                );
                if let Some(description) = &m.extension.description {
                    ui.add_space(space::S);
                    crate::app::preferences::hint_verbatim(ui, description);
                }
                ui.add_space(space::L);
                let from = match &offer {
                    Offered::Github(offer) => format!("{} · {}", offer.repository, offer.release),
                    Offered::File { path, .. } => crate::app::ui::widgets::pretty_path(path),
                };
                egui::Grid::new("extension-offer-facts")
                    .num_columns(2)
                    .spacing(Vec2::new(space::L, space::M))
                    .show(ui, |ui| {
                        fact(ui, "From");
                        ui.add(egui::Label::new(from).truncate());
                        ui.end_row();
                        fact(ui, "Access");
                        hint(ui, &access(m));
                        ui.end_row();
                    });
                ui.add_space(space::L);
                // Official only when the package comes from the repository
                // listed for its id: a file or a fork may claim the id.
                let listed = matches!(&offer, Offered::Github(offer)
                    if github::official(&m.extension.id, &offer.repository));
                let (trust, color) = if listed {
                    (OFFICIAL.to_string(), palette.tone(Tone::MUTED))
                } else {
                    (
                        format!("{NOT_REVIEWED} Install it only if you trust its author."),
                        palette.warning(),
                    )
                };
                ui.label(egui::RichText::new(trust).size(text::LABEL).color(color));
                ui.add_space(space::XXL);
                ui.horizontal(|ui| {
                    ui.spacing_mut().button_padding = button::DIALOG;
                    cancel = ui.button(ui_language.text("Cancel")).clicked();
                    install = primary_button(ui, "Install").clicked();
                });
            });
        if install {
            self.install_offered(offer);
        } else if !(cancel || response.should_close()) {
            self.extension_page.offer = Some(offer);
        }
    }

    /// Installs the package the user reviewed, off the UI thread.
    pub(in crate::app) fn install_offered(&mut self, offer: Offered) {
        match offer {
            Offered::Github(offer) => self.install_offer(*offer),
            Offered::File { path, manifest } => {
                let Some(store) = self.extensions.store().cloned() else {
                    return;
                };
                let app = self.extensions.app_version().clone();
                self.extension_work(
                    move || {
                        // The file is read again: what is installed must be
                        // what was shown.
                        let installed = store
                            .inspect(&path, &app)
                            .map_err(|e| e.to_string())
                            .and_then(|now| {
                                if now.manifest == *manifest {
                                    Ok(())
                                } else {
                                    Err(format!("{} changed since it was read", path.display()))
                                }
                            })
                            .and_then(|()| {
                                let source = rawmakase_extensions::state::Source::File {
                                    path: path.clone(),
                                };
                                store
                                    .install(&path, &source, &app)
                                    .map(|i| i.manifest.extension.name)
                                    .map_err(|e| e.to_string())
                            });
                        super::Done::Installed(installed)
                    },
                    |why| super::Done::Installed(Err(why)),
                );
            }
        }
    }

    /// One extension's own page: who it is, its switch and what it can be
    /// asked to do now over tabs for its settings, commands and the rest.
    fn extension_detail(&mut self, ui: &mut egui::Ui, id: &str) {
        let ui_language = crate::app::ui::i18n::language(ui.ctx());

        let Some(e) = self.extensions.get(id) else {
            return;
        };
        let m = e.manifest.clone();
        let origin = e.origin.clone();
        let enabled = e.enabled();
        let failed = e.failed;
        let access = self.local_access();
        let status = Status::of(e, access);
        let source = source_label(e);
        let problem = e.problem.clone();
        let palette = theme::palette(ui.ctx());
        let update = self.extension_page.updates.iter().position(|u| u.id == id);
        let running = self.extensions.working(id);

        let why = status.explain(e, access);
        flush(ui, |ui| {
            ui.spacing_mut().item_spacing.y = space::XS;
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(&m.extension.name)
                        .size(text::HERO)
                        .color(palette.tone(Tone::STRONG)),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = if enabled { "Enabled" } else { "Disabled" };
                    if crate::app::ui::widgets::switch(
                        ui,
                        enabled,
                        &format!("Enable {}", m.extension.name),
                    )
                    .clicked()
                    {
                        self.set_extension_enabled(id, !enabled);
                    }
                    ui.label(
                        egui::RichText::new(ui_language.text(label))
                            .color(palette.tone(Tone::SECONDARY)),
                    );
                    ui.add_space(space::L);
                    if let Some(at) = update {
                        let version = self.extension_page.updates[at]
                            .offer
                            .manifest
                            .extension
                            .version
                            .to_string();
                        let busy = self.extension_page.busy;
                        if ui
                            .add_enabled_ui(!busy, |ui| {
                                primary_button(
                                    ui,
                                    &ui_language.format(
                                        "Update to {version}",
                                        &[("{version}", version.to_string())],
                                    ),
                                )
                            })
                            .inner
                            .clicked()
                        {
                            self.update_extension(at);
                        }
                    }
                    if failed && ui.button(ui_language.text("Retry")).clicked() {
                        self.extensions.retry(id);
                    }
                    if running && ui.button(ui_language.text("Stop")).clicked() {
                        // The editor's deliveries go first, so the outcomes of
                        // their cancelled requests start none in their place.
                        self.stop_deliveries_to(id);
                        let outcomes = self.extensions.stop_work(id);
                        self.extension_outcomes(outcomes);
                    }
                });
            });
            ui.add_space(space::XS);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::S;
                let mut meta = format!("{} · {source}", m.extension.version);
                if !m.extension.authors.is_empty() {
                    meta.push_str(&format!(" · by {}", m.extension.authors.join(", ")));
                }
                hint(ui, &meta);
                status_label(ui, status, &why);
            });
            if let Some(description) = &m.extension.description {
                ui.label(
                    egui::RichText::new(description)
                        .size(text::BODY)
                        .color(palette.tone(Tone::SECONDARY)),
                );
            }
            if let Some(problem) = &problem {
                ui.label(
                    egui::RichText::new(problem)
                        .size(text::LABEL)
                        .color(palette.warning()),
                );
            }
            if let Some(at) = self.extension_page.updates.iter().position(|u| u.id == id) {
                let u = &self.extension_page.updates[at];
                if !u.more_access.is_empty() {
                    ui.label(
                        egui::RichText::new(ui_language.format(
                            "{0} asks for more access: {1}.",
                            &[
                                ("{0}", format!("{}", u.offer.manifest.extension.version)),
                                ("{1}", u.more_access.join(", ")),
                            ],
                        ))
                        .size(text::LABEL)
                        .color(palette.warning()),
                    );
                }
            }

            let sections = Section::of(&m);
            if !sections.contains(&self.extension_page.section) {
                self.extension_page.section = sections[0];
            }
            // One part alone needs no tab to choose it.
            if sections.len() > 1 {
                ui.add_space(space::S);
                if let Some(section) = section_tabs(ui, &sections, self.extension_page.section) {
                    self.commit_extension_drafts();
                    self.extension_page.section = section;
                }
            }
        });
        ui.add_space(space::L);
        // Read again: the switch over them may have turned it on or off in
        // this frame, and a panel must not be opened for it as it was.
        let Some(e) = self.extensions.get(id) else {
            return;
        };
        let (enabled, failed, problem) = (e.enabled(), e.failed, e.problem.clone());
        match self.extension_page.section {
            Section::Settings => {
                self.extension_settings(ui, id, &m, enabled && !failed && problem.is_none())
            }
            Section::Commands => self.extension_commands(ui, id, &m, enabled && !failed),
            Section::About => self.extension_about(ui, id, &m, &origin),
        }
    }

    /// An extension's settings, its Preferences panels while it can run, and
    /// its photo sources.
    fn extension_settings(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        m: &rawmakase_extensions::Manifest,
        runs: bool,
    ) {
        let ui_language = crate::app::ui::i18n::language(ui.ctx());

        let Some(e) = self.extensions.get(id) else {
            return;
        };
        let enabled = e.enabled();
        let settings = e.settings();
        if id == MCP {
            group(ui, "Local access");
            self.local_access_rows(ui, "Ready for MCP clients");
            self.mcp_guide_row(ui);
            gap(ui);
        }
        if !m.settings.is_empty() {
            group(ui, "Options");
            for s in &m.settings {
                if !setting_shown(&m.settings, &settings, s) {
                    continue;
                }
                let value = settings.get(&s.id).cloned().unwrap_or(Value::Null);
                let label = s.name.clone().unwrap_or_else(|| s.id.clone());
                let mut set = None;
                crate::app::ui::widgets::form_row_verbatim(ui, &label, |ui| {
                    set = self.setting_control(ui, FormOf::Page, id, s, &value);
                });
                if let Some(help) = &s.help {
                    form_row(ui, "", |ui| setting_help(ui, help));
                }
                if let Some(value) = set {
                    match self.extensions.set_setting(id, &s.id, value) {
                        Ok(()) => {
                            self.extension_page
                                .form
                                .drafts
                                .remove(&(id.to_string(), s.id.clone()));
                        }
                        Err(why) => self.messages.fail(why),
                    }
                }
            }
            gap(ui);
        }
        // A generator's panel is its tool's, in the drawer.
        for panel in m.panels.iter().filter(|p| p.place != PanelPlace::Generator) {
            crate::app::preferences::group_verbatim(ui, &panel.title);
            if runs {
                self.extension_panel_ui(ui, id, &panel.id, panels::Layout::Page);
            } else {
                hint(
                    ui,
                    &ui_language.format(
                        "Shown while {0} is on and runs.",
                        &[("{0}", m.extension.name.to_string())],
                    ),
                );
            }
            gap(ui);
        }
        if !m.sources.is_empty() {
            group(ui, "Photo sources");
            let catalog = self
                .library
                .as_ref()
                .map(|l| l.session.catalog().location().name());
            for source in &m.sources {
                let mut set = None;
                crate::app::ui::widgets::form_row_verbatim(ui, source.name(), |ui| {
                    match (self.extensions.source_on(id, &source.id), &catalog) {
                        (Some(mut on), Some(catalog)) => {
                            let label = format!("Add its photos to {catalog}");
                            if ui
                                .add_enabled(enabled, egui::Checkbox::new(&mut on, label))
                                .changed()
                            {
                                set = Some(on);
                            }
                        }
                        _ => hint(ui, "Open a catalog to add its photos to"),
                    }
                });
                if let Some(on) = set
                    && let Err(why) = self.extensions.set_source_on(id, &source.id, on)
                {
                    self.messages.fail(why);
                }
            }
            gap(ui);
        }
    }

    /// An extension's commands, each with Run.
    fn extension_commands(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        m: &rawmakase_extensions::Manifest,
        runs: bool,
    ) {
        let ui_language = crate::app::ui::i18n::language(ui.ctx());

        let palette = theme::palette(ui.ctx());
        group(ui, "Commands");
        for c in &m.commands {
            let full = format!("{id}/{}", c.id);
            let unsupported = super::command_input::unsupported(c.input);
            // A row of its own rather than a form row: a title can be
            // longer than the form's label column.
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(&c.title).color(palette.tone(Tone::TEXT)));
                crate::app::preferences::hint_verbatim(ui, &full);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let run = ui.add_enabled(
                        runs && unsupported.is_none(),
                        egui::Button::new(ui_language.text("Run")),
                    );
                    let run = match unsupported {
                        Some(why) => run.on_disabled_hover_text(why),
                        None => run,
                    };
                    if run.clicked() {
                        // Preferences closes first, as its other buttons that
                        // act on the window do: the command's change to the
                        // open photo is then made, not refused as behind a
                        // dialog, and seen, as is what the status line says.
                        self.preferences.open = false;
                        if let Err(e) = self.run_extension_command(&full, super::RunBy::Button) {
                            self.messages.fail(format!("{}: {}", c.title, e.message));
                        }
                    }
                });
            });
        }
        gap(ui);
    }

    /// What an extension is and reaches, what it provides, its last errors,
    /// its log, and Uninstall.
    fn extension_about(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        m: &rawmakase_extensions::Manifest,
        origin: &Origin,
    ) {
        let ui_language = crate::app::ui::i18n::language(ui.ctx());

        let Some(e) = self.extensions.get(id) else {
            return;
        };
        let errors: Vec<String> = e.errors.iter().cloned().collect();
        let source = source_label(e);
        let log = self
            .extensions
            .store()
            .map(|s| s.extension_data_dir(id).join("log.txt"));
        group(ui, "Details");
        form_row(ui, "Version", |ui| {
            ui.label(ui_language.format(
                "{0} · {source}",
                &[
                    ("{0}", format!("{}", m.extension.version)),
                    ("{source}", source.to_string()),
                ],
            ));
        });
        form_row(ui, "Identifier", |ui| {
            crate::app::preferences::hint_verbatim(ui, id)
        });
        if !m.extension.authors.is_empty() {
            form_row(ui, "Author", |ui| {
                crate::app::preferences::hint_verbatim(ui, &m.extension.authors.join(", "))
            });
        }
        if let Some(repository) = &m.extension.repository {
            form_row(ui, "Repository", |ui| {
                if ui.link(repository).clicked() {
                    let _ = crate::platform::web::open(repository);
                }
            });
        }
        form_row(ui, "Access", |ui| hint(ui, &access(m)));
        if official(e) {
            form_row(ui, "Official", |ui| hint(ui, OFFICIAL));
        } else if *origin == Origin::Installed {
            form_row(ui, "Not reviewed", |ui| hint(ui, NOT_REVIEWED));
        }
        for a in &m.control_adapters {
            // An externally launched adapter's program is started by its
            // client (an MCP client runs `rawmakase mcp`), never here.
            let started = match a.launch {
                rawmakase_extensions::protocol::manifest::Launch::External => {
                    " · started by its client"
                }
                rawmakase_extensions::protocol::manifest::Launch::App => "",
            };
            crate::app::ui::widgets::form_row_verbatim(
                ui,
                a.name.as_deref().unwrap_or(&a.id),
                |ui| {
                    hint(
                        ui,
                        &ui_language.format(
                            "Control adapter {id}/{0}{started}",
                            &[
                                ("{id}", id.to_string()),
                                ("{0}", a.id.to_string()),
                                ("{started}", started.to_string()),
                            ],
                        ),
                    );
                },
            );
        }
        if let Some(log) = &log {
            form_row(ui, "Log", |ui| {
                if ui
                    .add_enabled(
                        log.exists(),
                        egui::Button::new(ui_language.text(crate::platform::reveal::LABEL)),
                    )
                    .clicked()
                {
                    let _ = crate::platform::reveal::reveal(log);
                }
                ui.add(egui::Label::new(crate::app::ui::widgets::pretty_path(log)).truncate());
            });
        }
        if *origin != Origin::Bundled {
            form_row(ui, "", |ui| {
                if ui.button(ui_language.text("Uninstall…")).clicked() {
                    self.extension_page.uninstall = Some(id.to_string());
                }
            });
        }
        gap(ui);
        if !errors.is_empty() {
            group(ui, "Last errors");
            for error in &errors {
                crate::app::preferences::hint_verbatim(ui, error);
            }
            gap(ui);
        }
    }

    /// The form state of the window `form` draws in.
    fn setting_form(&mut self, form: FormOf) -> &mut SettingForm {
        match form {
            FormOf::Page => &mut self.extension_page.form,
            FormOf::Export => self.exports.option_form(),
        }
    }

    /// A setting's control, drawn from its `[[setting]]` in `form`'s window;
    /// the new value once committed.
    pub(in crate::app) fn setting_control(
        &mut self,
        ui: &mut egui::Ui,
        form: FormOf,
        id: &str,
        s: &rawmakase_extensions::protocol::manifest::Setting,
        value: &Value,
    ) -> Option<Value> {
        let ui_language = crate::app::ui::i18n::language(ui.ctx());

        match &s.control {
            SettingControl::Slider([min, max]) => number_control(
                &mut self.setting_form(form).numbers,
                (id.to_string(), s.id.clone()),
                value.as_f64().unwrap_or(*min),
                |v| {
                    let mut slider = egui::Slider::new(v, *min..=*max);
                    if let Some(step) = s.step {
                        slider = slider.step_by(step);
                    }
                    if let Some(unit) = &s.unit {
                        slider = slider.suffix(format!(" {unit}"));
                    }
                    ui.add(slider)
                },
            ),
            SettingControl::Number([min, max]) => number_control(
                &mut self.setting_form(form).numbers,
                (id.to_string(), s.id.clone()),
                value.as_f64().unwrap_or(*min),
                |v| ui.add(egui::DragValue::new(v).range(*min..=*max)),
            ),
            SettingControl::Angle => number_control(
                &mut self.setting_form(form).numbers,
                (id.to_string(), s.id.clone()),
                value.as_f64().unwrap_or(0.),
                |v| ui.add(egui::DragValue::new(v).suffix("°")),
            ),
            SettingControl::Toggle => {
                let mut v = value.as_bool().unwrap_or(false);
                ui.checkbox(&mut v, "").changed().then(|| Value::from(v))
            }
            SettingControl::Choice(options) => {
                let mut out = None;
                crate::app::ui::widgets::named_menu_verbatim(
                    crate::app::ui::widgets::dropdown(ui, ("extension-setting", id, s.id.as_str()))
                        .selected_text(value.as_str().unwrap_or(""))
                        .show_ui(ui, |ui| {
                            for option in options {
                                if ui
                                    .selectable_label(value.as_str() == Some(option), option)
                                    .clicked()
                                {
                                    out = Some(Value::from(option.clone()));
                                }
                            }
                        }),
                    s.name.as_deref().unwrap_or(&s.id),
                );
                out.filter(|v| v != value)
            }
            SettingControl::Segmented(options) => {
                let mut out = None;
                for option in options {
                    if ui
                        .selectable_label(value.as_str() == Some(option), option)
                        .clicked()
                    {
                        out = Some(Value::from(option.clone()));
                    }
                }
                out.filter(|v| v != value)
            }
            SettingControl::Text => {
                let key = (id.to_string(), s.id.clone());
                let mut text = self
                    .setting_form(form)
                    .drafts
                    .get(&key)
                    .cloned()
                    .unwrap_or_else(|| value.as_str().unwrap_or("").to_string());
                let r = ui.add(egui::TextEdit::singleline(&mut text).desired_width(260.));
                if r.changed() {
                    self.setting_form(form)
                        .drafts
                        .insert(key.clone(), text.clone());
                }
                // The draft stays until the caller saves it, so a save that
                // fails leaves what was typed.
                if r.lost_focus() {
                    if value.as_str() == Some(&text) {
                        self.setting_form(form).drafts.remove(&key);
                        return None;
                    }
                    return Some(Value::from(text));
                }
                None
            }
            SettingControl::Color => {
                let c: Vec<f32> = value
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_f64)
                            .map(|c| c as f32)
                            .collect()
                    })
                    .unwrap_or_default();
                let mut rgb = [
                    c.first().copied().unwrap_or(0.),
                    c.get(1).copied().unwrap_or(0.),
                    c.get(2).copied().unwrap_or(0.),
                ];
                let r = ui.color_edit_button_rgb(&mut rgb);
                let released = !ui.input(|i| i.pointer.any_down());
                (r.changed() && released)
                    .then(|| Value::from(rgb.iter().map(|c| f64::from(*c)).collect::<Vec<_>>()))
            }
            SettingControl::Secret => {
                self.secret_control(ui, id, &s.id);
                None
            }
            SettingControl::File | SettingControl::Folder => {
                let folder = matches!(s.control, SettingControl::Folder);
                ui.add(egui::Label::new(value.as_str().unwrap_or("None chosen")).truncate());
                if ui.button(ui_language.text("Choose…")).clicked() {
                    self.extension_dialog(PathTarget::Setting {
                        extension: id.to_string(),
                        setting: s.id.clone(),
                        folder,
                    });
                }
                None
            }
        }
    }

    /// A secret setting: whether one is kept, a field to type a new one into
    /// (shown as dots, never filled with what is kept), Save and Remove. It
    /// says Set only once the credential store has it.
    fn secret_control(&mut self, ui: &mut egui::Ui, id: &str, setting: &str) {
        let ui_language = crate::app::ui::i18n::language(ui.ctx());

        use super::secrets::{State, Writing};
        let Some(e) = self.extensions.get(id) else {
            return;
        };
        let writing = e.secret_writes.get(setting).cloned();
        let state = e.secret(setting).cloned().unwrap_or(State::Unset);
        let key = (id.to_string(), setting.to_string());
        let mut text = self
            .extension_page
            .secrets
            .get(&key)
            .cloned()
            .unwrap_or_default();
        let saving = writing == Some(Writing::Saving);
        let mut save = false;
        let mut remove = false;
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                let field = ui.add_enabled(
                    !saving,
                    egui::TextEdit::singleline(&mut text)
                        .password(true)
                        .hint_text(ui_language.text(match state {
                            State::Set(_) => "Type a new one to replace it",
                            _ => "Paste it here",
                        }))
                        .desired_width(220.),
                );
                if field.changed() {
                    self.extension_page
                        .secrets
                        .insert(key.clone(), text.clone());
                }
                let typed = !text.trim().is_empty();
                save = ui
                    .add_enabled(
                        !saving && typed,
                        egui::Button::new(ui_language.text("Save")),
                    )
                    .clicked()
                    && typed;
                if matches!(state, State::Set(_) | State::Unreadable(_)) {
                    remove = ui
                        .add_enabled(!saving, egui::Button::new(ui_language.text("Remove")))
                        .clicked();
                }
            });
            let status = match (&writing, &state) {
                (Some(Writing::Saving), _) => {
                    "Saving to the system's credential store…".to_string()
                }
                (Some(Writing::Failed(why)), _) => format!("Not saved: {why}"),
                (None, State::Loading) => "Reading from the system's credential store…".into(),
                (None, State::Set(_)) => "Set · kept in the system's credential store".into(),
                (None, State::Unset) => "Not set".into(),
                (None, State::Unreadable(why)) => format!("Set, but it can't be read: {why}"),
            };
            crate::app::preferences::hint_verbatim(ui, &status);
        });
        let result = if save {
            self.extension_page.secrets.remove(&key);
            self.extensions.set_secret(id, setting, Some(text))
        } else if remove {
            self.extensions.set_secret(id, setting, None)
        } else {
            Ok(())
        };
        if let Err(why) = result {
            self.messages.fail(why);
        }
    }

    /// Extension `id`'s panel `panel`, on its page or in a generator tool's
    /// drawer: opened when it isn't, drawn from what its program last sent,
    /// and its actions sent.
    pub(in crate::app) fn extension_panel_ui(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        panel: &str,
        layout: panels::Layout,
    ) {
        let opened = self.extensions.panel(id, panel).is_some_and(|v| v.opened);
        if !opened && let Err(why) = self.extensions.open_panel(id, panel) {
            crate::app::preferences::hint_verbatim(ui, &why);
            return;
        }
        let Some(view) = self.extensions.panel_mut(id, panel) else {
            return;
        };
        if let Some(error) = view.error.clone() {
            crate::app::preferences::hint_verbatim(ui, &error);
        }
        if view.waiting && view.controls.is_empty() {
            ui.spinner();
        }
        let actions = panels::draw(ui, &format!("{id}/{panel}"), view, layout);
        for action in actions {
            let result = match action {
                panels::Action::Changed { control, value } => {
                    self.extensions.panel_changed(id, panel, &control, value)
                }
                panels::Action::Clicked { control } => {
                    self.extensions.panel_clicked(id, panel, &control)
                }
                panels::Action::Choose {
                    control,
                    folder,
                    extensions,
                } => {
                    self.extension_dialog(PathTarget::Control {
                        extension: id.to_string(),
                        panel: panel.to_string(),
                        control,
                        folder,
                        extensions,
                    });
                    Ok(())
                }
            };
            if let Err(why) = result {
                self.messages.fail(why);
            }
        }
    }

    /// Installs update `at` of the last Check for Updates.
    fn update_extension(&mut self, at: usize) {
        let update = self.extension_page.updates.remove(at);
        self.install_offer(update.offer);
    }

    /// Installs a downloaded package off the UI thread.
    fn install_offer(&mut self, offer: github::Offer) {
        let Some(store) = self.extensions.store().cloned() else {
            return;
        };
        let app = self.extensions.app_version().clone();
        self.extension_work(
            move || {
                super::Done::Installed(
                    store
                        .install_offer(offer, &app)
                        .map(|i| i.manifest.extension.name)
                        .map_err(|e| e.to_string()),
                )
            },
            |why| super::Done::Installed(Err(why)),
        );
    }
}

/// A number setting's control, which `add` draws from the value being
/// dragged, else from `saved`; the value to commit, once the drag ends or a
/// value typed in lands. Nothing is committed while it is dragged, and the
/// value dragged to is kept in `numbers` until then: the setting holds its
/// old value meanwhile, and egui reports a drag's end in a frame that moves
/// nothing, so the value drawn then must be the one dragged to.
fn number_control(
    numbers: &mut HashMap<(String, String), f64>,
    key: (String, String),
    saved: f64,
    add: impl FnOnce(&mut f64) -> egui::Response,
) -> Option<Value> {
    let mut v = numbers.get(&key).copied().unwrap_or(saved);
    let r = add(&mut v);
    if r.dragged() {
        numbers.insert(key, v);
        return None;
    }
    let dragged = numbers.remove(&key).is_some();
    ((dragged && r.drag_stopped()) || r.changed()).then(|| Value::from(v))
}

/// What a manifest declares it reaches, in words.
fn access(m: &rawmakase_extensions::Manifest) -> String {
    let a = &m.access;
    let mut out = vec![match a.files {
        Files::Photos => "the photos RAWmakase hands it".to_string(),
        Files::Any => "any file".to_string(),
    }];
    if a.network {
        out.push("the network".into());
    }
    for device in &a.devices {
        out.push(format!("{device} devices"));
    }
    out.join(", ")
}

/// An extension's state, as its row and page say it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Status {
    Failed,
    Disabled,
    /// On, and missing something to run, such as its program.
    CantRun,
    Running,
    /// On, its program not running now: started when it is needed.
    Ready,
}

impl Status {
    /// `e`'s status, with `access` deciding whether MCP's clients can reach
    /// the editor.
    fn of(e: &Extension, access: LocalAccess) -> Self {
        if e.failed {
            Self::Failed
        } else if !e.enabled() {
            Self::Disabled
        } else if e.problem.is_some() || (e.id() == MCP && access != LocalAccess::Ready) {
            Self::CantRun
        } else if e.running() {
            Self::Running
        } else {
            Self::Ready
        }
    }
    fn text(self) -> &'static str {
        match self {
            Self::Failed => "Failed",
            Self::Disabled => "Disabled",
            Self::CantRun => "Can't run",
            Self::Running => "Running",
            Self::Ready => "Ready",
        }
    }
    /// What the status means for `e`, in a sentence.
    fn explain(self, e: &Extension, access: LocalAccess) -> String {
        match self {
            Self::Failed => "Its program stopped working. Retry it from its page.".to_string(),
            Self::Disabled => "Off: its commands, panels and adapters aren't available.".into(),
            Self::CantRun => e.problem.clone().unwrap_or_else(|| match access {
                LocalAccess::Failed => {
                    "Local access couldn't start, so MCP clients can't connect.".into()
                }
                _ => {
                    "Local access is off, so MCP clients can't connect. Turn it on in its settings."
                        .into()
                }
            }),
            Self::Running => "On, and its program is running.".into(),
            Self::Ready if !e.manifest.runs_in_app() => {
                "On. Its clients start its program when they need it.".into()
            }
            Self::Ready => "On. Its program starts when it is needed.".into(),
        }
    }
    fn color(self, palette: &theme::Palette) -> Color32 {
        match self {
            Self::Failed => palette.danger(),
            Self::CantRun => palette.warning(),
            Self::Running => palette.accent(),
            Self::Disabled | Self::Ready => palette.tone(Tone::FAINT),
        }
    }
}

/// A status's dot and word, laid out, saying `why` on hover.
fn status_label(ui: &mut egui::Ui, status: Status, why: &str) {
    let palette = theme::palette(ui.ctx());
    let (dot, _) = ui.allocate_exact_size(Vec2::new(8., 16.), Sense::hover());
    ui.painter()
        .circle_filled(dot.center(), 3.5, status.color(&palette));
    ui.label(
        egui::RichText::new(status.text())
            .size(text::LABEL)
            .color(palette.tone(Tone::SECONDARY)),
    )
    .on_hover_text(why);
}

/// `text` with the home folder written `~`, as paths are shown elsewhere.
fn home_as_tilde(text: &str) -> String {
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() => text.replace(&home, "~"),
        _ => text.to_string(),
    }
}

/// `add` as wide as the cards, its edges in line with theirs rather than with
/// what they hold. It is laid out in a child the page isn't widened for (a
/// page wider than its scroll area would scroll sideways), then the height it
/// took is taken from the page.
fn flush<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let free = ui.available_rect_before_wrap();
    let rect = egui::Rect::from_min_max(
        egui::pos2(free.left() - space::XL, free.top()),
        egui::pos2(free.right() + space::XL, f32::INFINITY),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    let inner = add(&mut child);
    let height = child.min_rect().height();
    ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    inner
}

/// A fact's name in the install sheet, in the form rows' color.
fn fact(ui: &mut egui::Ui, name: &str) {
    ui.label(egui::RichText::new(name).color(theme::palette(ui.ctx()).tone(Tone::SECONDARY)));
}

/// `text` in one line no wider than `width`, cut with an ellipsis.
fn one_line(
    ui: &egui::Ui,
    text: &str,
    size: f32,
    color: Color32,
    width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.to_string(),
        egui::FontId::proportional(size),
        color,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.));
    ui.fonts_mut(|f| f.layout_job(job))
}

/// Where a table row's columns are: name, version, status, switch and
/// chevron, from `row`'s right end.
struct Columns {
    name: egui::Rangef,
    version: f32,
    status: f32,
    switch: egui::Rect,
    chevron: egui::Pos2,
}

impl Columns {
    fn of(row: egui::Rect) -> Self {
        let chevron = egui::pos2(row.right() - 6., row.center().y);
        let switch = egui::Rect::from_center_size(
            egui::pos2(chevron.x - 30., row.center().y),
            Vec2::new(26., 20.),
        );
        let status = switch.left() - space::L - COLUMN;
        let version = status - space::M - COLUMN;
        Self {
            name: egui::Rangef::new(row.left(), version - space::L),
            version,
            status,
            switch,
            chevron,
        }
    }
}

/// The table's column titles.
fn table_header(ui: &mut egui::Ui) {
    let ui_language = crate::app::ui::i18n::language(ui.ctx());

    let palette = theme::palette(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.), Sense::hover());
    let columns = Columns::of(rect);
    let color = palette.tone(Tone::MUTED);
    let font = egui::FontId::proportional(text::SMALL);
    for (x, title) in [
        (columns.name.min, "Name"),
        (columns.version, "Version"),
        (columns.status, "Status"),
    ] {
        ui.painter().text(
            egui::pos2(x, rect.center().y),
            egui::Align2::LEFT_CENTER,
            ui_language.text(title),
            font.clone(),
            color,
        );
    }
    ui.painter().text(
        egui::pos2(columns.switch.center().x, rect.center().y),
        egui::Align2::CENTER_CENTER,
        ui_language.text("On"),
        font,
        color,
    );
    separator(ui, rect);
}

/// The line under a table row, across the card.
fn separator(ui: &egui::Ui, row: egui::Rect) {
    let palette = theme::palette(ui.ctx());
    ui.painter().hline(
        row.x_range().expand(space::XL),
        row.bottom(),
        Stroke::new(1., palette.tone(Tone::RAISED)),
    );
}

/// One extension's row: its name and source over its description, its
/// version and any update, its state, its switch and a chevron to its page.
/// The row opens the page; the switch turns it on or off.
fn table_row(ui: &mut egui::Ui, row: &Row, last: bool) -> Option<RowClick> {
    let ui_language = crate::app::ui::i18n::language(ui.ctx());

    let palette = theme::palette(ui.ctx());
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &row.name));
    let switch = Columns::of(rect).switch;
    let hovered = response.hovered() && !ui.rect_contains_pointer(switch);
    if hovered {
        ui.painter().rect_filled(
            rect.expand2(Vec2::new(space::M, -2.)),
            crate::app::ui::design::radius::CARD,
            palette.tone(Tone::PANEL),
        );
    }
    let columns = Columns::of(rect);
    let top = rect.center().y - 9.;
    let bottom = rect.center().y + 9.;
    let width = columns.name.span();

    // The badge, then the name in what is left.
    let badge = one_line(
        ui,
        row.badge.0,
        text::SMALL,
        if row.badge.1 {
            palette.warning()
        } else {
            palette.tone(Tone::SECONDARY)
        },
        width / 2.,
    );
    let name = one_line(
        ui,
        &row.name,
        text::BODY,
        palette.tone(Tone::STRONG),
        width - badge.size().x - 16.,
    );
    let name_rect =
        egui::Align2::LEFT_CENTER.anchor_size(egui::pos2(columns.name.min, top), name.size());
    let badge_rect = egui::Rect::from_center_size(
        egui::pos2(name_rect.right() + 8. + badge.size().x / 2. + 5., top),
        badge.size() + Vec2::new(10., 4.),
    );
    ui.painter()
        .galley(name_rect.min, name, Color32::PLACEHOLDER);
    ui.painter().rect_filled(
        badge_rect,
        crate::app::ui::design::radius::CONTROL,
        palette.tone(Tone::RAISED),
    );
    ui.painter().galley(
        badge_rect.center() - badge.size() / 2.,
        badge,
        Color32::PLACEHOLDER,
    );
    let description = one_line(
        ui,
        &row.description,
        text::LABEL,
        palette.tone(Tone::MUTED),
        width,
    );
    ui.painter().galley(
        egui::pos2(columns.name.min, bottom - description.size().y / 2.),
        description,
        Color32::PLACEHOLDER,
    );

    let version_y = if row.update.is_some() {
        top
    } else {
        rect.center().y
    };
    ui.painter().text(
        egui::pos2(columns.version, version_y),
        egui::Align2::LEFT_CENTER,
        &row.version,
        egui::FontId::proportional(text::BODY),
        palette.tone(Tone::SECONDARY),
    );
    if let Some(update) = &row.update {
        ui.painter().text(
            egui::pos2(columns.version, bottom),
            egui::Align2::LEFT_CENTER,
            ui_language.format("{update} available", &[("{update}", update.to_string())]),
            egui::FontId::proportional(text::SMALL),
            palette.accent(),
        );
    }

    ui.painter().circle_filled(
        egui::pos2(columns.status + 3.5, rect.center().y),
        3.5,
        row.status.color(&palette),
    );
    let status = ui.painter().text(
        egui::pos2(columns.status + 13., rect.center().y),
        egui::Align2::LEFT_CENTER,
        row.status.text(),
        egui::FontId::proportional(text::LABEL),
        palette.tone(Tone::SECONDARY),
    );
    ui.interact(
        status.expand(4.),
        response.id.with("status"),
        Sense::hover(),
    )
    .on_hover_text(&row.why);

    icons::paint_at(
        ui.painter(),
        Icon::ChevronRight,
        columns.chevron,
        12.,
        palette.tone(if hovered { Tone::SOFT } else { Tone::DISABLED }),
    );
    if !last {
        separator(ui, rect);
    }
    // Over the row, so a click on it is the switch's alone.
    let switched = crate::app::ui::widgets::switch_in(
        ui,
        columns.switch,
        response.id.with("switch"),
        row.enabled,
        &format!("Enable {}", row.name),
    )
    .clicked();
    if switched {
        Some(RowClick::Switch)
    } else if response.clicked() {
        Some(RowClick::Open)
    } else {
        None
    }
}

/// The tabs of an extension's page, with a line under them; the one
/// clicked, if another.
fn section_tabs(ui: &mut egui::Ui, sections: &[Section], current: Section) -> Option<Section> {
    let palette = theme::palette(ui.ctx());
    let mut chosen = None;
    let row = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::XL;
        for &section in sections {
            let selected = section == current;
            let galley = ui.painter().layout_no_wrap(
                section.title().to_string(),
                egui::FontId::proportional(text::BODY),
                palette.tone(if selected { Tone::STRONG } else { Tone::MUTED }),
            );
            let (rect, response) =
                ui.allocate_exact_size(galley.size() + Vec2::new(0., 14.), Sense::click());
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::SelectableLabel,
                    true,
                    selected,
                    section.title(),
                )
            });
            let at = egui::pos2(rect.left(), rect.center().y - galley.size().y / 2.);
            if response.hovered() && !selected {
                ui.painter()
                    .galley_with_override_text_color(at, galley, palette.tone(Tone::TEXT));
            } else {
                ui.painter().galley(at, galley, Color32::PLACEHOLDER);
            }
            if selected {
                ui.painter().rect_filled(
                    egui::Rect::from_min_max(
                        egui::pos2(rect.left(), rect.bottom() - 2.),
                        rect.right_bottom(),
                    ),
                    1.,
                    palette.accent(),
                );
            }
            if response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
                && !selected
            {
                chosen = Some(section);
            }
        }
    });
    let line = row.response.rect;
    ui.painter().hline(
        ui.max_rect().x_range(),
        line.bottom(),
        Stroke::new(1., palette.tone(Tone::RAISED)),
    );
    chosen
}

/// A setting's help line, its `https://` links opening in the browser, so an
/// extension can point to how to set it up: written `[text](https://…)` they
/// show their text, written bare their address.
pub(in crate::app) fn setting_help(ui: &mut egui::Ui, text: &str) {
    let parts = help_parts(text);
    if let [(text, None)] = parts[..] {
        return crate::app::preferences::hint_verbatim(ui, text);
    }
    let muted = crate::app::ui::theme::palette(ui.ctx()).tone(crate::app::ui::design::Tone::MUTED);
    let size = crate::app::ui::design::text::LABEL;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.;
        for (part, url) in parts {
            match url {
                Some(url) => {
                    if ui
                        .link(egui::RichText::new(part).size(size))
                        .on_hover_text(url)
                        .clicked()
                    {
                        let _ = crate::platform::web::open(url);
                    }
                }
                None => {
                    ui.label(egui::RichText::new(part).size(size).color(muted));
                }
            }
        }
    });
}

/// `text` cut into its runs of plain text (`None`) and its links, each with
/// what it shows and its `https://` address: `[text](https://…)`, or a bare
/// address ending before whitespace and any closing punctuation.
fn help_parts(text: &str) -> Vec<(&str, Option<&str>)> {
    const SCHEME: &str = "https://";
    /// The `[label](https://…)` at the start of `s`: its label, address and
    /// length.
    fn written(s: &str) -> Option<(&str, &str, usize)> {
        let rest = s.strip_prefix('[')?;
        let close = rest.find(']')?;
        let label = &rest[..close];
        let after = rest[close + 1..].strip_prefix('(')?;
        let end = after.find(')')?;
        let url = &after[..end];
        let shaped = !label.trim().is_empty()
            && !label.contains('[')
            && url.starts_with(SCHEME)
            && url.len() > SCHEME.len()
            && !url.contains(char::is_whitespace);
        shaped.then_some((label, url, 1 + close + 2 + end + 1))
    }
    let mut parts = Vec::new();
    // Where the plain text not yet pushed starts, and where to look next.
    let (mut plain, mut from) = (0, 0);
    while let Some(found) = text[from..].find(['[', 'h']) {
        let start = from + found;
        let tail = &text[start..];
        let link = if let Some((label, url, len)) = written(tail) {
            Some((label, url, len))
        } else if tail.starts_with(SCHEME) {
            let end = tail.find(char::is_whitespace).unwrap_or(tail.len());
            let url = tail[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', ')']);
            (url.len() > SCHEME.len()).then_some((url, url, url.len()))
        } else {
            None
        };
        let Some((label, url, len)) = link else {
            // Not a link here: on past this character.
            from = start + tail.chars().next().map_or(1, char::len_utf8);
            continue;
        };
        if start > plain {
            parts.push((&text[plain..start], None));
        }
        parts.push((label, Some(url)));
        plain = start + len;
        from = plain;
    }
    if plain < text.len() || parts.is_empty() {
        parts.push((&text[plain..], None));
    }
    parts
}

/// Whether setting `s` shows: always, or while the setting its
/// `visible-when` names has that value (its default while unset).
pub(in crate::app) fn setting_shown(
    all: &[Setting],
    values: &serde_json::Map<String, Value>,
    s: &Setting,
) -> bool {
    let Some(when) = &s.visible_when else {
        return true;
    };
    let value = values.get(&when.setting).or_else(|| {
        all.iter()
            .find(|o| o.id == when.setting)
            .map(|o| &o.default)
    });
    value.is_some_and(|v| same_value(v, &when.equals))
}

/// Whether two setting values are the same: numbers by their value, so a
/// manifest's `3` is a control's `3.0`.
pub(in crate::app) fn same_value(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(a), Some(b)) => a == b,
        _ => a == b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_keeps_extension_panel_diagnostic_codes_verbatim() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut editor = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        editor.extensions = super::super::Host::with_example_for_tests(dir.path());
        let extension = editor.extensions.extensions.first_mut().unwrap();
        let id = extension.id().to_string();
        extension.panels.insert(
            "language-error".into(),
            super::super::PanelView {
                opened: true,
                error: Some("Offline".into()),
                ..Default::default()
            },
        );
        crate::app::ui::i18n::set_language(&ctx, crate::app::ui::i18n::Language::SimplifiedChinese);
        let mut texts = Vec::new();
        for _ in 0..3 {
            let mut out = ctx.run_ui(Default::default(), |ui| {
                editor.extension_panel_ui(ui, &id, "language-error", panels::Layout::Page);
            });
            out.textures_delta.clear();
            texts = out
                .shapes
                .into_iter()
                .filter_map(|shape| match shape.shape {
                    egui::Shape::Text(text) => Some(text.galley.text().to_string()),
                    _ => None,
                })
                .collect();
        }
        assert!(texts.iter().any(|text| text == "Offline"), "{texts:?}");
        assert!(!texts.iter().any(|text| text == "离线"), "{texts:?}");
    }

    #[test]
    fn language_keeps_manifest_choice_accessibility_names_verbatim() {
        use crate::app::ui::i18n::{Language, set_language};
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut editor = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        set_language(&ctx, Language::SimplifiedChinese);
        let setting = serde_json::from_value(serde_json::json!({
            "id": "mode", "name": "Name", "control": {"choice": ["Cancel"]}, "default": "Cancel"
        }))
        .unwrap();
        let mut tree = None;
        for _ in 0..3 {
            let mut out = ctx.run_ui(Default::default(), |ui| {
                editor.setting_control(
                    ui,
                    FormOf::Page,
                    "dev.test.language",
                    &setting,
                    &Value::from("Cancel"),
                );
            });
            out.textures_delta.clear();
            tree = out.platform_output.accesskit_update;
        }
        let tree = tree.unwrap();
        assert!(tree.nodes.iter().any(|(_, n)| n.label() == Some("Name")));
        assert!(!tree.nodes.iter().any(|(_, n)| n.label() == Some("名称")));
    }

    /// A frame drawing a Number setting saved at 0.5 as the page draws it,
    /// given `events`; where the control is.
    fn number_frame(
        ctx: &egui::Context,
        numbers: &mut HashMap<(String, String), f64>,
        events: Vec<egui::Event>,
        committed: &mut Vec<Value>,
    ) -> egui::Pos2 {
        let mut rect = egui::Rect::NOTHING;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(400., 200.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let key = ("ext".to_string(), "amount".to_string());
                    committed.extend(number_control(numbers, key, 0.5, |v| {
                        let r = ui.add(egui::DragValue::new(v).range(0. ..=100.));
                        rect = r.rect;
                        r
                    }));
                });
            },
        );
        output.textures_delta.clear();
        rect.center()
    }

    #[test]
    fn a_help_line_s_web_addresses_are_links() {
        let link = |text, url| (text, Some(url));
        assert_eq!(
            help_parts("No account? See https://example.com/key.md, then paste it."),
            [
                ("No account? See ", None),
                link("https://example.com/key.md", "https://example.com/key.md"),
                (", then paste it.", None),
            ]
        );
        // A link written [text](address) shows its text.
        assert_eq!(
            help_parts("From fal.ai. [How to get one](https://example.com/key.md#fal)."),
            [
                ("From fal.ai. ", None),
                link("How to get one", "https://example.com/key.md#fal"),
                (".", None),
            ]
        );
        // Only https: anything else stays text, written either way.
        assert_eq!(
            help_parts("http://example.com file:///etc [x](http://example.com)"),
            [(
                "http://example.com file:///etc [x](http://example.com)",
                None
            )]
        );
        assert_eq!(
            help_parts("Plain [brackets] (too)."),
            [("Plain [brackets] (too).", None)]
        );
        // With no text, the address in it is a bare one.
        assert_eq!(
            help_parts("[](https://example.com)"),
            [
                ("[](", None),
                link("https://example.com", "https://example.com"),
                (")", None),
            ]
        );
        // A bare prefix is text, and the address after it still a link.
        assert_eq!(
            help_parts("Use https:// URLs; see https://example.com/setup"),
            [
                ("Use https:// URLs; see ", None),
                link("https://example.com/setup", "https://example.com/setup"),
            ]
        );
    }

    #[test]
    fn a_setting_shows_while_the_one_it_names_has_its_value() {
        let manifest = rawmakase_extensions::protocol::manifest::Manifest::parse(
            r#"[extension]
id = "dev.example.keys"
name = "Keys"
version = "0.1.0"
rawmakase = ">=0.5"
api = 3

[program]
path = "bin/keys"

[[setting]]
id = "provider"
control = { segmented = ["fal.ai", "Replicate"] }
default = "fal.ai"

[[setting]]
id = "fal-key"
control = "secret"
default = ""
visible-when = { setting = "provider", equals = "fal.ai" }

[[setting]]
id = "replicate-token"
control = "secret"
default = ""
visible-when = { setting = "provider", equals = "Replicate" }
"#,
        )
        .unwrap();
        let shown = |values: serde_json::Map<String, Value>| -> Vec<&str> {
            manifest
                .settings
                .iter()
                .filter(|s| setting_shown(&manifest.settings, &values, s))
                .map(|s| s.id.as_str())
                .collect()
        };
        // Unset: the other setting's default decides.
        assert_eq!(shown(Default::default()), ["provider", "fal-key"]);
        let mut values = serde_json::Map::new();
        values.insert("provider".into(), Value::String("Replicate".into()));
        assert_eq!(shown(values), ["provider", "replicate-token"]);
    }

    #[test]
    fn a_number_dragged_commits_where_it_was_let_go() {
        let ctx = egui::Context::default();
        let mut numbers = HashMap::new();
        let mut committed = Vec::new();
        let start = number_frame(&ctx, &mut numbers, Vec::new(), &mut committed);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let press = vec![egui::Event::PointerMoved(start), button(start, true)];
        number_frame(&ctx, &mut numbers, press, &mut committed);
        let mut at = start;
        for _ in 0..4 {
            at.x += 10.;
            let moved = vec![egui::Event::PointerMoved(at)];
            number_frame(&ctx, &mut numbers, moved, &mut committed);
            assert!(committed.is_empty(), "nothing is committed mid-drag");
        }
        number_frame(&ctx, &mut numbers, vec![button(at, false)], &mut committed);
        number_frame(&ctx, &mut numbers, Vec::new(), &mut committed);
        let [value] = &committed[..] else {
            panic!("one commit, on release: {committed:?}")
        };
        let value = value.as_f64().unwrap();
        assert!(value > 20., "committed {value}, not the value dragged to");
        assert!(numbers.is_empty());
    }
}
