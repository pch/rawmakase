//! Export commands. The dialog lives in `dialog`; the export itself (planning,
//! rendering, file writing) in `crate::export`. Every export, of one photo or the
//! whole selection, goes through the app's one export queue and runs while you keep
//! editing; the top bar shows its progress, and what could not be exported stays
//! there until it is dismissed. Send To sends each file to an extension's
//! export destination as the batch writes it (`delivery`), and the top bar
//! says how that went after what was exported.
mod delivery;
mod dialog;
mod presets;
mod watermark_editor;

use crate::app::export::naming::editor::{self, NameEditor};
use crate::app::export::naming::read::{self as name_read, NameRead, Reads, Status, ToRead};
use crate::app::ui::design::{self, Tone, inset, radius, space, text};

use crate::app::Module;
use crate::catalog::PhotoId;

use crate::app::ui::theme;
use crate::app::ui::widgets::plural;
use crate::app::{Editor, worker::Event};
use crate::export::{
    assemble::Values,
    batch::{self, BatchPhoto, Edit, Outcome, Unplanned},
    job::Photo,
    queue::Queue,
};
use crate::export_settings::{Existing, ExportSettings, NameFields, NameTemplate};
use eframe::egui::{self, Color32, Sense, Vec2};
use std::{collections::HashMap, path::PathBuf};

/// One photo an Export acts on.
#[derive(Clone, Debug)]
struct Chosen {
    /// Its catalog id; `None` for a photo opened without a catalog.
    id: Option<PhotoId>,
    source: PathBuf,
    name: String,
    /// The photo open in Develop: exported with its edit as shown.
    open: bool,
    /// What its exported name is made from: the catalog's, read when Export
    /// was chosen, and the file's once read (`naming::read`).
    fields: NameFields,
    /// Its place among the photos chosen, those left out counted.
    place: usize,
}

/// The photos an Export acts on, fixed when it is chosen.
#[derive(Clone, Debug, Default)]
struct Scope {
    photos: Vec<Chosen>,
    /// How many photos were chosen, those left out counted.
    chosen: usize,
    /// Photos chosen that can't be exported: their names and why.
    left_out: Vec<(String, String)>,
}
impl Scope {
    /// Its photo has no catalog: what its name needs is all in its file.
    fn standalone(&self) -> bool {
        self.photos.iter().any(|p| p.id.is_none())
    }
    /// Some photo's title, caption, copyright or creator is its file's.
    fn lacks_descriptive(&self) -> bool {
        self.photos.iter().any(|p| p.fields.lacks_descriptive())
    }
}

/// A batch whose files already exist, waiting for the answer to Ask.
struct Pending {
    batch: Vec<BatchPhoto>,
    settings: ExportSettings,
    watermark: Option<crate::watermark::Watermark>,
    left_out: Vec<(String, String)>,
    conflicts: Vec<PathBuf>,
    /// Preflight extension-filter issues waiting for user confirmation before queueing.
    filter_preflight: Option<crate::app::extensions::filters::ExportFilterPreflight>,
    /// Detached filter registry snapshot captured before preflight so the queued
    /// export renders with the exact same registry that passed preflight.
    filter_host: crate::app::extensions::filters::FilterHost,
    /// Multi-tab export group this batch belongs to, if started by `export_ticked`.
    group: Option<u64>,
}

/// Settings waiting for background filename metadata reads before exporting.
struct Waiting {
    settings: ExportSettings,
    /// Multi-tab export group this tab belongs to, if started by `export_ticked`.
    group: Option<u64>,
    /// Extension filter generation already confirmed for `group`.
    confirmed_filter_gen: Option<u64>,
}

/// What a queued batch's outcomes are reported against.
struct Queued {
    names: Vec<String>,
    left_out: Vec<(String, String)>,
    /// What happens once it is written.
    after: crate::export_settings::AfterExport,
    /// Edit In's batch: its files go on to the catalog and the editor.
    editing: Option<crate::app::edit_in::Sending>,
    /// Its delivery to Send To's destination, by id.
    delivery: Option<String>,
    /// Output paths this batch plans to write, so later batches planned while
    /// it is still queued treat them as existing.
    targets: Vec<PathBuf>,
}

/// What finished exports could not do, kept until it is dismissed.
#[derive(Clone, Debug, Default)]
pub(in crate::app) struct Summary {
    exported: usize,
    total: usize,
    /// Photos exported with something to say.
    noted: usize,
    /// Photos not exported, with why.
    problems: Vec<(String, String)>,
    /// What exported photos had to say, each note on its own.
    notes: Vec<(String, String)>,
}
impl Summary {
    /// "Exported 148 of 150 · 2 not exported · 1 with notes".
    fn line(&self) -> String {
        let mut line = format!("Exported {} of {}", self.exported, self.total);
        if !self.problems.is_empty() {
            line.push_str(&format!(" · {} not exported", self.problems.len()));
        }
        if self.noted > 0 {
            line.push_str(&format!(" · {} with notes", self.noted));
        }
        line
    }
    /// What it has to say photo by photo, one per line.
    fn details(&self) -> String {
        let mut lines = Vec::new();
        for (title, rows) in [
            ("Not exported", &self.problems),
            ("Exported, with notes", &self.notes),
        ] {
            if !rows.is_empty() {
                lines.push(title.to_string());
                lines.extend(
                    rows.iter()
                        .map(|(name, reason)| format!("{name}: {reason}")),
                );
            }
        }
        lines.join(
            "
",
        )
    }
}

#[derive(Default)]
pub(in crate::app) struct Exports {
    /// The dialog is open, editing `draft` for `scope`.
    pub(in crate::app) dialog: bool,
    pub(in crate::app) draft: ExportSettings,
    scope: Scope,
    /// A host folder chooser is open for the export destination.
    pub(in crate::app) picking: bool,
    /// The Ask question for a batch's existing files.
    pending: Option<Pending>,
    queue: Option<Queue>,
    queued: HashMap<u64, Queued>,
    /// Send To's deliveries under way, by id.
    deliveries: std::collections::BTreeMap<String, delivery::Delivery>,
    /// How many deliveries have begun, for the next one's id.
    deliveries_begun: u64,
    /// Send To's options being typed or dragged.
    option_form: crate::app::extensions::SettingForm,
    /// The Watermark Editor, over the dialog.
    watermark_editor: Option<watermark_editor::WatermarkEditor>,
    /// Saved watermarks, read when the dialog opens and after the editor
    /// saves one.
    watermarks: Vec<crate::watermark::Watermark>,
    /// What the scope's names need from its files, read in the background.
    read: NameRead,
    /// Export with Previous's (or a checked tab's) settings, waiting for `read`.
    waiting: Option<Waiting>,
    /// The Filename Template Editor, over the dialog.
    name_editor: Option<NameEditor>,
    /// The saved file-name templates, read when the dialog opens.
    saved: crate::app::export::naming::presets::Library,
    /// Export presets, listed on the dialog's left.
    presets: presets::ExportPresets,
    /// What the next export saves as the last export's instead of its own
    /// settings: a ticked preset's, without the folder named after it.
    save_as: Option<ExportSettings>,
    /// Tests: an export doesn't save its settings as the last export's.
    unsaved_settings: bool,
    /// The temporary files of the exports this editor started that are being
    /// written (its queued batches and its control interface's outputs),
    /// deleted as it quits ([`Exports::remove_unfinished`]).
    in_flight: crate::export::InFlight,
}

impl Exports {
    pub(in crate::app) fn with_batch_subfolders(batch_subfolders: bool) -> Self {
        let mut exports = Self::default();
        exports.presets.batch_subfolders = batch_subfolders;
        exports
    }
    pub(in crate::app) fn batch_subfolders(&self) -> bool {
        self.presets.batch_subfolders
    }
    /// The editor's exports in flight, for an export it starts outside its
    /// queue (a control interface's output) to be known to them.
    pub(in crate::app) fn in_flight(&self) -> crate::export::InFlight {
        self.in_flight.clone()
    }
    /// Deletes the temporary files of the exports this editor started that
    /// are still being written, as it quits without waiting for them; another
    /// editor's, or a library's, are left alone.
    pub(in crate::app) fn remove_unfinished(&self) -> impl FnOnce() + Send + 'static {
        let in_flight = self.in_flight.clone();
        move || in_flight.remove_unfinished()
    }
    /// Send To's options being typed or dragged.
    pub(in crate::app) fn option_form(&mut self) -> &mut crate::app::extensions::SettingForm {
        &mut self.option_form
    }
    /// Stops the export queue at exit, cancelling the running batch; its thread,
    /// to wait for.
    pub(in crate::app) fn close(&mut self) -> Option<std::thread::JoinHandle<()>> {
        self.queue.as_mut().and_then(Queue::close)
    }
}

impl Editor {
    /// Export…: the dialog for the photos chosen now, starting from the last
    /// export's choices.
    pub(in crate::app) fn open_export_dialog(&mut self) {
        if let Some(scope) = self.export_scope() {
            self.show_export_dialog(scope);
        }
    }
    /// Export with Previous: the last export's choices, without the dialog.
    pub(in crate::app) fn export_with_previous(&mut self) {
        self.export_previous(ExportSettings::load_from(&settings_file()));
    }
    /// Export… or Export with Previous from a photo's menu, for the photos it
    /// acts on (`ids`) rather than the photos [`Self::export_scope`] chooses.
    pub(in crate::app) fn export_photos(&mut self, ids: Vec<PhotoId>, previous: bool) {
        let Some(scope) = self.export_scope_of(ids) else {
            return;
        };
        match previous
            .then(|| ExportSettings::load_from(&settings_file()))
            .flatten()
        {
            Some(settings) => self.export_scope_with(scope, settings),
            None => self.show_export_dialog(scope),
        }
    }
    /// Export with Previous with the last export's settings, if any.
    fn export_previous(&mut self, previous: Option<ExportSettings>) {
        match previous {
            Some(settings) => {
                if let Some(scope) = self.export_scope() {
                    self.export_scope_with(scope, settings);
                }
            }
            None => self.open_export_dialog(),
        }
    }
    fn show_export_dialog(&mut self, scope: Scope) {
        self.exports.read.cancel();
        self.exports.scope = scope;
        self.exports.draft = ExportSettings::load_from(&settings_file()).unwrap_or_default();
        self.exports.watermarks = self.watermarks().presets();
        self.exports.saved = crate::app::export::naming::presets::Library::load();
        self.exports.presets.open(presets::folder());
        self.exports.dialog = true;
    }
    /// Opens the Watermark Editor over the Export dialog, as its button does.
    #[cfg(test)]
    pub(in crate::app) fn open_watermark_editor(&mut self, ctx: &egui::Context) {
        self.exports.watermark_editor = Some(watermark_editor::WatermarkEditor::new(
            Default::default(),
            self.watermarks(),
            ctx,
        ));
    }
    /// Opens the Filename Template Editor over the Export dialog on `tokens`.
    #[cfg(test)]
    pub(in crate::app) fn open_name_editor(&mut self, tokens: &str) {
        self.exports.name_editor = Some(NameEditor::new(
            tokens,
            crate::app::export::naming::presets::Preset::Custom,
        ));
    }
    /// Exports `scope` with `settings`, without the dialog.
    fn export_scope_with(&mut self, scope: Scope, settings: ExportSettings) {
        self.export_scope_with_group(scope, settings, None, None);
    }
    /// Exports `scope` with `settings`, tagging multi-tab batches with `group`
    /// and any already-confirmed extension filter generation.
    fn export_scope_with_group(
        &mut self,
        scope: Scope,
        settings: ExportSettings,
        group: Option<u64>,
        confirmed_filter_gen: Option<u64>,
    ) {
        self.exports.read.cancel();
        self.exports.scope = scope;
        // Names that need the files wait for them, in a small window that can
        // cancel.
        if self.names_wait(&settings.name_template()) {
            self.exports.waiting = Some(Waiting {
                settings,
                group,
                confirmed_filter_gen,
            });
        } else {
            self.export_with_group(settings, group, confirmed_filter_gen);
        }
    }
    /// The photos the Export dialog is open for, if it is.
    #[cfg(test)]
    pub(in crate::app) fn export_dialog_photos(&self) -> Option<Vec<PhotoId>> {
        self.exports.dialog.then(|| {
            self.exports
                .scope
                .photos
                .iter()
                .filter_map(|p| p.id)
                .collect()
        })
    }
    /// The Export dialog or its existing-file question is showing.
    pub(in crate::app) fn export_modal(&self) -> bool {
        self.exports.dialog
            || self.exports.pending.is_some()
            || self.exports.watermark_editor.is_some()
            || self.exports.name_editor.is_some()
            || self.exports.waiting.is_some()
    }
    /// An export is running or waiting.
    pub(in crate::app) fn exporting(&self) -> bool {
        self.exports.queue.as_ref().is_some_and(Queue::busy)
    }

    /// How many Edit In batches are queued and not yet taken back by the
    /// editor, which their finished events are on a frame: what a test that
    /// runs no frames can count, where [`Editor::exporting`] turns false as
    /// soon as the export's own thread is done.
    #[cfg(test)]
    pub(in crate::app) fn rendering_for_editing(&self) -> usize {
        self.exports
            .queued
            .values()
            .filter(|q| q.editing.is_some())
            .count()
    }

    /// The photos Export acts on: the Library's selection, or in Develop the
    /// Filmstrip's when the open photo is part of it, else the open photo. Says why
    /// and returns `None` when there is nothing to export, or the open photo is
    /// among them and its edit is not final yet.
    fn export_scope(&mut self) -> Option<Scope> {
        let open = self.core.document.catalog_photo;
        let ids = match &self.core.library {
            Some(l) if self.core.module == Module::Library => l.selected_photos(),
            Some(l) => match open {
                Some(open) if l.is_selected(open) => l.selected_photos(),
                Some(open) => vec![open],
                None => Vec::new(),
            },
            None => Vec::new(),
        };
        self.export_scope_of(ids)
    }
    /// [`Self::export_scope`] for these catalog photos; with none, the photo
    /// open without a catalog, if any.
    fn export_scope_of(&mut self, ids: Vec<PhotoId>) -> Option<Scope> {
        let open = self.core.document.catalog_photo;
        let shown = self.core.document.path.is_some() && self.core.document.full().is_some();
        let mut scope = Scope::default();
        match &self.core.library {
            Some(l) if !ids.is_empty() => {
                for id in ids {
                    let Some(photo) = l.photo(id) else {
                        continue;
                    };
                    let place = scope.chosen;
                    scope.chosen += 1;
                    let name = format!(
                        "{}{}",
                        photo.filename,
                        crate::app::library::copy_suffix(photo)
                    );
                    let open = open == Some(id) && shown;
                    // The open photo too: it is decoded again from its file.
                    match l.export_refusal(id) {
                        Some(refusal) => scope.left_out.push((name, refusal.label())),
                        None => scope.photos.push(Chosen {
                            id: Some(id),
                            source: photo.path.clone(),
                            name,
                            open,
                            fields: NameFields::default(),
                            place,
                        }),
                    }
                }
            }
            // A photo opened without a catalog, still where it was opened from.
            _ if shown && open.is_none() => {
                let source = self.core.document.path.clone().unwrap_or_default();
                if !source.is_file() {
                    self.core
                        .messages
                        .warn(format!("{} can't be exported: Offline", source.display()));
                    return None;
                }
                scope.chosen = 1;
                scope.photos.push(Chosen {
                    id: None,
                    // Its capture time and info are its file's: read in the
                    // background when its name needs them.
                    fields: NameFields::default(),
                    place: 0,
                    name: source
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into(),
                    source,
                    open: true,
                });
            }
            _ => {}
        }
        if scope.photos.is_empty() {
            let text: String = match scope.left_out.as_slice() {
                [] => "Select a photo to export".into(),
                [(name, why)] => format!("{name} can't be exported: {why}"),
                left_out => format!("None of the {} photos can be exported", left_out.len()),
            };
            self.core.messages.warn(text);
            return None;
        }
        if scope.photos.iter().any(|p| p.open)
            && let Some(why) = self.open_photo_unready()
        {
            self.core
                .messages
                .warn(format!("Export waits for the open photo: {why}"));
            return None;
        }
        // Metadata typed in the Library goes in the names and the files.
        if !self.commit_library_drafts() {
            self.core
                .messages
                .fail(format!("Export stopped: {}", self.core.messages.line()));
            return None;
        }
        // What the names are made from, as the catalog has it now, in one
        // reading: the Example and the files named agree whatever changes.
        let ids: Vec<PhotoId> = scope.photos.iter().filter_map(|p| p.id).collect();
        if let Some(l) = &self.core.library
            && !ids.is_empty()
        {
            match l.session.catalog().name_fields(&ids) {
                Ok(fields) => {
                    let chosen = scope.photos.iter_mut().filter(|p| p.id.is_some());
                    for (chosen, fields) in chosen.zip(fields) {
                        chosen.fields = fields;
                    }
                }
                Err(e) => {
                    self.core.messages.fail(format!(
                        "Export stopped: the catalog could not be read: {e:#}"
                    ));
                    return None;
                }
            }
        }
        // The region's number format, read once with the fields.
        let decimal = crate::export_settings::Decimal(crate::platform::locale::decimal_separator());
        for photo in &mut scope.photos {
            photo.fields.decimal = decimal;
        }
        Some(scope)
    }

    /// Whether `template` needs what the scope's files give.
    fn names_need_files(&self, template: &NameTemplate) -> bool {
        let scope = &self.exports.scope;
        !scope.photos.is_empty()
            && template
                .needs()
                .and(name_read::file_sourced(
                    scope.standalone(),
                    scope.lacks_descriptive(),
                ))
                .any()
    }
    /// Whether names by `template` wait for the scope's files: it needs
    /// them, and they are being read; started here the first time.
    fn names_wait(&mut self, template: &NameTemplate) -> bool {
        if !self.names_need_files(template) {
            return false;
        }
        match self.exports.read.status() {
            Status::Idle => {
                let photos = self
                    .exports
                    .scope
                    .photos
                    .iter()
                    .map(|p| ToRead {
                        path: p.source.clone(),
                        standalone: p.id.is_none(),
                        descriptive: p.fields.lacks_descriptive(),
                        lenses: self.core.libraries.lenses.clone(),
                    })
                    .collect();
                self.exports
                    .read
                    .start(photos, self.core.tx.clone(), self.core.wake.clone());
                true
            }
            Status::Reading { .. } => true,
            Status::Ready | Status::Failed(_) => false,
        }
    }
    /// What `template`'s names wait for or lack from the files: `None` when
    /// they need nothing from them, or have it.
    fn names_read_status(&self, template: &NameTemplate) -> Option<Status> {
        match self.exports.read.status() {
            Status::Ready => None,
            status if self.names_need_files(template) => Some(status),
            _ => None,
        }
    }

    /// The scope's files were read: their fields go in its photos, and Export
    /// with Previous goes on, or (when they could not be read) opens the
    /// dialog to say so. A read of another scope is dropped.
    pub(in crate::app) fn names_read(&mut self, request: u64, read: Result<Reads, String>) {
        let Some((read, failed)) = self.exports.read.finished(request, read) else {
            return;
        };
        // What could be read goes in, whether or not all could.
        for (chosen, read) in self.exports.scope.photos.iter_mut().zip(read) {
            if let Some(read) = read {
                name_read::fill(&mut chosen.fields, read, chosen.id.is_none());
            }
        }
        let Some(waiting) = self.exports.waiting.take() else {
            return;
        };
        match failed {
            None => self.export_with_group(
                waiting.settings,
                waiting.group,
                waiting.confirmed_filter_gen,
            ),
            Some(why) => {
                self.core.messages.warn(format!(
                    "Photo info could not be read for the file names: {why}"
                ));
                // A ticked preset's own settings, not with the folder its
                // batch named after it, so Update and Export with Previous
                // keep the preset as it was.
                self.exports.draft = self.exports.save_as.take().unwrap_or(waiting.settings);
                self.exports.watermarks = self.watermarks().presets();
                // Ticked presets still to come follow once it is closed.
                // Opened this way, it lists the presets too.
                self.exports.presets.open(presets::folder());
                self.exports.dialog = true;
            }
        }
    }

    /// The Filename Template Editor over the dialog: its Example is the
    /// first photo named by the template being edited, as the export would
    /// name it, its files read first if it needs them; Done makes the
    /// template the dialog's.
    fn name_editor_window(&mut self, ctx: &egui::Context) {
        let Some(parsed) = self.exports.name_editor.as_ref().map(NameEditor::parsed) else {
            return;
        };
        let mut settings = self.exports.draft.clone();
        let example = match &parsed {
            Ok(template) => {
                settings.choose_tokens(&template.to_lightroom());
                let named = settings.name_template();
                self.names_wait(&named);
                let status = self.names_read_status(&named);
                let first = self.exports.scope.photos.first();
                let (source, fields, place) = first
                    .map(|p| (p.source.clone(), p.fields.clone(), p.place))
                    .unwrap_or_default();
                let at = crate::export_settings::NameContext {
                    index: place,
                    total: self.exports.scope.chosen.max(1),
                    fields: &fields,
                };
                let (name, notes) = settings.file_name_for(&source, &at);
                match status {
                    Some(Status::Reading { .. }) => ("Reading photo info…".to_string(), Vec::new()),
                    Some(Status::Failed(why)) => {
                        (name, vec![format!("photo info could not be read: {why}")])
                    }
                    _ => (name, notes),
                }
            }
            Err(_) => (String::new(), Vec::new()),
        };
        let Some(name_editor) = self.exports.name_editor.as_mut() else {
            return;
        };
        match name_editor.show(ctx, &example, &mut self.exports.saved) {
            editor::Outcome::Open => {}
            editor::Outcome::Done(template) => {
                self.exports.draft.choose_tokens(&template.to_lightroom());
                self.exports.name_editor = None;
            }
            editor::Outcome::Cancel => self.exports.name_editor = None,
        }
    }

    /// Export with Previous waiting for the files its names need: how far,
    /// and Cancel.
    fn export_waiting(&mut self, ctx: &egui::Context) {
        if self.exports.waiting.is_none() {
            return;
        }
        let palette = theme::palette(ctx);
        let line = match self.exports.read.status() {
            Status::Reading { done, total } => {
                format!("Reading photo info for the file names… {done} of {total}")
            }
            _ => "Reading photo info for the file names…".into(),
        };
        let mut cancel = false;
        let response = egui::Modal::new(egui::Id::new("export-names-reading"))
            .frame(
                crate::app::ui::widgets::modal_frame(&palette)
                    .inner_margin(design::margin_same(inset::DIALOG)),
            )
            .show(ctx, |ui| {
                crate::app::ui::widgets::name_dialog(ui, &line);
                ui.set_width(360.);
                ui.label(
                    egui::RichText::new(line)
                        .size(text::LARGE)
                        .color(palette.tone(Tone::TEXT)),
                );
                ui.add_space(space::XL);
                cancel = ui.button("Cancel").clicked();
            });
        if cancel || response.should_close() {
            self.exports.read.cancel();
            self.exports.waiting = None;
            self.exports.scope = Scope::default();
            // A ticked preset's, saved as the last export's only if it runs.
            self.exports.save_as = None;
            self.core.messages.note("Export cancelled");
        }
    }

    /// Why the open photo's edit is not final yet, if it is not: what it shows
    /// would not be what is exported.
    pub(in crate::app) fn open_photo_unready(&self) -> Option<&'static str> {
        let d = &self.core.document;
        if d.metadata.is_none() || d.full().is_none() {
            Some("it is still loading")
        } else if d.pending_lightroom.is_some() {
            Some("its Lightroom edit is still being applied")
        } else if d.auto.is_running() {
            Some("Auto is still working on it")
        } else if d.edit.save_state().is_protected() {
            Some("its edit is protected, as the file changed since it was saved")
        } else if self.core.importing.is_some() {
            Some("camera profiles are still being imported")
        } else if d.upright.is_running()
            // On the half-size draft it starts once the full size is here.
            || (d.edit.recipe().upright.needs_analysis() && d.largest().is_none())
        {
            Some("Upright is still analysing it")
        } else if d.edit.recipe().upright.needs_analysis() {
            // An analysis that failed: the mode has no corrections to export
            // with until it is chosen again.
            Some("Upright couldn't analyse it; choose its mode again")
        } else if d.straighten.is_running() || d.edit.recipe().straighten_pending() {
            Some("Auto straighten is still measuring it")
        } else {
            None
        }
    }

    /// The open photo as it is now, with its catalog rating, label and keywords.
    pub(in crate::app) fn export_photo(&mut self) -> Option<Photo> {
        let catalog = self
            .core
            .document
            .catalog_photo
            .and_then(|id| self.core.library.as_ref()?.photo(id));
        let values = match (catalog, self.core.library.as_ref()) {
            (Some(p), Some(library)) => {
                // The photo's keywords and people's are read in one transaction, as
                // a batch export's are: a person deleted between two reads would
                // otherwise keep their name over a keyword under theirs.
                let read = library
                    .session
                    .catalog()
                    .export_read(&[p.id], crate::catalog::PeopleInExport::LeftOut)
                    .and_then(|read| {
                        let record = read
                            .records
                            .into_iter()
                            .next()
                            .ok_or_else(|| anyhow::anyhow!("the photo is gone"))?;
                        // As Remove Person Info's default has it: people's keywords
                        // stay out of an output nothing chose them for.
                        let mut keywords = record.keywords;
                        People::of(read.person_keywords, read.keyword_tree)
                            .leave_out(&mut keywords);
                        Ok(Values {
                            descriptive: record.descriptive,
                            faces: Vec::new(),
                            keywords: keywords
                                .into_iter()
                                .map(|k| crate::xmp::write::KeywordPath {
                                    path: k.path,
                                    exported: k.exported,
                                })
                                .collect(),
                            rating: p.rating,
                            label: p.label.clone(),
                        })
                    });
                read.map_err(|e| format!("Metadata could not be read for export: {e}"))
            }
            _ => Ok(Values::default()),
        };
        let values = match values {
            Ok(values) => values,
            Err(e) => {
                self.core.messages.fail(e);
                return None;
            }
        };
        let recipe = self.core.document.edit.recipe().clone();
        let filters = self.core.extensions.filters.resolve(&recipe);
        Some(Photo {
            image: self.core.document.full()?.clone(),
            source: self.core.document.path.clone()?,
            recipe,
            values,
            watermark: None,
            watermarks: self.watermarks(),
            demosaic: self.core.session.demosaic,
            cache: Some(self.core.libraries.decoded.clone()),
            lenses: self.core.libraries.lenses.clone(),
            ai: self.ai_service(),
            ai_upscale: self.ai_upscale_service(),
            file: self.core.document.image_file.clone(),
            filters,
        })
    }

    /// Exports the scope chosen with `settings`: each photo as the catalog has it
    /// now, the open one as shown. Asks once about files that already exist.
    fn export(&mut self, settings: ExportSettings) {
        self.export_with_group(settings, None, None);
    }

    fn export_with_group(
        &mut self,
        settings: ExportSettings,
        group: Option<u64>,
        confirmed_filter_gen: Option<u64>,
    ) {
        let saved = self.exports.save_as.take();
        if !self.exports.unsaved_settings
            && let Err(e) = saved
                .as_ref()
                .unwrap_or(&settings)
                .save_to(&settings_file())
        {
            self.core
                .messages
                .fail(format!("Export settings not saved: {e:#}"));
        }
        let scope = std::mem::take(&mut self.exports.scope);
        // Its names are made from what the scope has now.
        self.exports.read.cancel();
        let watermark = if settings.watermark {
            match self.watermarks().named(&settings.watermark_name) {
                Some(w) => Some(w),
                None => {
                    self.core
                        .messages
                        .fail(format!("Watermark not found: {}", settings.watermark_name));
                    return;
                }
            }
        } else {
            None
        };
        // Metadata typed in the Library was committed when the scope was
        // chosen (`export_scope`): nothing can be typed while it is open.
        // The open photo is exported as shown; if its edit can't be saved, it is
        // still exported, and the report says so.
        let touches_unsaved = scope.photos.iter().any(|p| {
            p.open
                || p.id
                    .is_some_and(|id| self.core.has_unsaved_autosave_for(id))
        });
        let unsaved = touches_unsaved && !self.flush();
        let batch = match self.batch_photos(&scope, unsaved, settings.remove_person) {
            Ok(batch) => batch,
            Err(e) => {
                self.core.messages.fail(format!(
                    "Export stopped: the catalog could not be read: {e:#}"
                ));
                return;
            }
        };
        let filter_host = self.core.extensions.filters.snapshot();
        let skip_preflight = confirmed_filter_gen.is_some_and(|g| g == filter_host.generation());
        let preflight = if skip_preflight {
            Default::default()
        } else {
            match self.preflight_batch_filters(&batch, &filter_host) {
                Ok(preflight) => preflight,
                Err(e) => {
                    self.core.messages.fail(format!(
                        "Export stopped: a photo's edit could not be read for filter preflight: {e:#}"
                    ));
                    return;
                }
            }
        };
        let pending = Pending {
            batch,
            settings,
            watermark,
            left_out: scope.left_out,
            conflicts: Vec::new(),
            filter_preflight: (!preflight.is_empty()).then_some(preflight),
            filter_host,
            group,
        };
        if pending.filter_preflight.is_some() {
            self.exports.pending = Some(pending);
        } else {
            self.plan_export(pending, None);
        }
    }

    /// Applies the user's choice on the extension-filter preflight modal,
    /// propagating confirmation or cancellation across all remaining checked
    /// tabs of the same multi-tab export group.
    pub(super) fn resolve_filter_preflight(&mut self, proceed: bool) {
        let Some(mut pending) = self.exports.pending.take() else {
            return;
        };
        let group = pending.group;
        if proceed {
            if let Some(group) = group {
                let filter_gen = pending.filter_host.generation();
                for queued in &mut self.exports.presets.later {
                    if queued.group == group {
                        queued.confirmed_filter_gen = Some(filter_gen);
                    }
                }
            }
            pending.filter_preflight = None;
            self.plan_export(pending, None);
        } else {
            if let Some(group) = group {
                self.exports.presets.later.retain(|q| q.group != group);
            }
            self.core.messages.note("Export cancelled");
        }
    }

    /// Scans `batch`'s captured edits against `filter_host` for missing,
    /// incompatible, failed-migration, or HDR-skipped active extension filters
    /// before queueing the export.
    fn preflight_batch_filters(
        &self,
        batch: &[BatchPhoto],
        filter_host: &crate::app::extensions::filters::FilterHost,
    ) -> anyhow::Result<crate::app::extensions::filters::ExportFilterPreflight> {
        let mut owned = Vec::new();
        for photo in batch {
            match &photo.edit {
                Edit::Shown { recipe, .. } => {
                    if recipe.has_filters() {
                        owned.push((**recipe).clone());
                    }
                }
                Edit::Catalog(record) => {
                    if let Some(recipe) = record.stored_recipe()?
                        && recipe.has_filters()
                    {
                        owned.push(recipe);
                    }
                }
            }
        }
        let refs: Vec<&crate::model::recipe::Recipe> = owned.iter().collect();
        Ok(filter_host.preflight_export(&refs))
    }

    /// Sets up an Export filter preflight warning modal directly, for UI `shots_` tests.
    #[cfg(test)]
    pub(in crate::app) fn open_filter_preflight_for_test(
        &mut self,
        preflight: crate::app::extensions::filters::ExportFilterPreflight,
    ) {
        let filter_host = self.core.extensions.filters.snapshot();
        self.exports.pending = Some(Pending {
            batch: Vec::new(),
            settings: ExportSettings::default(),
            watermark: None,
            left_out: Vec::new(),
            conflicts: Vec::new(),
            filter_preflight: Some(preflight),
            filter_host,
            group: None,
        });
    }

    /// The scope's photos as the catalog has them now, read in one transaction.
    /// With `remove_person` (Remove Person Info), people's keywords are left out, of
    /// the names' keywords too; without, the people named in them are read as face
    /// regions.
    fn batch_photos(
        &self,
        scope: &Scope,
        unsaved: bool,
        remove_person: bool,
    ) -> anyhow::Result<Vec<BatchPhoto>> {
        let ids: Vec<PhotoId> = scope.photos.iter().filter_map(|p| p.id).collect();
        let model = rawmakase_faces::FACES.key();
        let people = match remove_person {
            true => crate::catalog::PeopleInExport::LeftOut,
            false => crate::catalog::PeopleInExport::AsRegions(&model),
        };
        let (mut records, mut uuids, mut named, mut unnamed) = match &self.core.library {
            Some(l) if !ids.is_empty() => {
                let read = l.session.catalog().export_read(&ids, people)?;
                let mut records = read.records;
                if remove_person {
                    let people = People::of(read.person_keywords, read.keyword_tree);
                    for record in &mut records {
                        people.leave_out(&mut record.keywords);
                    }
                }
                (
                    records.into_iter(),
                    read.uuids.into_iter(),
                    read.named_faces.into_iter(),
                    read.keywords_without_people.into_iter(),
                )
            }
            _ => (
                Vec::new().into_iter(),
                Vec::new().into_iter(),
                Vec::new().into_iter(),
                Vec::new().into_iter(),
            ),
        };
        let mut sidecar_dir_index: std::collections::HashMap<
            PathBuf,
            std::collections::HashMap<String, Vec<PathBuf>>,
        > = std::collections::HashMap::new();
        scope
            .photos
            .iter()
            .map(|chosen| -> anyhow::Result<BatchPhoto> {
                let mut photo = match chosen.id {
                    Some(_) => BatchPhoto::from_record(
                        records.next().expect("a record for each photo"),
                        uuids.next().flatten(),
                        chosen.source.clone(),
                        chosen.name.clone(),
                        chosen.fields.clone(),
                    ),
                    None => BatchPhoto {
                        source: chosen.source.clone(),
                        name: chosen.name.clone(),
                        edit: Edit::Catalog(Default::default()),
                        values: Values::default(),
                        naming: chosen.fields.clone(),
                        place: None,
                        catalog: None,
                        sidecars: Vec::new(),
                    },
                };
                if let Some(id) = chosen.id
                    && let Some(l) = &self.core.library
                    && let Some(cat_photo) = l.photo(id)
                    && !cat_photo.sidecars.is_empty()
                {
                    let dir = crate::storage::parent_dir(&chosen.source);
                    let by_caseless =
                        sidecar_dir_index
                            .entry(dir.to_path_buf())
                            .or_insert_with(|| {
                                let mut map: std::collections::HashMap<String, Vec<PathBuf>> =
                                    std::collections::HashMap::new();
                                if let Ok(entries) = std::fs::read_dir(dir) {
                                    for entry in entries.flatten() {
                                        if let Some(name) = entry.file_name().to_str() {
                                            map.entry(
                                                crate::catalog::paired_sidecars::caseless_name(
                                                    name,
                                                ),
                                            )
                                            .or_default()
                                            .push(entry.path());
                                        }
                                    }
                                }
                                map
                            });
                    for ext in &cat_photo.sidecars {
                        if let Some(name) = crate::catalog::paired_sidecars::sidecar_filename(
                            &cat_photo.filename,
                            ext,
                        ) {
                            let expected = dir.join(&name);
                            photo.sidecars.push(expected.clone());
                            // Also include any on-disk Unicode-equivalent / case-folded
                            // match (e.g. NFC master paired with NFD JPEG on Linux) so
                            // `Originals::contains` refuses to overwrite it.
                            let key = crate::catalog::paired_sidecars::caseless_name(&name);
                            if let Some(matches) = by_caseless.get(&key) {
                                for path in matches {
                                    if *path != expected {
                                        photo.sidecars.push(path.clone());
                                    }
                                }
                            }
                        }
                    }
                }
                // The keywords its name is made from leave out those that name
                // someone now, as its metadata does, though the Example was made
                // before (another window naming a face by one meanwhile).
                if let (Some(_), true) = (chosen.id, remove_person) {
                    photo.naming.keywords_without_people =
                        Some(unnamed.next().expect("keywords for each photo"));
                }
                // The people named in it, as face regions, unless left out.
                if let (Some(_), false) = (chosen.id, remove_person) {
                    let named = named.next().expect("named faces for each photo");
                    photo.values.faces = named
                        .faces
                        .into_iter()
                        .map(|(name, bbox)| crate::export::assemble::NamedFace {
                            name,
                            bbox,
                            found: named.found,
                        })
                        .collect();
                }
                photo.place = Some((chosen.place, scope.chosen));
                if chosen.open {
                    photo.edit = Edit::Shown {
                        recipe: Box::new(self.core.document.edit.recipe().clone()),
                        unsaved,
                        file: self.core.document.file.clone(),
                    };
                } else if unsaved
                    && let Some(id) = chosen.id
                    && let Some((pending, _)) = self.core.unsaved_autosave_for(id)
                {
                    photo.edit = Edit::Shown {
                        recipe: Box::new(pending.edit.recipe.clone()),
                        unsaved: true,
                        file: Some(pending.to.source.clone()),
                    };
                }
                Ok(photo)
            })
            .collect()
    }

    /// Plans where each file goes and queues the batch, or asks about the files
    /// that exist first.
    fn plan_export(&mut self, mut pending: Pending, answer: Option<Existing>) {
        let queued: Vec<PathBuf> = self
            .exports
            .queued
            .values()
            .flat_map(|q| q.targets.iter().cloned())
            .collect();
        match batch::plan_with_queued(
            &pending.batch,
            &pending.settings,
            &Self::user_folders(pending.settings.destination),
            answer,
            &queued,
        ) {
            Ok(plan) => {
                // Files a delivery still sends keep their bytes: an export
                // into a folder it writes to names its own copies apart. Only
                // Overwrite replaces a file; Skip and Use Unique Names never
                // do, so they keep their choice.
                let held = (plan.late == Existing::Overwrite)
                    .then(|| {
                        self.delivery_holds(
                            plan.entries
                                .iter()
                                .filter(|e| e.write != batch::Write::Skip)
                                .map(|e| e.target.as_path()),
                        )
                    })
                    .flatten()
                    .map(str::to_string);
                match held {
                    Some(name) => {
                        self.core.messages.note(format!(
                            "Files still being sent to {name} are kept: this export gives its files names of their own"
                        ));
                        // This batch only: the settings saved keep their choice.
                        pending.settings.existing = Existing::Unique;
                        self.plan_export(pending, None);
                    }
                    _ => self.queue_batch(pending, plan, None),
                }
            }
            Err(Unplanned::NoFolder) => self.core.messages.warn("Choose a folder to export to"),
            Err(Unplanned::Settings(reason)) => {
                self.core.messages.fail(format!("Export stopped: {reason}"))
            }
            Err(Unplanned::Conflicts(conflicts)) => {
                pending.conflicts = conflicts;
                self.exports.pending = Some(pending);
            }
        }
    }

    /// Queues `pending`'s batch as `plan` places its files; `editing` for
    /// Edit In's.
    fn queue_batch(
        &mut self,
        pending: Pending,
        plan: batch::Plan,
        editing: Option<crate::app::edit_in::Sending>,
    ) {
        let names = pending.batch.iter().map(|p| p.name.clone()).collect();
        let after = pending.settings.after_export;
        let delivery = match editing {
            None => {
                let targets: Vec<_> = plan.entries.iter().map(|e| e.target.clone()).collect();
                self.begin_delivery(&pending.batch, &targets, &pending.settings)
            }
            Some(_) => None,
        };
        let filter_host = pending.filter_host;
        let planned_targets: Vec<PathBuf> = plan
            .entries
            .iter()
            .filter(|e| e.write != batch::Write::Skip)
            .map(|e| e.target.clone())
            .collect();
        let mut settings = pending.settings;
        if settings.sdr_rendition.is_none() {
            settings.sdr_rendition = Some(self.core.session.sdr_rendition);
        }
        let batch = batch::Batch {
            photos: pending.batch,
            plan,
            settings,
            defaults: self.core.raw_defaults().clone(),
            watermark: pending.watermark,
            demosaic: self.core.session.demosaic,
            cache: self.core.libraries.decoded.clone(),
            lenses: self.core.libraries.lenses.clone(),
            profiles: self.core.libraries.profiles.clone(),
            fits: self.core.libraries.fits.clone(),
            watermarks: self.watermarks(),
            ai: self.ai_service(),
            ai_upscale: self.ai_upscale_service(),
            in_flight: self.exports.in_flight.clone(),
            filter_resolver: Some(rawmakase_export::export::batch::FilterResolver(
                std::sync::Arc::new(move |r| (*filter_host.resolve(r)).clone()),
            )),
        };
        let ticket = self.export_queue().submit(batch);
        self.exports.queued.insert(
            ticket,
            Queued {
                names,
                left_out: pending.left_out,
                after,
                editing,
                delivery,
                targets: planned_targets,
            },
        );
    }

    /// Edit In: renders the photos of `ids`, chosen as Export chooses them,
    /// with `settings` and never asking about existing files, for `editing`
    /// to take on once they are written. The last export's settings are left
    /// as they were.
    pub(in crate::app) fn export_for_editing(
        &mut self,
        ids: Vec<PhotoId>,
        settings: ExportSettings,
        mut editing: crate::app::edit_in::Sending,
    ) {
        let Some(scope) = self.export_scope_of(ids) else {
            return;
        };
        let touches_unsaved = scope.photos.iter().any(|p| {
            p.open
                || p.id
                    .is_some_and(|id| self.core.has_unsaved_autosave_for(id))
        });
        let unsaved = touches_unsaved && !self.flush();
        let batch = match self.batch_photos(&scope, unsaved, settings.remove_person) {
            Ok(batch) => batch,
            Err(e) => {
                self.core.messages.fail(format!(
                    "Edit In stopped: the catalog could not be read: {e:#}"
                ));
                return;
            }
        };
        editing.originals = scope
            .photos
            .iter()
            .map(|p| p.id.map(|id| (id, p.source.clone())))
            .collect();
        match batch::plan(
            &batch,
            &settings,
            &Self::user_folders(settings.destination),
            Some(Existing::Unique),
        ) {
            Ok(plan) => {
                let filter_host = self.core.extensions.filters.snapshot();
                let pending = Pending {
                    batch,
                    settings,
                    watermark: None,
                    left_out: scope.left_out,
                    conflicts: Vec::new(),
                    filter_preflight: None,
                    filter_host,
                    group: None,
                };
                self.queue_batch(pending, plan, Some(editing));
            }
            Err(Unplanned::Settings(reason)) => self
                .core
                .messages
                .fail(format!("Edit In stopped: {reason}")),
            Err(Unplanned::NoFolder | Unplanned::Conflicts(_)) => self
                .core
                .messages
                .fail("Edit In stopped: the files could not be placed beside their photos"),
        }
    }

    /// The export queue, started with the first export, rendering through the
    /// backend preview builds share.
    fn export_queue(&mut self) -> &Queue {
        let (tx, ctx) = (self.core.tx.clone(), self.context.clone());
        let repaint = self.context.clone();
        let backend = self.core.export_backend().clone();
        self.exports.queue.get_or_insert_with(|| {
            let logical = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
            let (each_tx, each_ctx) = (tx.clone(), ctx.clone());
            Queue::with_backend(
                batch::Lanes::for_machine(logical, crate::platform::memory::total()),
                backend,
                move |ticket, index, outcome| {
                    let outcome = outcome.clone();
                    let _ = each_tx.send(Event::PhotoExported {
                        ticket,
                        index,
                        outcome,
                    });
                    each_ctx.request_repaint();
                },
                move |ticket, outcomes| {
                    let _ = tx.send(Event::BatchExported { ticket, outcomes });
                    ctx.request_repaint();
                },
                move || repaint.request_repaint(),
            )
        })
    }

    /// After Export: Show in Finder, for the files a batch wrote.
    fn show_exported(&mut self, exported: &[PathBuf]) {
        let shown = to_show(exported);
        let folders = folders(exported);
        for path in &shown {
            if let Err(e) = crate::platform::reveal::reveal(path) {
                self.core
                    .messages
                    .warn(format!("Exported files not shown: {e:#}"));
                return;
            }
        }
        if folders > shown.len() {
            let line = format!(
                "{} · showing {} of the {folders} folders exported to",
                self.core.messages.line(),
                shown.len()
            );
            self.core.messages.note(line);
        }
    }

    /// A finished batch: the top bar says how it went, and what could not be
    /// exported stays in the top bar until it is read.
    pub(in crate::app) fn batch_exported(&mut self, ticket: u64, outcomes: Vec<Outcome>) {
        let Some(queued) = self.exports.queued.remove(&ticket) else {
            return;
        };
        let (summary, exported) = summarize(&queued, &outcomes);
        if let Some(editing) = queued.editing {
            // Edit In's own messages say how it went; what could not be
            // written, or any filter omissions / runtime faults, stays in the
            // top bar as an export's does.
            if !summary.problems.is_empty() {
                self.core
                    .messages
                    .fail_with_detail(summary.line(), summary.details());
            } else if !summary.notes.is_empty() {
                self.core
                    .messages
                    .warn_with_detail(summary.line(), summary.details());
            }
            self.edit_in_rendered(editing, &outcomes);
            return;
        }
        // One photo exported with nothing to say is named in the top bar.
        let single = (summary.total == 1 && summary.noted == 0)
            .then(|| exported.first().cloned())
            .flatten();
        let said = match single {
            Some(path) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let line = format!("Exported {name}");
                self.core
                    .messages
                    .done_with_detail(line.clone(), path.display().to_string());
                line
            }
            None if !summary.problems.is_empty() => {
                self.core
                    .messages
                    .fail_with_detail(summary.line(), summary.details());
                summary.line()
            }
            None if !summary.notes.is_empty() => {
                self.core
                    .messages
                    .warn_with_detail(summary.line(), summary.details());
                summary.line()
            }
            None => {
                self.core.messages.done(summary.line());
                summary.line()
            }
        };
        // After the summary, so a file manager that can't be opened is said.
        if queued.after == crate::export_settings::AfterExport::Show {
            self.show_exported(&exported);
        }
        if let Some(id) = &queued.delivery {
            let cancelled = outcomes
                .iter()
                .any(|o| matches!(o, Outcome::Cancelled | Outcome::NotStarted));
            self.delivery_exported(id, said, cancelled);
        }
    }

    /// A photo of a queued batch has its outcome, its file in place if it
    /// was exported.
    pub(in crate::app) fn photo_exported(&mut self, ticket: u64, index: usize, outcome: &Outcome) {
        if let Some(id) = self
            .exports
            .queued
            .get(&ticket)
            .and_then(|q| q.delivery.clone())
        {
            self.delivery_photo(&id, index, outcome);
        }
    }

    /// Lightroom's activity indicator: while exports run, "Exporting 24 / 150"
    /// over a bar, with a button that cancels the running one and a menu of those
    /// waiting; after one that could not export everything, what it could not do,
    /// until it is read.
    pub(in crate::app) fn export_progress(&mut self, ui: &mut egui::Ui) {
        let palette = theme::palette(ui.ctx());
        let status = self.exports.queue.as_ref().map(Queue::status);
        let Some((ticket, progress)) = status.as_ref().and_then(|s| s.running) else {
            return;
        };
        let waiting = status.map(|s| s.waiting).unwrap_or_default();
        let (rect, response) = ui.allocate_exact_size(Vec2::new(210., 28.), Sense::click());
        let painter = ui.painter();
        let current = (progress.done + 1).min(progress.total);
        let mut label = format!("Exporting {current} / {}", progress.total);
        if !waiting.is_empty() {
            label.push_str(&format!(" · {} waiting", waiting.len()));
        }
        painter.text(
            egui::pos2(rect.left(), rect.top() + 7.),
            egui::Align2::LEFT_CENTER,
            label,
            egui::FontId::proportional(text::SMALL),
            palette.tone(Tone::SOFT),
        );
        let fraction = (progress.done as f32 + progress.fraction) / progress.total.max(1) as f32;
        let bar = egui::Rect::from_min_size(
            egui::pos2(rect.left(), rect.top() + 17.),
            Vec2::new(rect.width() - 26., 4.),
        );
        painter.rect_filled(bar, radius::SMALL, palette.tone(Tone::OUTLINE));
        painter.rect_filled(
            egui::Rect::from_min_size(bar.min, Vec2::new(bar.width() * fraction.min(1.), 4.)),
            2.,
            Color32::from_rgb(110, 150, 190),
        );
        // The exports waiting, each of which can be removed before it starts.
        if !waiting.is_empty() {
            egui::Popup::menu(&response).show(|ui| {
                for (queued, photos) in &waiting {
                    let text = format!("Waiting: {}", plural(*photos, "photo", "photos"));
                    if ui.button(format!("Remove · {text}")).clicked()
                        && let Some(queue) = &self.exports.queue
                        && queue.remove(*queued)
                    {
                        let removed = self.exports.queued.remove(queued);
                        if let Some(id) = removed.and_then(|q| q.delivery) {
                            self.delivery_removed(&id);
                        }
                        ui.close();
                    }
                }
            });
        }
        let close = egui::Rect::from_center_size(
            egui::pos2(rect.right() - 9., rect.center().y),
            Vec2::splat(18.),
        );
        let cancel = ui
            .interact(close, ui.id().with("cancel-export"), Sense::click())
            .on_hover_text("Cancel export");
        let color = palette.tone(if cancel.hovered() {
            Tone::STRONG
        } else {
            Tone::SECONDARY
        });
        crate::app::ui::icons::paint_at(
            ui.painter(),
            crate::app::ui::icons::Icon::Close,
            close.center(),
            13.,
            color,
        );
        if cancel.clicked()
            && let Some(queue) = &self.exports.queue
        {
            queue.cancel(ticket);
        }
    }
}

/// How a batch went: the report, and the file when it was one photo exported
/// with nothing to say.
fn summarize(queued: &Queued, outcomes: &[Outcome]) -> (Summary, Vec<PathBuf>) {
    let mut summary = Summary::default();
    let mut exported = Vec::new();
    for (name, outcome) in queued.names.iter().zip(outcomes) {
        let problem = match outcome {
            Outcome::Exported { path, notes, .. } => {
                exported.push(path.clone());
                summary.noted += usize::from(!notes.is_empty());
                for note in notes {
                    summary.notes.push((name.clone(), note.clone()));
                }
                continue;
            }
            Outcome::Skipped(reason) => format!("skipped, {reason}"),
            Outcome::Failed(reason) => reason.clone(),
            Outcome::Cancelled => "export cancelled".into(),
            Outcome::NotStarted => "not started, export cancelled".into(),
        };
        summary.problems.push((name.clone(), problem));
    }
    for (name, why) in &queued.left_out {
        summary
            .problems
            .push((name.clone(), format!("can't be exported: {why}")));
    }
    summary.exported = exported.len();
    summary.total = queued.names.len() + queued.left_out.len();
    (summary, exported)
}

/// How many folders `exported` went to.
fn folders(exported: &[PathBuf]) -> usize {
    let mut folders: Vec<_> = exported.iter().map(|p| p.parent()).collect();
    folders.sort();
    folders.dedup();
    folders.len()
}

/// The first file of each folder exported to, at most five: one file manager
/// window for each folder, not one for each photo, and never a screenful. The
/// status line says when there were more folders.
fn to_show(exported: &[PathBuf]) -> Vec<PathBuf> {
    let mut shown: Vec<PathBuf> = Vec::new();
    for path in exported {
        if shown.len() == 5 {
            break;
        }
        if !shown.iter().any(|s| s.parent() == path.parent()) {
            shown.push(path.clone());
        }
    }
    shown
}

/// Where the Export dialog keeps the last export's choices: `export.json` in
/// the data folder.
pub(in crate::app) fn settings_file() -> std::path::PathBuf {
    crate::environment::data_dir().join("export.json")
}

/// People's keywords, as Remove Person Info leaves them out of what an export writes.
struct People {
    keywords: std::collections::BTreeSet<i64>,
    /// Every keyword's parent.
    parents: HashMap<i64, Option<i64>>,
}

impl People {
    /// From people's keywords and every keyword, as [`Catalog::export_read`] gives
    /// them.
    ///
    /// [`Catalog::export_read`]: crate::catalog::Catalog::export_read
    fn of(
        keywords: std::collections::BTreeSet<i64>,
        tree: Vec<crate::catalog::KeywordNode>,
    ) -> Self {
        Self {
            keywords,
            parents: tree.into_iter().map(|k| (k.id, k.parent)).collect(),
        }
    }

    /// Takes people's keywords out of `keywords`. A keyword under a person's
    /// (People > Ann > Birthday) stays, without the names from the top down to the
    /// person's: written alone, as Lightroom writes a keyword whose parents don't
    /// export, so the person's name is in no field.
    fn leave_out(&self, keywords: &mut Vec<rawmakase_model::metadata::Keyword>) {
        keywords.retain(|k| !self.keywords.contains(&k.id));
        for keyword in keywords {
            // The path is top first, its last name the keyword's own: `above` names
            // lead down to `at`, the person's keyword when it is one.
            let mut above = keyword.path.len().saturating_sub(1);
            let mut at = self.parents.get(&keyword.id).copied().flatten();
            while let (Some(id), true) = (at, above > 0) {
                if self.keywords.contains(&id) {
                    for exported in keyword.exported.iter_mut().take(above) {
                        *exported = false;
                    }
                    break;
                }
                above -= 1;
                at = self.parents.get(&id).copied().flatten();
            }
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod editor_tests;

pub(in crate::app) mod naming;
