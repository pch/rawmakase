//! The editor's side of `[[source]]`s: adding the files a program reports,
//! on a worker, and answering it once they are in the catalog.
//!
//! A report is admitted by the host only in its source's current scope
//! (see the module above). The editor then takes the catalog's folder-change
//! activity, so nothing else changes folders, files or photos' rows
//! meanwhile, and adds the files on a worker with
//! [`crate::catalog::Catalog::import_files`]: Add Folder's placement and
//! steps, one import batch, on a connection of its own. While other work
//! holds the catalog, the report is answered `busy` and the program reports
//! again. Once the files are read, right before its transaction, the
//! worker passes the report's [`WriteGate`]: closed (the scope ended, the
//! program cancelled the report, its session ended, quitting), it writes
//! nothing.
//!
//! Once the worker reports back, the Library reads the catalog again in
//! place, as after a file operation, so the photo open in Develop, its
//! edit, History and any save still pending stay as they were; only
//! the lists shown, and the background reads of what is new, change. A
//! Copy Name or metadata field being typed in the Library is saved first,
//! as anything else that reads the catalog again saves it; when it can't
//! be saved, the catalog isn't read again, so the text stays, and the new
//! photos show with the next read. The program is then answered with the
//! photos its files are.
//!
//! A report that says its photos are negatives (`negative`) is the one
//! that does touch the open edit: once answered, the photos it added are
//! converted by a Library batch, Convert Negatives
//! (`Editor::convert_new_negatives`), which, as any batch, saves the open
//! edit first (ending a gesture under way), shows its progress window, holds
//! the catalog until it ends and is one command of Undo.
use super::Answer;
pub(crate) use super::types::ReportDone;
pub(in crate::app) use super::types::{OpenCatalog, WriteGate};
use crate::app::Editor;
use crate::catalog::FileRefusal as Refusal;
use crate::model::negative::FilmType;
use rawmakase_extensions::protocol::method::{
    FileRefusal, RefusedFile, Reported, ReportedNegative, ReportedPhoto, SourceReport,
};
use rawmakase_extensions::protocol::{ErrorCode, RemoteError};
use std::sync::Arc;

impl Editor {
    /// Starts adding the files of `report`, admitted in its scope, to the
    /// open catalog; `busy` while other work holds the catalog.
    pub(super) fn add_reported(
        &mut self,
        report: SourceReport,
        title: String,
        ticket: u64,
    ) -> Answer {
        let Some(location) = self
            .core
            .library
            .as_ref()
            .map(|l| l.session.catalog().location().clone())
        else {
            return Answer::Now(Err(RemoteError::new(
                ErrorCode::NotAdmitted,
                "no catalog is open",
            )));
        };
        // Excludes Add Folder, Synchronize, batch edits, file operations,
        // another report and a catalog change until the worker reports back.
        if !self.core.activity.begin_folder_change() {
            return Answer::Now(Err(RemoteError::new(
                ErrorCode::Busy,
                "RAWmakase is busy with the catalog; report again shortly",
            )));
        }
        let gate = Arc::new(WriteGate::default());
        let worker_gate = gate.clone();
        let failed_title = title.clone();
        let failed_catalog = location.clone();
        let show = report.show;
        let negative = report.negative;
        #[cfg(test)]
        let hook = self.report_hook.clone();
        crate::app::task::spawn(
            self.core.tx.clone(),
            self.core.wake.clone(),
            move |tx| {
                let withdrawn =
                    || RemoteError::new(ErrorCode::Cancelled, "the report was withdrawn");
                // The gate is claimed once the files are read, right before
                // the transaction, so a report withdrawn while a slow disk is
                // read writes nothing.
                let result = if worker_gate.is_closed() {
                    Err(withdrawn())
                } else {
                    crate::catalog_environment::catalogs()
                        .open(&location)
                        .and_then(|mut catalog| {
                            catalog.import_files(
                                &report.folder,
                                &report.files,
                                &crate::catalog_session::new_photo_defaults(),
                                || {
                                    #[cfg(test)]
                                    if let Some(hook) = &hook {
                                        hook();
                                    }
                                    worker_gate.begin()
                                },
                            )
                        })
                        .map_err(|e| {
                            RemoteError::new(ErrorCode::Other("not_added".into()), format!("{e:#}"))
                        })
                        .and_then(|added| added.ok_or_else(withdrawn))
                };
                let _ = tx.send(crate::app::worker::Event::Extensions(Box::new(
                    super::Done::Reported(Box::new(ReportDone {
                        ticket,
                        title,
                        catalog: location,
                        show,
                        negative,
                        result,
                    })),
                )));
            },
            move |tx, why| {
                let _ = tx.send(crate::app::worker::Event::Extensions(Box::new(
                    super::Done::Reported(Box::new(ReportDone {
                        ticket,
                        title: failed_title,
                        catalog: failed_catalog,
                        show: false,
                        negative: None,
                        result: Err(RemoteError::new(ErrorCode::Other("not_added".into()), why)),
                    })),
                )));
            },
        );
        Answer::Adding(gate)
    }

    /// A report's worker finished, failed or panicked: the catalog is free
    /// again, the Library shows what was added, and the program is answered.
    pub(super) fn report_finished(&mut self, done: ReportDone) {
        let ReportDone {
            ticket,
            title,
            catalog,
            show,
            negative,
            result,
        } = done;
        self.core.activity.finish_dialog();
        let added = match result {
            Ok(added) => added,
            Err(err) => {
                if err.code != ErrorCode::Cancelled {
                    self.core
                        .messages
                        .fail(format!("{title}: photos not added: {}", err.message));
                }
                self.core.extensions.finish_report(ticket, Err(err));
                return;
            }
        };
        let same = self
            .core
            .library
            .as_ref()
            .is_some_and(|l| *l.session.catalog().location() == catalog);
        // Reading the catalog again drops a Copy Name or metadata field being
        // typed in the Library: it is saved first, and kept when it can't
        // be. A keyword being typed stays, as no photo's id changed.
        if same
            && (!added.added.is_empty() || !added.sidecars_attached.is_empty())
            && self.commit_library_drafts()
            && let Some(mut library) = self.library_host()
        {
            match library.reread_after_added() {
                Ok(()) => library.start_background_reads(),
                Err(e) => self.core.messages.fail(format!(
                    "{title}: photos added, but the catalog could not be read again: {e:#}"
                )),
            }
        }
        if !added.report.unreadable.is_empty() {
            self.core.messages.warn(format!(
                "{title}: {} sidecars could not be read",
                added.report.unreadable.len()
            ));
        }
        let mut reported = Reported {
            added: u32::try_from(added.added.len()).unwrap_or(u32::MAX),
            photos: Vec::new(),
            refused: added
                .refused
                .into_iter()
                .map(|(path, why)| RefusedFile {
                    path,
                    reason: refusal(why),
                })
                .collect(),
            converting: None,
        };
        // The last photo this report added, in the order reported: a file
        // the catalog had already is listed, but not shown.
        let mut last_added = None;
        let mut new_photos = Vec::new();
        if same {
            for (path, file) in added.placed {
                if let Some(photo) = self.catalog_photo_at(&file) {
                    if added.added.contains(&file) {
                        last_added = Some(photo);
                        new_photos.push(photo);
                    }
                    reported.photos.push(ReportedPhoto {
                        path,
                        photo: photo.0,
                    });
                }
            }
        }
        if !added.added.is_empty() {
            let n = added.added.len();
            let s = if n == 1 { "" } else { "s" };
            self.core
                .messages
                .note(format!("{title}: added {n} photo{s}"));
        }
        if show && let Some(last) = last_added {
            self.show_reported(last);
        }
        // The photos added are converted as a batch of their own, after they
        // are shown and without the reply waiting for it: the import is done
        // whatever becomes of the conversion. The reply says how many photos
        // the batch began with.
        if let Some(film) = negative {
            let film = match film {
                ReportedNegative::Auto => None,
                ReportedNegative::Color => Some(FilmType::Colour),
                ReportedNegative::Bw => Some(FilmType::BlackWhite),
            };
            let began = self.convert_new_negatives(film, &new_photos);
            // Counted by the photos added, not those found in the Library:
            // when it couldn't be read again it shows none of them, and
            // nothing was converted all the same. Another catalog's photos
            // are never converted, as they are never shown.
            if same && began < added.added.len() {
                self.core.messages.warn(format!(
                    "{title}: the conversion of the photos added couldn't start; \
                     convert them in the Negative panel"
                ));
            }
            reported.converting = Some(u32::try_from(began).unwrap_or(u32::MAX));
        }
        let value = serde_json::to_value(&reported).expect("a reply is JSON");
        self.core.extensions.finish_report(ticket, Ok(value));
    }

    /// Shows a photo a source just added, as a tethered capture is shown:
    /// opened in Develop when Develop shows a photo, through the path a
    /// click takes, which saves the open edit first and opens nothing when
    /// that fails; otherwise selected in the Library.
    fn show_reported(&mut self, id: crate::catalog::PhotoId) {
        if self.core.module == crate::app::Module::Develop
            && self.core.document.catalog_photo.is_some()
        {
            if self.core.document.catalog_photo != Some(id) {
                self.develop_catalog_photo(id);
            }
        } else if let Some(library) = &mut self.core.library {
            library.show(id);
        }
    }
}

fn refusal(why: Refusal) -> FileRefusal {
    match why {
        Refusal::NotFound => FileRefusal::NotFound,
        Refusal::NotAPhoto => FileRefusal::NotAPhoto,
        Refusal::OutsideFolder => FileRefusal::OutsideFolder,
        Refusal::LinkedElsewhere => FileRefusal::LinkedElsewhere,
        Refusal::Ambiguous => FileRefusal::Ambiguous,
    }
}
