//! File operations in the app (#370, planned in #556): the request, keeping
//! the catalog quiet while the operation is planned, confirmed and run, the
//! confirmation, and applying the outcome to the Library, the open photo,
//! the undo log and the caches. `catalog::file_ops` owns everything else
//! (what an operation takes, its refusals, the journal, the disk); nothing
//! here reads files or writes SQL, but Import Photos' reads of the source
//! it copies from (`import::scan`).
//!
//! An operation (Remove from Catalog, moving photos to a folder, making a
//! folder and moving photos into it) goes, in one uninterrupted step on the
//! UI thread: nothing else running (`Activity` idle), the Library's drafts
//! and the open edit saved (a failed save stops here, holding nothing), then
//! `Activity::ChangingFiles`, which autosave, undo and navigation wait for,
//! held until the outcome is applied. Background reads stop, and Read
//! Metadata from Files is cancelled, so no read lands on a photo whose id a
//! removal frees or whose file a move takes. The plan is made on a worker,
//! confirmed in a dialog where Cancel has the focus, run on a worker with
//! its own connection, and what it did is read back from the journal: the
//! same after success, an error, a panic or a lost thread. The open photo
//! follows its file when it moved.
//!
//! The dialogs that come before a plan (Move to Folder…, New Folder
//! Inside…) and the one for what a crash left unfinished, recovered when a
//! catalog opens, are in `dialogs.rs`.
use crate::app::shell::messages::Level;
use crate::app::ui::design::{Tone, text};
use crate::app::{Editor, ui::widgets};
#[cfg(test)]
use crate::catalog::file_ops::Summary;
#[cfg(test)]
use crate::catalog::file_ops::TrashReceipt;
use crate::catalog::file_ops::{
    self, BatchId, FileOp, ItemResult, Outcome, Plan, Trash, TrashError, Unfinished,
};
use crate::catalog::{CatalogLocation, PhotoId};
use eframe::egui;
use rawmakase_cancel::Cancel;
#[cfg(test)]
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

mod dialogs;
use dialogs::{Choosing, Naming};
mod rename;
pub(crate) use rename::RenamePlanned;
use rename::{Renaming, RenamingFolder};
mod folders;
use folders::ChoosingParent;
mod import;
pub(crate) use import::{
    Drive, ImportPlanned, Scanned as ImportScanned, Thumbnail as ImportThumbnail,
};

/// A Trash that takes nothing, for tests whose operations have no file to
/// trash.
#[cfg(test)]
pub(in crate::app) struct Unavailable;

#[cfg(test)]
impl Trash for Unavailable {
    fn trash(&self, _: &Path) -> Result<TrashReceipt, TrashError> {
        Err(TrashError::Unsupported)
    }
}

/// What a worker planned for a file operation's question: the plan asked
/// about, Delete's Move to Trash beside it, and Delete Permanently… for
/// photos on a drive with no Trash.
pub(crate) struct Planned {
    plan: Plan,
    trash: Option<Plan>,
    permanent: Option<Plan>,
}

/// What an operation does, for what is said about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) enum Verb {
    Remove,
    /// Delete: Move to Trash, or Remove from Catalog for photos whose files
    /// can't go; of the rejected photos in the source (Delete Rejected
    /// Photos) when `rejected`.
    Delete {
        rejected: bool,
    },
    /// Move to Trash alone (⌘⌥⇧Delete).
    Trash,
    /// Deletes photos' files outright, on a drive with no Trash (#1273):
    /// asked on its own, after Delete's or Move to Trash's question.
    DeletePermanently,
    /// Renames photos; `one`'s old and new names when one is renamed.
    Rename {
        one: Option<(String, String)>,
    },
    /// Moves folder `name` of `root` from logical path `from` to `to` of
    /// `to_root`, into the folder named `into`; a root (`from` "") joins
    /// `to_root`, named `joins`.
    MoveFolder {
        root: crate::catalog::RootId,
        from: String,
        to_root: crate::catalog::RootId,
        to: String,
        name: String,
        into: String,
        joins: Option<String>,
    },
    /// Puts folder `name` of `root`, at logical path `logical`, in the
    /// Trash.
    TrashFolder {
        root: crate::catalog::RootId,
        logical: String,
        name: String,
    },
    /// Renames a folder of `root` from logical path `from` to `to`.
    RenameFolder {
        root: crate::catalog::RootId,
        from: String,
        to: String,
    },
    /// Into the folder named so.
    Move {
        to: String,
    },
    /// Makes folder `name` inside `parent`; `moving` when photos go into it.
    Create {
        name: String,
        parent: String,
        moving: bool,
    },
}

impl Verb {
    /// What the top bar says once Stop is pressed. Photos moved or renamed
    /// within their drive go in batches, which Stop lets finish (#681,
    /// #692); anything else stops after the photo or folder under way.
    fn stopping(&self) -> &'static str {
        match self {
            Self::Rename { .. } | Self::Move { .. } | Self::Create { .. } => {
                "Stopping after the photos under way…"
            }
            Self::Remove
            | Self::Delete { .. }
            | Self::Trash
            | Self::DeletePermanently
            | Self::MoveFolder { .. }
            | Self::TrashFolder { .. }
            | Self::RenameFolder { .. } => "Stopping after the photo under way…",
        }
    }

    /// "nothing was removed", for a status line.
    fn nothing(&self) -> &'static str {
        match self {
            Self::Remove | Self::Delete { .. } => "nothing was removed",
            Self::Trash | Self::TrashFolder { .. } => "nothing was moved to the Trash",
            Self::DeletePermanently => "nothing was deleted",
            Self::Rename { .. } | Self::RenameFolder { .. } => "nothing was renamed",
            Self::MoveFolder { .. } => "nothing was moved",
            Self::Move { .. } => "nothing was moved",
            Self::Create { .. } => "no folder was made",
        }
    }
    /// "Nothing to remove", for a plan with nothing to do.
    fn nothing_to(&self) -> &'static str {
        match self {
            Self::Remove | Self::Delete { .. } => "Nothing to remove",
            Self::Trash | Self::TrashFolder { .. } => "Nothing to move to the Trash",
            Self::DeletePermanently => "Nothing to delete",
            Self::Rename { .. } | Self::RenameFolder { .. } => "Nothing to rename",
            Self::MoveFolder { .. } => "Nothing to move",
            Self::Move { .. } | Self::Create { moving: true, .. } => "Nothing to move",
            Self::Create { .. } => "No folder to make",
        }
    }
    /// "Photos not removed", for a plan that failed.
    fn failed(&self) -> &'static str {
        match self {
            Self::Remove | Self::Delete { .. } | Self::Trash => "Photos not removed",
            Self::DeletePermanently => "Photos not deleted",
            Self::Rename { .. } => "Photos not renamed",
            Self::RenameFolder { .. } => "Folder not renamed",
            Self::MoveFolder { .. } => "Folder not moved",
            Self::TrashFolder { .. } => "Folder not moved to the Trash",
            Self::Move { .. } => "Photos not moved",
            Self::Create { .. } => "Folder not made",
        }
    }
}

/// Where the file operation is.
pub(in crate::app) struct FileOps {
    state: State,
    /// The Trash runs put files in.
    trash: Arc<dyn Trash + Send + Sync>,
    /// A catalog just opened, whose unfinished file operations are to be
    /// recovered once nothing else runs.
    pending_recovery: Option<CatalogLocation>,
    /// The open photo, moved before it was fully opened: opened again from
    /// its new file once the catalog is let go.
    reopen: Option<(PhotoId, std::path::PathBuf)>,
    /// Tests stop a run before its worker looks, to see it obeys Stop.
    #[cfg(test)]
    stop_first: bool,
    /// Tests answer the rename dialog's plans themselves, to choose the
    /// frame an answer lands in.
    #[cfg(test)]
    hold_plans: bool,
    /// Tests: Rename Photos' remembered choices, in place of `rename.json`.
    #[cfg(test)]
    rename_settings: crate::export_settings::RenameSettings,
    /// Tests: what reads a rename's files for their names.
    #[cfg(test)]
    name_reader: Option<crate::app::export::naming::read::Reader>,
    /// Tests: Import Photos' remembered choices, in place of
    /// `import-copy.json`.
    #[cfg(test)]
    import_settings: import::ImportCopySettings,
    /// Tests: what reads an import's files for their names.
    #[cfg(test)]
    import_reader: Option<import::FileReader>,
    /// Tests: the import's worker panics.
    #[cfg(test)]
    import_panics: bool,
}

#[derive(Default)]
enum State {
    #[default]
    Idle,
    /// Move to Folder…: the folder being chosen. Holds nothing.
    Choosing(Box<Choosing>),
    /// New Folder Inside…: the name being given. Holds nothing.
    Naming(Box<Naming>),
    /// Rename Photo(s): the photos' order read on a worker, which `cancel`
    /// stops. Holds the catalog, as the dialog after it does.
    Ordering {
        catalog: CatalogLocation,
        cancel: Arc<AtomicBool>,
    },
    /// Rename Photo or Rename Photos, open; holds the catalog.
    Renaming(Box<Renaming>),
    /// Rename Folder…, open. Holds nothing.
    RenamingFolder(Box<RenamingFolder>),
    /// Move Folder…, while where it goes is chosen. Holds nothing.
    ChoosingParent(Box<ChoosingParent>),
    /// Planned on a worker, for this catalog.
    Planning {
        catalog: CatalogLocation,
        verb: Verb,
    },
    /// Waiting for the user. `generation` is the session's when it was
    /// planned: a catalog read again since may have given its photos' ids
    /// to others, and the plan is not run.
    /// `trash` is Delete's other choice, Move to Trash, when any of its
    /// photos' files can go there; `permanent`, Delete's or Move to
    /// Trash's Delete Permanently…, when any are on a drive with no Trash.
    Confirming {
        plan: Box<Plan>,
        trash: Option<Box<Plan>>,
        permanent: Option<Box<Plan>>,
        catalog: CatalogLocation,
        generation: u64,
        verb: Verb,
    },
    /// Run on a worker, for `photos`, which may all be gone or moved when
    /// what it did can't be read back; `cancel` stops it between photos.
    Running {
        batch: BatchId,
        catalog: CatalogLocation,
        photos: Vec<PhotoId>,
        cancel: Arc<AtomicBool>,
        verb: Verb,
        progress: Progress,
    },
    /// Import Photos…, open. Holds nothing.
    Importing(Box<import::Importing>),
    /// Import Photos running on a worker; holds the catalog.
    ImportRunning(Box<import::RunningImport>),
    /// What a crash left unfinished, decided on a worker as the catalog
    /// opens.
    Recovering { catalog: CatalogLocation },
    /// What recovery couldn't decide, for the user. Holds nothing.
    Unfinished {
        catalog: CatalogLocation,
        items: Vec<Unfinished>,
    },
    /// The user's choice for `operation`, carried out on a worker; `items`
    /// are the rest, shown again after.
    Resolving {
        catalog: CatalogLocation,
        operation: file_ops::OperationId,
        items: Vec<Unfinished>,
    },
}

/// How far a run is, read from its journal now and then.
pub(in crate::app) struct Progress {
    /// Its items, the folder it makes included.
    steps: usize,
    done: usize,
    read: Option<Instant>,
}

impl Default for FileOps {
    fn default() -> Self {
        Self {
            state: State::Idle,
            trash: Arc::new(crate::platform::trash::SystemTrash),
            pending_recovery: None,
            reopen: None,
            #[cfg(test)]
            stop_first: false,
            #[cfg(test)]
            hold_plans: false,
            #[cfg(test)]
            rename_settings: Default::default(),
            #[cfg(test)]
            name_reader: None,
            #[cfg(test)]
            import_settings: Default::default(),
            #[cfg(test)]
            import_reader: None,
            #[cfg(test)]
            import_panics: false,
        }
    }
}

impl FileOps {
    /// Asks a running operation to stop after the photo under way (the
    /// top bar's Stop, closing the window). What it did by then stands.
    pub(in crate::app) fn stop(&self) {
        match &self.state {
            State::Running { cancel, .. } => cancel.store(true, Ordering::Relaxed),
            State::ImportRunning(running) => running.stop(),
            _ => {}
        }
    }
    /// The operation's state by name, with its verb where it has one, for the
    /// keyboard shortcut pins to tell Delete from Remove or Rename.
    // The pins don't run on Windows (`shell::workspace`).
    #[cfg(all(test, not(target_os = "windows")))]
    pub(in crate::app) fn state_name(&self) -> String {
        match &self.state {
            State::Idle => "Idle".into(),
            State::Choosing(_) => "Choosing".into(),
            State::Naming(_) => "Naming".into(),
            State::Ordering { .. } => "Ordering".into(),
            State::Renaming(_) => "Renaming".into(),
            State::RenamingFolder(_) => "RenamingFolder".into(),
            State::ChoosingParent(_) => "ChoosingParent".into(),
            State::Planning { verb, .. } => format!("Planning {verb:?}"),
            State::Confirming { verb, .. } => format!("Confirming {verb:?}"),
            State::Running { verb, .. } => format!("Running {verb:?}"),
            State::Recovering { .. } => "Recovering".into(),
            State::Unfinished { .. } => "Unfinished".into(),
            State::Resolving { .. } => "Resolving".into(),
            State::Importing(_) => "Importing".into(),
            State::ImportRunning(_) => "ImportRunning".into(),
        }
    }
    /// Whether a dialog of a file operation with a field or a list is
    /// open: keys go to it, not to the photos behind.
    pub(in crate::app) fn dialog_open(&self) -> bool {
        matches!(
            self.state,
            State::Choosing(_)
                | State::Naming(_)
                | State::Unfinished { .. }
                | State::Ordering { .. }
                | State::Renaming(_)
                | State::RenamingFolder(_)
                | State::ChoosingParent(_)
                | State::Importing(_)
        )
    }
    /// Whether a running operation was asked to stop.
    #[cfg(test)]
    pub(in crate::app) fn stopping(&self) -> bool {
        matches!(&self.state, State::Running { cancel, .. } if cancel.load(Ordering::Relaxed))
    }
    /// Whether the confirmation is open.
    #[cfg(test)]
    pub(in crate::app) fn confirming(&self) -> bool {
        matches!(self.state, State::Confirming { .. })
    }
    /// What the open confirmation counts.
    #[cfg(test)]
    pub(in crate::app) fn summary(&self) -> Option<&Summary> {
        match &self.state {
            State::Confirming { plan, .. } => Some(plan.summary()),
            _ => None,
        }
    }
    /// The open confirmation's question, what it says and its action.
    #[cfg(test)]
    pub(in crate::app) fn question(&self) -> Option<(String, Vec<String>, Vec<&'static str>)> {
        match &self.state {
            State::Confirming {
                plan,
                trash,
                permanent,
                verb,
                ..
            } => {
                let q = question(
                    plan,
                    trash.as_deref(),
                    permanent.as_deref(),
                    verb,
                    crate::app::ui::i18n::Language::English,
                );
                Some((q.title, q.lines, q.actions.iter().map(|a| a.0).collect()))
            }
            _ => None,
        }
    }
    /// The open confirmation's warning, shown in the danger color.
    #[cfg(test)]
    pub(in crate::app) fn warning(&self) -> Option<&'static str> {
        match &self.state {
            State::Confirming {
                plan,
                trash,
                permanent,
                verb,
                ..
            } => {
                question(
                    plan,
                    trash.as_deref(),
                    permanent.as_deref(),
                    verb,
                    crate::app::ui::i18n::Language::English,
                )
                .warning
            }
            _ => None,
        }
    }
    /// The confirmed plan, as the dialog's action hands it to the worker,
    /// without starting one.
    #[cfg(test)]
    pub(in crate::app) fn take_confirmed_for_tests(&mut self) -> (BatchId, file_ops::Confirmed) {
        let State::Confirming {
            plan,
            catalog,
            verb,
            ..
        } = std::mem::take(&mut self.state)
        else {
            panic!("nothing to confirm");
        };
        let batch = plan.batch().clone();
        self.state = State::Running {
            batch: batch.clone(),
            catalog,
            photos: plan.photos(),
            cancel: Default::default(),
            verb,
            progress: Progress {
                steps: plan.steps(),
                done: 0,
                read: None,
            },
        };
        (batch, plan.confirm())
    }
}

/// `names`, the first 8 and how many more.
fn names_line(names: &[String], language: crate::app::ui::i18n::Language) -> String {
    let shown: Vec<&str> = names.iter().take(8).map(String::as_str).collect();
    let more = names.len().saturating_sub(shown.len());
    if more > 0 {
        language.format(
            "{0} and {more} more",
            &[("{0}", shown.join(", ")), ("{more}", format!("{more}"))],
        )
    } else {
        shown.join(", ")
    }
}

/// Which plan a confirmation's action runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    /// The plan asked about.
    Plan,
    /// Delete's Move to Trash.
    Trash,
    /// Delete Permanently…, which asks again on its own.
    Permanent,
}

/// A confirmation: its question, a warning in the danger color, what it
/// says below and its actions after Cancel, the last the primary one.
struct Question {
    title: String,
    warning: Option<&'static str>,
    lines: Vec<String>,
    actions: Vec<(&'static str, Choice)>,
}

/// What Delete Permanently's own question warns first.
const PERMANENT_WARNING: &str = "This can't be undone. The files don't go to the Trash: they are deleted from their drive right away, and nothing can bring them back.";

/// The confirmation's question. Delete asks whether to move the files to
/// the Trash or just remove the photos, when `trash` can take any of them;
/// Delete and Move to Trash offer Delete Permanently… when `permanent` has
/// photos on a drive with no Trash, which asks again before anything is
/// deleted.
fn question(
    plan: &Plan,
    trash: Option<&Plan>,
    permanent: Option<&Plan>,
    verb: &Verb,
    language: crate::app::ui::i18n::Language,
) -> Question {
    let mut q = delete_or(plan, trash, permanent, verb, language);
    if let (Some(p), Verb::Delete { .. } | Verb::Trash) = (permanent, verb) {
        let n = p.summary().files;
        q.lines.push(language.format("Delete Permanently… deletes the {0} on a drive with no Trash for good, once you confirm.", &[("{0}", (match n {
                1 => language.text("file of the 1 photo").to_string(),
                n => language.format("files of the {n} photos", &[("{n}", n.to_string())]),
            }))]));
        // Never the primary action.
        let at = q.actions.len().saturating_sub(1);
        q.actions.insert(
            at,
            (language.text("Delete Permanently…"), Choice::Permanent),
        );
    }
    q
}

/// [`question`] before Delete Permanently… is offered.
fn delete_or(
    plan: &Plan,
    trash: Option<&Plan>,
    permanent: Option<&Plan>,
    verb: &Verb,
    language: crate::app::ui::i18n::Language,
) -> Question {
    let (title, lines, actions) =
        match (verb, trash) {
            (Verb::Delete { rejected }, Some(trash)) => {
                let (s, t) = (plan.summary(), trash.summary());
                let mut lines = Vec::new();
                if s.names.len() > 1 {
                    lines.push(names_line(&s.names, language));
                }
                lines.push(trash_line(t, language));
                // What Remove takes and Move to Trash leaves: files that can't go.
                let only_removed: Vec<&file_ops::Skipped> = trash
                    .skipped()
                    .iter()
                    .filter(|k| plan.skipped().iter().all(|r| r.photo != k.photo))
                    .collect();
                if let Some(first) = only_removed.first() {
                    let n = only_removed.len();
                    lines.push(language.format(
                    "{0} can only be removed from the catalog; Move to Trash leaves {1}: {2}",
                    &[
                        ("{0}", language.plural(n, "photo", "photos")),
                        (
                            "{1}",
                            (if n == 1 {
                                    language.text("it")
                                } else {
                                    language.text("them")
                                }).to_string(),
                        ),
                        ("{2}", format!("{}", first.reason)),
                    ],
                ));
                }
                // Either way, these go with the photos removed.
                copies_line(&mut lines, s, language);
                edits_line(&mut lines, s, language);
                shared_line(&mut lines, t, language);
                if t.other_computers {
                    lines.push(language.text(OTHER_COMPUTERS_TRASH).into());
                }
                if let Some(first) = plan.skipped().first() {
                    let n = plan.skipped().len();
                    lines.push(format!(
                        "{} {}: {}",
                        language.plural(n, "photo is", "photos are"),
                        if n == 1 {
                            language.text("left as it is")
                        } else {
                            language.text("left as they are")
                        },
                        first.reason
                    ));
                }
                let title = match s.names.as_slice() {
                    [one] if !rejected => language.format(
                        "Move “{one}” to the Trash, or just remove it from the catalog?",
                        &[("{one}", one.to_string())],
                    ),
                    names => language.format(
                        "Move the {0} {1} to the Trash, or just remove {2} from the catalog?",
                        &[
                            ("{0}", format!("{}", names.len())),
                            (
                                "{1}",
                                (match (rejected, names.len()) {
                                    (true, 1) => language.text("rejected photo"),
                                    (true, _) => language.text("rejected photos"),
                                    (false, 1) => language.text("selected photo"),
                                    (false, _) => language.text("selected photos"),
                                })
                                .to_string(),
                            ),
                            (
                                "{2}",
                                (if names.len() == 1 {
                                    language.text("it")
                                } else {
                                    language.text("them")
                                })
                                .to_string(),
                            ),
                        ],
                    ),
                };
                (
                    title,
                    lines,
                    vec![
                        (language.text("Remove from Catalog"), Choice::Plan),
                        (language.text("Move to Trash"), Choice::Trash),
                    ],
                )
            }
            // None of the files can go to the Trash, and some can only be
            // deleted permanently.
            (Verb::Delete { rejected }, None) if permanent.is_some() => {
                let (_, lines, action) = question_of(plan, &Verb::Remove, language);
                let s = plan.summary();
                let title = match s.names.as_slice() {
                    [one] if !rejected => language.format(
                        "Remove “{one}” from the catalog, or delete it permanently?",
                        &[("{one}", one.to_string())],
                    ),
                    names => language.format(
                        "Remove the {0} {1} from the catalog, or delete {2} permanently?",
                        &[
                            ("{0}", format!("{}", names.len())),
                            (
                                "{1}",
                                (match (rejected, names.len()) {
                                    (true, 1) => language.text("rejected photo"),
                                    (true, _) => language.text("rejected photos"),
                                    (false, 1) => language.text("selected photo"),
                                    (false, _) => language.text("selected photos"),
                                })
                                .to_string(),
                            ),
                            (
                                "{2}",
                                (if names.len() == 1 {
                                    language.text("it")
                                } else {
                                    language.text("them")
                                })
                                .to_string(),
                            ),
                        ],
                    ),
                };
                (title, lines, vec![(action, Choice::Plan)])
            }
            (Verb::Delete { .. }, None) => {
                let (title, lines, action) = question_of(plan, &Verb::Remove, language);
                (title, lines, vec![(action, Choice::Plan)])
            }
            _ => {
                let (title, lines, action) = question_of(plan, verb, language);
                (title, lines, vec![(action, Choice::Plan)])
            }
        };
    Question {
        title,
        warning: (*verb == Verb::DeletePermanently).then_some(language.text(PERMANENT_WARNING)),
        lines,
        actions,
    }
}

/// `files` files, and `companions` sidecar files when there are any.
fn files_and_sidecars(
    files: usize,
    companions: usize,
    language: crate::app::ui::i18n::Language,
) -> String {
    if companions > 0 {
        language.format(
            "{0} (and {1})",
            &[
                ("{0}", language.plural(files, "file", "files")),
                (
                    "{1}",
                    language.plural(companions, "sidecar file", "sidecar files"),
                ),
            ],
        )
    } else {
        language.plural(files, "file", "files")
    }
}

/// What a move does on disk: copied to another drive, with the rest (on
/// the destination's drive already) moved by renaming.
fn move_lines(s: &file_ops::Summary, language: crate::app::ui::i18n::Language) -> Vec<String> {
    let mut lines = Vec::new();
    let (mut files, mut companions) = (s.files, s.companions);
    if let Some(across) = &s.across {
        lines.push(across_line(across, language));
        files = files.saturating_sub(across.files);
        companions = companions.saturating_sub(across.companions);
    }
    if files > 0 || s.across.is_none() {
        lines.push(language.format(
            "{0} will be moved on disk.",
            &[("{0}", files_and_sidecars(files, companions, language))],
        ));
    }
    lines
}

/// What a move to another drive does: copies the files there, checks
/// them, then puts their originals in the Trash; those on a network share,
/// which has no Trash, stay there.
fn across_line(across: &file_ops::Across, language: crate::app::ui::i18n::Language) -> String {
    let (files, companions) = (across.files, across.companions);
    let what = files_and_sidecars(files, companions, language);
    let drive = crate::platform::volume::name_of_mount(&across.volume);
    let (copied, free) = (size(across.bytes), size(across.available));
    if across.originals_stay > 0 && across.originals_stay >= files {
        let stay = match files + companions {
            1 => language.text("Its original stays"),
            _ => language.text("Their originals stay"),
        };
        return language.format("{what} will be copied to “{drive}” ({copied} of {free} free) and checked. {stay} on the network share: it has no Trash.", &[("{what}", what), ("{drive}", drive), ("{copied}", copied), ("{free}", free), ("{stay}", stay.to_string())]);
    }
    let mut line = language.format("{what} will be copied to “{drive}” ({copied} of {free} free), checked, and then {0} put in the Trash.", &[("{what}", what), ("{drive}", drive), ("{copied}", copied), ("{free}", free), ("{0}", (if files + companions == 1 {
            language.text("its original")
        } else {
            language.text("their originals")
        }).to_string())]);
    match across.originals_stay {
        0 => {}
        1 => line.push_str(
            language.text(" The original of 1 file stays on its network share: it has no Trash."),
        ),
        n => line.push_str(&language.format(
            " The originals of {n} files stay on their network share: it has no Trash.",
            &[("{n}", format!("{n}"))],
        )),
    }
    line
}

/// What moving a folder to another drive does: copies all of it there,
/// checks it, then puts the folder in the Trash; one on a network share,
/// which has no Trash, stays there.
fn folder_across_line(
    across: &file_ops::Across,
    language: crate::app::ui::i18n::Language,
) -> String {
    let drive = crate::platform::volume::name_of_mount(&across.volume);
    let stays = across.originals_stay > 0;
    let then = match stays {
        true => language.text(". The folder stays on the network share: it has no Trash."),
        false => language.text(", and then the folder put in the Trash."),
    };
    if across.files == 0 {
        return language.format(
            "Its folders will be made on “{drive}”{then}",
            &[("{drive}", drive), ("{then}", then.to_string())],
        );
    }
    let checked = match stays {
        true => language.text(" and checked"),
        false => language.text(", checked"),
    };
    language.format(
        "Its {0} will be copied to “{1}” ({2} of {3} free){checked}{then}",
        &[
            ("{0}", language.plural(across.files, "file", "files")),
            ("{1}", drive),
            ("{2}", size(across.bytes)),
            ("{3}", size(across.available)),
            ("{checked}", checked.to_string()),
            ("{then}", then.to_string()),
        ],
    )
}

/// `bytes` as a drive's size or free space is shown: gigabytes, or under
/// one, megabytes.
fn size(bytes: u64) -> String {
    match bytes as f64 {
        b if b >= 1e9 => format!("{:.1} GB", b / 1e9).replace(".0 GB", " GB"),
        b => format!("{:.0} MB", (b / 1e6).max(1.)),
    }
}

/// The originals a move to another drive left beside their copies, as the
/// top bar ends: the first, and why.
fn kept_line(kept: &[file_ops::KeptOriginal]) -> Option<String> {
    let first = kept.first()?;
    let name = first.path.file_name().unwrap_or_default().to_string_lossy();
    Some(format!(
        " · {}: {name}, {}",
        if kept.len() == 1 {
            "1 original stays where it was beside its copy".to_string()
        } else {
            format!(
                "{} originals stay where they were beside their copies",
                kept.len()
            )
        },
        first.why
    ))
}

/// [`question`] for one plan and its one action.
fn question_of(
    plan: &Plan,
    verb: &Verb,
    language: crate::app::ui::i18n::Language,
) -> (String, Vec<String>, &'static str) {
    let s = plan.summary();
    let mut lines = Vec::new();
    if s.names.len() > 1 {
        lines.push(names_line(&s.names, language));
    }
    let left = |lines: &mut Vec<String>, stay: (&str, &str)| {
        if !plan.skipped().is_empty() {
            let n = plan.skipped().len();
            lines.push(format!(
                "{} {}: {}",
                language.plural(n, "photo is", "photos are"),
                if n == 1 { stay.0 } else { stay.1 },
                plan.skipped()
                    .first()
                    .map(|s| s.reason.to_string())
                    .unwrap_or_default()
            ));
        }
    };
    let (title, action) = match verb {
        Verb::Remove | Verb::Delete { .. } => {
            lines.push(
                language
                    .text("Remove from Catalog leaves the files on disk.")
                    .into(),
            );
            if s.copies > 0 {
                lines.push(
                    language.format(
                        "{0} removed with {1}.",
                        &[
                            (
                                "{0}",
                                language.plural(s.copies, "virtual copy is", "virtual copies are"),
                            ),
                            (
                                "{1}",
                                (if s.copies == 1 {
                                    language.text("its photo")
                                } else {
                                    language.text("their photos")
                                })
                                .to_string(),
                            ),
                        ],
                    ),
                );
            }
            if s.edited > 0 {
                lines.push(language.format("{0} edits in RAWmakase; they are removed too. Adding the file again doesn't bring them back.", &[("{0}", language.plural(s.edited, "photo has", "photos have"))]));
            }
            left(
                &mut lines,
                (
                    language.text("left as it is"),
                    language.text("left as they are"),
                ),
            );
            let title = match s.names.as_slice() {
                [one] if s.photos == 1 => language.format(
                    "Remove “{one}” from the catalog?",
                    &[("{one}", one.to_string())],
                ),
                _ => language.format(
                    "Remove {0} from the catalog?",
                    &[("{0}", language.plural(s.photos, "photo", "photos"))],
                ),
            };
            (title, language.text("Remove from Catalog"))
        }
        Verb::Trash => {
            lines.push(trash_line(s, language));
            copies_line(&mut lines, s, language);
            edits_line(&mut lines, s, language);
            shared_line(&mut lines, s, language);
            if s.other_computers {
                lines.push(language.text(OTHER_COMPUTERS_TRASH).into());
            }
            left(
                &mut lines,
                (
                    language.text("left as it is"),
                    language.text("left as they are"),
                ),
            );
            let title = match s.names.as_slice() {
                [one] => {
                    language.format("Move “{one}” to the Trash?", &[("{one}", one.to_string())])
                }
                names => language.format(
                    "Move {0} to the Trash?",
                    &[("{0}", language.plural(names.len(), "photo", "photos"))],
                ),
            };
            (title, language.text("Move to Trash"))
        }
        Verb::DeletePermanently => {
            lines.push(language.format(
                "{0} will be deleted from disk.",
                &[("{0}", files_and_sidecars(s.files, s.companions, language))],
            ));
            if s.copies > 0 {
                lines.push(
                    language.format(
                        "{0} removed with {1}.",
                        &[
                            (
                                "{0}",
                                language.plural(s.copies, "virtual copy is", "virtual copies are"),
                            ),
                            (
                                "{1}",
                                (if s.copies == 1 {
                                    language.text("its photo")
                                } else {
                                    language.text("their photos")
                                })
                                .to_string(),
                            ),
                        ],
                    ),
                );
            }
            if s.edited > 0 {
                lines.push(language.format(
                    "{0} edits in RAWmakase; they are deleted too.",
                    &[("{0}", language.plural(s.edited, "photo has", "photos have"))],
                ));
            }
            shared_line(&mut lines, s, language);
            if s.other_computers {
                lines.push(
                    language
                        .text("Other computers using this catalog lose these photos too.")
                        .into(),
                );
            }
            left(
                &mut lines,
                (
                    language.text("left as it is"),
                    language.text("left as they are"),
                ),
            );
            let title = match s.names.as_slice() {
                [one] => {
                    language.format("Delete “{one}” permanently?", &[("{one}", one.to_string())])
                }
                names => language.format(
                    "Delete {0} permanently?",
                    &[("{0}", language.plural(names.len(), "photo", "photos"))],
                ),
            };
            (title, language.text("Delete Permanently"))
        }
        Verb::TrashFolder { name, .. } => {
            let tree = s.tree.clone().unwrap_or_default();
            lines.extend(trash_folder_lines(s, &tree, language));
            (
                trash_folder_title(name, &tree, language),
                language.text("Move to Trash"),
            )
        }
        Verb::MoveFolder {
            name, into, joins, ..
        } => {
            lines.push(language.format(
                "The folder moves on disk with the {0} and the folders in it.",
                &[("{0}", language.plural(s.photos, "photo", "photos"))],
            ));
            if let Some(joins) = joins {
                lines.push(language.format(
                    "“{name}” is no longer a root folder: it becomes a folder of “{joins}”.",
                    &[("{name}", name.to_string()), ("{joins}", joins.to_string())],
                ));
            }
            if let Some(across) = &s.across {
                lines.push(folder_across_line(across, language));
            }
            if s.other_computers {
                lines.push(
                    language.text("Other computers using this catalog find these photos missing until the folder moves there too.")
                        .into(),
                );
            }
            (
                language.format(
                    "Move folder “{name}” into “{into}”?",
                    &[("{name}", name.to_string()), ("{into}", into.to_string())],
                ),
                language.text("Move"),
            )
        }
        // Their dialogs ask; this is what they planned.
        Verb::Rename { .. } | Verb::RenameFolder { .. } => {
            for (old, new) in s.renames.iter().take(8) {
                lines.push(format!("{old} → {new}"));
            }
            left(
                &mut lines,
                (
                    language.text("left as it is"),
                    language.text("left as they are"),
                ),
            );
            (
                language.format(
                    "Rename {0}?",
                    &[("{0}", language.plural(s.renames.len(), "photo", "photos"))],
                ),
                language.text("Rename"),
            )
        }
        Verb::Move { .. } | Verb::Create { .. } => {
            lines.extend(move_lines(s, language));
            if s.copies > 0 {
                lines.push(
                    language.format(
                        "{0} with {1}.",
                        &[
                            (
                                "{0}",
                                language.plural(s.copies, "virtual copy goes", "virtual copies go"),
                            ),
                            (
                                "{1}",
                                (if s.copies == 1 {
                                    language.text("its photo")
                                } else {
                                    language.text("their photos")
                                })
                                .to_string(),
                            ),
                        ],
                    ),
                );
            }
            shared_line(&mut lines, s, language);
            if s.other_computers {
                lines.push(
                    language.text("Other computers using this catalog find these photos missing until the files move there too.")
                        .into(),
                );
            }
            left(
                &mut lines,
                (
                    language.text("staying where it is"),
                    language.text("staying where they are"),
                ),
            );
            let photos = match s.names.as_slice() {
                [one] => format!("“{one}”"),
                _ => language.plural(s.files, "photo", "photos"),
            };
            match verb {
                Verb::Create { name, parent, .. } => (
                    language.format(
                        "Make folder “{name}” in “{parent}” and move {photos} into it?",
                        &[
                            ("{name}", name.to_string()),
                            ("{parent}", parent.to_string()),
                            ("{photos}", photos),
                        ],
                    ),
                    language.text("Make Folder and Move"),
                ),
                Verb::Move { to } => (
                    language.format(
                        "Move {photos} to “{to}”?",
                        &[("{photos}", photos), ("{to}", to.to_string())],
                    ),
                    language.text("Move"),
                ),
                Verb::Remove
                | Verb::Delete { .. }
                | Verb::Trash
                | Verb::DeletePermanently
                | Verb::Rename { .. }
                | Verb::RenameFolder { .. }
                | Verb::MoveFolder { .. }
                | Verb::TrashFolder { .. } => unreachable!(),
            }
        }
    };
    (title, lines, action)
}

/// "Move folder “trip” and its 3 folders, 120 photos and 14 other files
/// to the Trash?", each part left out when there is none.
fn trash_folder_title(
    name: &str,
    t: &file_ops::TreeCounts,
    language: crate::app::ui::i18n::Language,
) -> String {
    let parts: Vec<String> = [
        (t.folders, language.text("folder"), language.text("folders")),
        (t.photos, language.text("photo"), language.text("photos")),
        (
            t.other_files,
            language.text("other file"),
            language.text("other files"),
        ),
    ]
    .into_iter()
    .filter(|(n, ..)| *n > 0)
    .map(|(n, one, many)| language.plural(n, one, many))
    .collect();
    match parts.as_slice() {
        [] => language.format(
            "Move empty folder “{name}” to the Trash?",
            &[("{name}", name.to_string())],
        ),
        [one] => language.format(
            "Move folder “{name}” and its {one} to the Trash?",
            &[("{name}", name.to_string()), ("{one}", one.to_string())],
        ),
        [rest @ .., last] => language.format(
            "Move folder “{name}” and its {0} and {last} to the Trash?",
            &[
                ("{name}", name.to_string()),
                ("{0}", rest.join(", ")),
                ("{last}", last.to_string()),
            ],
        ),
    }
}

/// What a folder's question says below its title: its other files by name,
/// the virtual copies and edits that go, and what the catalog has in it
/// that isn't on disk.
fn trash_folder_lines(
    s: &file_ops::Summary,
    t: &file_ops::TreeCounts,
    language: crate::app::ui::i18n::Language,
) -> Vec<String> {
    let mut lines = Vec::new();
    if t.other_files > 0 {
        let more = t.other_files - t.other_names.len();
        let names = t.other_names.join(", ");
        lines.push(match more {
            0 => language.format("Other files: {names}.", &[("{names}", names)]),
            n => language.format(
                "Other files: {names} and {n} more.",
                &[("{names}", names), ("{n}", format!("{n}"))],
            ),
        });
    }
    // Copies of photos elsewhere are said apart.
    let own = file_ops::Summary {
        copies: s.copies.saturating_sub(t.stray_copies),
        ..s.clone()
    };
    copies_line(&mut lines, &own, language);
    if t.stray_copies > 0 {
        lines.push(
            language.format(
                "{0} in it, of {1} elsewhere, {2} removed too.",
                &[
                    (
                        "{0}",
                        language.plural(t.stray_copies, "virtual copy", "virtual copies"),
                    ),
                    (
                        "{1}",
                        (if t.stray_copies == 1 {
                            language.text("a photo")
                        } else {
                            language.contextual("file-operation.photos", "photos")
                        })
                        .to_string(),
                    ),
                    (
                        "{2}",
                        (if t.stray_copies == 1 {
                            language.contextual("file-operation.auxiliary", "is")
                        } else {
                            language.contextual("file-operation.auxiliary", "are")
                        })
                        .to_string(),
                    ),
                ],
            ),
        );
    }
    edits_line(&mut lines, s, language);
    if t.missing_photos > 0 {
        lines.push(
            language.format(
                "{0} in the catalog whose {1} missing {2} removed from the catalog too.",
                &[
                    ("{0}", language.plural(t.missing_photos, "photo", "photos")),
                    (
                        "{1}",
                        (if t.missing_photos == 1 {
                            language.text("file is")
                        } else {
                            language.text("files are")
                        })
                        .to_string(),
                    ),
                    (
                        "{2}",
                        (if t.missing_photos == 1 {
                            language.contextual("file-operation.auxiliary", "is")
                        } else {
                            language.contextual("file-operation.auxiliary", "are")
                        })
                        .to_string(),
                    ),
                ],
            ),
        );
    }
    if t.missing_folders > 0 {
        lines.push(
            language.format(
                "{0} in the catalog that {1} missing on disk {2} removed from the catalog too.",
                &[
                    (
                        "{0}",
                        language.plural(t.missing_folders, "folder", "folders"),
                    ),
                    (
                        "{1}",
                        (if t.missing_folders == 1 {
                            language.contextual("file-operation.existing", "is")
                        } else {
                            language.contextual("file-operation.existing", "are")
                        })
                        .to_string(),
                    ),
                    (
                        "{2}",
                        (if t.missing_folders == 1 {
                            language.contextual("file-operation.auxiliary", "is")
                        } else {
                            language.contextual("file-operation.auxiliary", "are")
                        })
                        .to_string(),
                    ),
                ],
            ),
        );
    }
    if s.other_computers {
        lines.push(language.text(OTHER_COMPUTERS_TRASH).into());
    }
    lines
}

/// "2 files (and 1 sidecar file) go to the Trash."
fn trash_line(s: &file_ops::Summary, language: crate::app::ui::i18n::Language) -> String {
    let files = match (s.files, s.companions) {
        (n, 0) => language.plural(n, "file", "files"),
        (n, c) => language.format(
            "{0} (and {1})",
            &[
                ("{0}", language.plural(n, "file", "files")),
                ("{1}", language.plural(c, "sidecar file", "sidecar files")),
            ],
        ),
    };
    language.format(
        "{files} {0} to the Trash.",
        &[
            ("{files}", files),
            (
                "{0}",
                (if s.files == 1 {
                    language.text("goes")
                } else {
                    language.text("go")
                })
                .to_string(),
            ),
        ],
    )
}

/// "1 virtual copy is removed with its photo."
fn copies_line(
    lines: &mut Vec<String>,
    s: &file_ops::Summary,
    language: crate::app::ui::i18n::Language,
) {
    if s.copies > 0 {
        lines.push(
            language.format(
                "{0} removed with {1}.",
                &[
                    (
                        "{0}",
                        language.plural(s.copies, "virtual copy is", "virtual copies are"),
                    ),
                    (
                        "{1}",
                        (if s.copies == 1 {
                            language.text("its photo")
                        } else {
                            language.text("their photos")
                        })
                        .to_string(),
                    ),
                ],
            ),
        );
    }
}

/// That edits made in RAWmakase go with photos removed, and don't come
/// back with a file put back from the Trash.
fn edits_line(
    lines: &mut Vec<String>,
    s: &file_ops::Summary,
    language: crate::app::ui::i18n::Language,
) {
    match s.edited {
        0 => {}
        1 => lines.push(language.text("1 photo has edits in RAWmakase; they are removed with it. Putting the file back from the Trash brings back the file, not its edits.").into()),
        n => lines.push(language.format("{n} photos have edits in RAWmakase; they are removed with them. Putting the files back from the Trash brings back the files, not their edits.", &[("{n}", format!("{n}"))])),
    }
}

/// What other computers sharing the catalog see of photos trashed here.
const OTHER_COMPUTERS_TRASH: &str =
    "Other computers using this catalog lose these photos too; their copies of the files stay.";

/// "1 sidecar file stays where it is: other files read it too."
fn shared_line(
    lines: &mut Vec<String>,
    s: &file_ops::Summary,
    language: crate::app::ui::i18n::Language,
) {
    let n = s.shared_companions.len();
    if n > 0 {
        lines.push(
            language.format(
                "{0} where {1}: other files read {2} too.",
                &[
                    (
                        "{0}",
                        language.plural(n, "sidecar file stays", "sidecar files stay"),
                    ),
                    (
                        "{1}",
                        (if n == 1 {
                            language.text("it is")
                        } else {
                            language.text("they are")
                        })
                        .to_string(),
                    ),
                    (
                        "{2}",
                        (if n == 1 {
                            language.text("it")
                        } else {
                            language.text("them")
                        })
                        .to_string(),
                    ),
                ],
            ),
        );
    }
}

/// How a finished operation is reported: stopped or left unfinished is a
/// failure, items it left as they were a warning.
fn outcome_level(outcome: &Outcome) -> Level {
    let unfinished =
        |r: &ItemResult| matches!(r, ItemResult::NeedsRecovery(_) | ItemResult::Interrupted);
    let left = |r: &ItemResult| matches!(r, ItemResult::Unchanged(_) | ItemResult::Kept);
    if outcome.stopped.is_some() || outcome.items.iter().any(|i| unfinished(&i.result)) {
        Level::Failure
    } else if outcome.items.iter().any(|i| left(&i.result)) {
        Level::Warning
    } else {
        Level::Done
    }
}

/// The top bar after a run: "Removed 3 photos from the catalog", with
/// what was left and why.
fn summary_of(outcome: &Outcome, verb: &Verb) -> String {
    let count = |f: fn(&ItemResult) -> bool| -> usize {
        outcome.items.iter().filter(|i| f(&i.result)).count()
    };
    let removed: usize = outcome
        .items
        .iter()
        .filter(|i| i.result == ItemResult::Removed)
        .map(|i| i.photos.len())
        .sum();
    let moved = count(|r| matches!(r, ItemResult::Moved { .. }));
    let created = count(|r| matches!(r, ItemResult::Created { .. })) > 0;
    let trashed = count(|r| *r == ItemResult::Trashed);
    let deleted = count(|r| *r == ItemResult::Deleted);
    let renamed: Vec<&str> = outcome
        .items
        .iter()
        .filter_map(|i| match &i.result {
            ItemResult::Renamed { name } => Some(name.as_str()),
            _ => None,
        })
        .collect();
    let folder_renamed = count(|r| matches!(r, ItemResult::FolderRenamed)) > 0;
    let folder_moved = count(|r| matches!(r, ItemResult::FolderMoved)) > 0;
    let last = |path: &str| path.rsplit('/').next().unwrap_or_default().to_string();
    let mut text = match verb {
        Verb::Rename {
            one: Some((old, _)),
        } if renamed.len() == 1 => format!("Renamed {old} to {}", renamed[0]),
        Verb::Rename { .. } => format!(
            "Renamed {}",
            widgets::plural(renamed.len(), "photo", "photos")
        ),
        Verb::RenameFolder { from, .. } if !folder_renamed => {
            format!("Folder {} not renamed", last(from))
        }
        Verb::RenameFolder { from, to, .. } => {
            format!("Renamed folder {} to {}", last(from), last(to))
        }
        Verb::TrashFolder { name, .. } if trashed == 0 => {
            format!("Folder {name} not moved to the Trash")
        }
        Verb::TrashFolder { name, .. } => {
            match outcome.items.iter().map(|i| i.photos.len()).sum() {
                0 => format!("Moved folder {name} to the Trash"),
                n => format!(
                    "Moved folder {name} to the Trash with {}",
                    widgets::plural(n, "photo", "photos")
                ),
            }
        }
        Verb::MoveFolder { name, .. } if !folder_moved => format!("Folder {name} not moved"),
        Verb::MoveFolder { name, into, .. } => format!("Moved folder {name} into {into}"),
        Verb::Trash => format!(
            "Moved {} to the Trash",
            widgets::plural(trashed, "photo", "photos")
        ),
        Verb::DeletePermanently => format!(
            "Deleted {} permanently",
            widgets::plural(deleted, "photo", "photos")
        ),
        Verb::Remove | Verb::Delete { .. } => format!(
            "Removed {} from the catalog",
            widgets::plural(removed, "photo", "photos")
        ),
        Verb::Move { to } => format!(
            "Moved {} to {to}",
            widgets::plural(moved, "photo", "photos")
        ),
        Verb::Create { name, .. } if !created => format!("Folder {name} not made"),
        Verb::Create {
            name, moving: true, ..
        } => format!(
            "Made folder {name} and moved {} into it",
            widgets::plural(moved, "photo", "photos")
        ),
        Verb::Create { name, .. } => format!("Made folder {name}"),
    };
    let left: Vec<String> = outcome
        .items
        .iter()
        .filter_map(|i| match &i.result {
            ItemResult::Removed
            | ItemResult::Moved { .. }
            | ItemResult::Trashed
            | ItemResult::Deleted
            | ItemResult::Renamed { .. }
            | ItemResult::FolderRenamed
            | ItemResult::FolderMoved
            | ItemResult::Created { .. }
            | ItemResult::Imported => None,
            ItemResult::Unchanged(why) => Some(why.clone().unwrap_or_else(|| "unchanged".into())),
            ItemResult::NeedsRecovery(why) => Some(why.clone()),
            ItemResult::Kept => Some("kept as it is".into()),
            ItemResult::Interrupted => Some("interrupted".into()),
        })
        .collect();
    if !left.is_empty() {
        let what = match verb {
            Verb::Create { .. } if !created => String::new(),
            Verb::RenameFolder { .. } | Verb::MoveFolder { .. } | Verb::TrashFolder { .. } => {
                String::new()
            }
            _ => format!(" · {} left", widgets::plural(left.len(), "photo", "photos")),
        };
        text.push_str(&format!("{what}: {}", left[0]));
        // Nothing is deleted instead: that is the user's to do.
        let no_trash = TrashError::Unsupported.to_string();
        if left.contains(&no_trash) {
            text.push_str(&format!(
                " Delete it in {} if you're sure.",
                crate::platform::reveal::MANAGER
            ));
        }
    }
    let kept: Vec<file_ops::KeptOriginal> = outcome
        .items
        .iter()
        .flat_map(|i| i.originals_kept.iter().cloned())
        .collect();
    if let Some(kept) = kept_line(&kept) {
        text.push_str(&kept);
    }
    // What the Trash also took of a folder, added after it was checked.
    for note in outcome.items.iter().filter_map(|i| i.note.as_deref()) {
        text.push_str(&format!(" · {note}"));
    }
    if let Some(stopped) = &outcome.stopped {
        text.push_str(&format!(" · stopped: {stopped}"));
    }
    text
}

impl Editor {
    /// Remove from Catalog for `photos` (⌥Delete, the thumbnail menu):
    /// saves what is open, keeps the catalog quiet and plans it, then asks.
    /// Nothing is held when the save fails.
    pub(in crate::app) fn request_photo_removal(&mut self, photos: Vec<PhotoId>) {
        if !photos.is_empty() {
            self.request_file_op(FileOp::RemoveFromCatalog { photos }, None, Verb::Remove);
        }
    }

    /// Delete for `photos`: asks whether to move their files to the Trash
    /// or just remove them from the catalog, both planned at once; the
    /// rejected photos of the source when `rejected` (Delete Rejected
    /// Photos).
    pub(in crate::app) fn request_photo_delete(&mut self, photos: Vec<PhotoId>, rejected: bool) {
        if !photos.is_empty() {
            let trash = FileOp::TrashPhotos {
                photos: photos.clone(),
            };
            let permanent = FileOp::DeletePhotos {
                photos: photos.clone(),
            };
            self.request_file_op_or(
                FileOp::RemoveFromCatalog { photos },
                Some(trash),
                Some(permanent),
                Verb::Delete { rejected },
            );
        }
    }

    /// Move to Trash… for the folder of `root` at logical path `logical`
    /// (a folder's menu in the Folders panel): saves what is open, keeps
    /// the catalog quiet and plans it, then asks.
    pub(in crate::app) fn request_folder_trash(
        &mut self,
        root: crate::catalog::RootId,
        logical: String,
    ) {
        let name = logical.rsplit('/').next().unwrap_or_default().to_string();
        let op = FileOp::TrashFolder {
            root,
            folder: logical.clone(),
        };
        self.request_file_op(
            op,
            None,
            Verb::TrashFolder {
                root,
                logical,
                name,
            },
        );
    }

    /// Move to Trash for `photos` (⌘⌥⇧Delete), offering Delete
    /// Permanently… for those on a drive with no Trash.
    pub(in crate::app) fn request_photo_trash(&mut self, photos: Vec<PhotoId>) {
        if !photos.is_empty() {
            let permanent = FileOp::DeletePhotos {
                photos: photos.clone(),
            };
            self.request_file_op_or(
                FileOp::TrashPhotos { photos },
                None,
                Some(permanent),
                Verb::Trash,
            );
        }
    }

    /// Delete Rejected Photos (⌘Delete, the Library menu): Delete for the
    /// rejected photos of the source shown, whatever is selected or
    /// filtered.
    pub(in crate::app) fn request_rejected_delete(&mut self) {
        if self.library.is_none() {
            return;
        }
        // Saved before the photos are chosen: saving the open edit or a
        // metadata draft can change which photos a smart collection shows.
        if !self.flush() {
            self.messages.fail(format!(
                "The open photo's edit could not be saved; {}",
                Verb::Delete { rejected: true }.nothing()
            ));
            return;
        }
        let Some(library) = &self.library else {
            return;
        };
        if !library.source_settled() {
            self.messages
                .warn("This smart collection is still updating; try again in a moment");
            return;
        }
        let rejected = library.rejected_in_source();
        if rejected.is_empty() {
            self.messages.warn("No rejected photos here");
        } else {
            self.request_photo_delete(rejected, true);
        }
    }

    /// Moves `photos` to catalog folder `to`, named `name` (dropped on it,
    /// or chosen in Move to Folder…), once confirmed.
    pub(in crate::app) fn request_photo_move(
        &mut self,
        photos: Vec<PhotoId>,
        root: crate::catalog::RootId,
        to: String,
        name: String,
    ) {
        if !photos.is_empty() {
            self.request_file_op(
                FileOp::MovePhotos { photos, root, to },
                None,
                Verb::Move { to: name },
            );
        }
    }

    /// Plans `op`, and `trash` beside it for Delete: saves what is open,
    /// keeps the catalog quiet and plans them on a worker, then asks.
    /// Nothing is held when the save fails.
    fn request_file_op(&mut self, op: FileOp, trash: Option<FileOp>, verb: Verb) {
        self.request_file_op_or(op, trash, None, verb);
    }

    /// [`Self::request_file_op`], with `permanent` planned beside too: the
    /// Delete Permanently… Delete and Move to Trash offer.
    fn request_file_op_or(
        &mut self,
        op: FileOp,
        trash: Option<FileOp>,
        permanent: Option<FileOp>,
        verb: Verb,
    ) {
        // A dialog that led here holds nothing.
        if matches!(
            self.file_ops.state,
            State::Choosing(_)
                | State::Naming(_)
                | State::RenamingFolder(_)
                | State::ChoosingParent(_)
        ) {
            self.file_ops.state = State::Idle;
        }
        if self.activity.is_busy() || !matches!(self.file_ops.state, State::Idle) {
            self.messages.warn("Finish what is running first");
            return;
        }
        let Some(location) = self
            .library
            .as_ref()
            .map(|l| l.session.catalog().location().clone())
        else {
            return;
        };
        // Saved first, with nothing processed in between: a failed save
        // stops here.
        if !self.flush() {
            self.messages.fail(format!(
                "The open photo's edit could not be saved; {}",
                verb.nothing()
            ));
            return;
        }
        if !self.activity.begin_file_change() {
            return;
        }
        if let Some(library) = &mut self.library {
            library.suspend_background_reads();
        }
        self.file_ops.state = State::Planning {
            catalog: location.clone(),
            verb,
        };
        let ctx = self.context.clone();
        let system_trash = self.file_ops.trash.clone();
        crate::app::task::spawn(
            self.tx.clone(),
            ctx,
            move |tx| {
                let planned = crate::catalog::Catalog::open(&location)
                    .map_err(|e| format!("{e:#}"))
                    .and_then(|catalog| {
                        // The Trash runs put files in, which is asked
                        // which drives have none.
                        let planned = |op| {
                            file_ops::plan_with_trash(&catalog, op, &*system_trash)
                                .map_err(|e| e.to_string())
                        };
                        let plan = planned(op)?;
                        let trash = trash.map(planned).transpose()?;
                        let permanent = permanent.map(planned).transpose()?;
                        Ok(Planned {
                            plan,
                            trash,
                            permanent,
                        })
                    });
                let _ = tx.send(crate::app::worker::Event::FileOpPlanned(Box::new(planned)));
            },
            |tx, message| {
                let _ = tx.send(crate::app::worker::Event::FileOpPlanned(Box::new(Err(
                    message,
                ))));
            },
        );
    }

    /// Delete and Backspace in Develop, as in the Library: for the
    /// filmstrip's selection when the open photo is in it, else the open
    /// photo. Not while a tool is open, as tools take Delete for their own
    /// spots, masks and guides, nor behind a menu or a dialog.
    pub(in crate::app) fn develop_delete_key(&mut self, ctx: &egui::Context) {
        if !self.view.is(crate::app::develop::state::Tool::None)
            || egui::Popup::is_any_open(ctx)
            || self.command_modal()
        {
            return;
        }
        // Which of the delete commands was pressed (see `Library::delete_command`).
        use crate::app::shell::commands::registry::bindings as b;
        let pressed = self
            .keys(ctx)
            .take_first(&[
                &b::DEVELOP_DELETE,
                &b::DEVELOP_REMOVE_FROM_CATALOG,
                &b::DEVELOP_DELETE_REJECTED,
                &b::DEVELOP_TRASH,
            ])
            .map(|(i, _)| {
                use crate::app::library::DeleteKey;
                [
                    DeleteKey::Delete,
                    DeleteKey::Remove,
                    DeleteKey::DeleteRejected,
                    DeleteKey::Trash,
                ][i]
            });
        let (Some(command), Some(open), Some(library)) =
            (pressed, self.document.catalog_photo, self.library.as_mut())
        else {
            return;
        };
        let selected = library.selected_photos();
        let ids = if selected.contains(&open) {
            selected
        } else {
            vec![open]
        };
        library.delete_command(command, ids);
    }

    /// The plan came back: it is asked about, or nothing is to be done. A
    /// folder made with nothing moving into it was asked for already, by
    /// New Folder Inside…'s Create.
    pub(in crate::app) fn file_op_planned(&mut self, planned: Result<Planned, String>) {
        let State::Planning { catalog, verb } = std::mem::take(&mut self.file_ops.state) else {
            return;
        };
        if !self.showing_catalog(&catalog) {
            self.release_files();
            return;
        }
        let planned = planned.map(|p| Planned {
            permanent: p.permanent.filter(|p| !p.is_empty()),
            ..p
        });
        // Nothing can go to the Trash, and some can only be deleted
        // permanently: that question is asked instead.
        let (planned, verb) = match (planned, verb) {
            (
                Ok(Planned {
                    plan,
                    permanent: Some(permanent),
                    ..
                }),
                Verb::Trash,
            ) if plan.is_empty() => (
                Ok(Planned {
                    plan: permanent,
                    trash: None,
                    permanent: None,
                }),
                Verb::DeletePermanently,
            ),
            other => other,
        };
        match planned {
            Ok(Planned { plan, .. }) if plan.is_empty() => {
                let text: String = match plan.skipped().first() {
                    Some(s) => format!("{}: {}", verb.nothing_to(), s.reason),
                    None => verb.nothing_to().into(),
                };
                self.messages.warn(text);
                self.release_files();
            }
            Ok(Planned {
                plan,
                trash,
                permanent,
            }) => {
                let generation = self.library.as_ref().map_or(0, |l| l.session.generation());
                // Asked already: by Create, or by Rename Folder…'s Rename.
                let asked = matches!(
                    verb,
                    Verb::Create { moving: false, .. } | Verb::RenameFolder { .. }
                );
                self.file_ops.state = State::Confirming {
                    plan: Box::new(plan),
                    // None of the files can go: Remove from Catalog alone.
                    trash: trash.filter(|t| !t.is_empty()).map(Box::new),
                    permanent: permanent.map(Box::new),
                    catalog,
                    generation,
                    verb,
                };
                if asked {
                    self.confirm_file_op();
                }
            }
            Err(e) => {
                self.messages.fail(format!("{}: {e}", verb.failed()));
                self.release_files();
            }
        }
    }

    /// The file operations' dialogs, while one is open.
    pub(in crate::app) fn file_op_window(&mut self, ctx: &egui::Context) {
        match &self.file_ops.state {
            State::Choosing(_) => return self.choose_folder_window(ctx),
            State::Naming(_) => return self.new_folder_window(ctx),
            State::Unfinished { .. } => return self.unfinished_window(ctx),
            State::Ordering { .. } => return self.ordering_window(ctx),
            State::Renaming(_) => return self.rename_window(ctx),
            State::RenamingFolder(_) => return self.rename_folder_window(ctx),
            State::ChoosingParent(_) => return self.choose_parent_window(ctx),
            State::Importing(_) => return self.import_window(ctx),
            _ => {}
        }
        let State::Confirming {
            plan,
            trash,
            permanent,
            verb,
            ..
        } = &self.file_ops.state
        else {
            return;
        };
        let q = question(
            plan,
            trash.as_deref(),
            permanent.as_deref(),
            verb,
            crate::app::ui::i18n::language(ctx),
        );
        let id = match verb {
            Verb::Remove => "remove-photos",
            Verb::Delete { .. } => "delete-photos",
            Verb::Trash => "trash-photos",
            Verb::DeletePermanently => "delete-permanently",
            Verb::Move { .. } | Verb::Create { .. } => "move-photos",
            Verb::Rename { .. } | Verb::RenameFolder { .. } => "rename",
            Verb::MoveFolder { .. } => "move-folder",
            Verb::TrashFolder { .. } => "trash-folder",
        };
        let labels: Vec<&str> = q.actions.iter().map(|a| a.0).collect();
        let chosen = widgets::destructive_choice_warned(
            ctx, id, &q.title, q.warning, &q.lines, "Cancel", &labels,
        );
        match chosen {
            None => {}
            Some(Some(i)) => match q.actions.get(i).map(|a| a.1) {
                Some(Choice::Trash) => self.confirm_file_op_with(true),
                Some(Choice::Permanent) => self.ask_delete_permanently(),
                Some(Choice::Plan) | None => self.confirm_file_op_with(false),
            },
            Some(None) => {
                self.file_ops.state = State::Idle;
                self.release_files();
            }
        }
    }

    /// Delete Permanently…: its own question, for the photos on a drive
    /// with no Trash, from the plan made with Delete's. Nothing is deleted
    /// until it is confirmed.
    pub(in crate::app) fn ask_delete_permanently(&mut self) {
        let State::Confirming {
            permanent: Some(permanent),
            catalog,
            generation,
            ..
        } = std::mem::take(&mut self.file_ops.state)
        else {
            return;
        };
        self.file_ops.state = State::Confirming {
            plan: permanent,
            trash: None,
            permanent: None,
            catalog,
            generation,
            verb: Verb::DeletePermanently,
        };
    }

    /// The confirmation's action: runs the plan on a worker.
    pub(in crate::app) fn confirm_file_op(&mut self) {
        self.confirm_file_op_with(false);
    }

    /// The confirmation's action, Delete's Move to Trash when `trash`:
    /// runs that plan on a worker.
    fn confirm_file_op_with(&mut self, trash: bool) {
        let State::Confirming {
            plan,
            trash: trashing,
            catalog,
            generation,
            verb,
            ..
        } = std::mem::take(&mut self.file_ops.state)
        else {
            return;
        };
        let (plan, verb) = match (verb, trashing) {
            (Verb::Delete { .. }, Some(plan)) if trash => (plan, Verb::Trash),
            (Verb::Delete { .. }, _) => (plan, Verb::Remove),
            (verb, _) => (plan, verb),
        };
        // Still the catalog it was planned for, not read again since.
        let current = self.library.as_ref().map(|l| l.session.generation());
        if !self.showing_catalog(&catalog) || current != Some(generation) {
            self.messages.warn(format!(
                "The catalog changed; {}. Try again.",
                verb.nothing()
            ));
            self.release_files();
            return;
        }
        let batch = plan.batch().clone();
        #[cfg(test)]
        let cancel = Arc::new(AtomicBool::new(self.file_ops.stop_first));
        #[cfg(not(test))]
        let cancel: Arc<AtomicBool> = Default::default();
        self.file_ops.state = State::Running {
            batch: batch.clone(),
            catalog: catalog.clone(),
            photos: plan.photos(),
            cancel: cancel.clone(),
            verb,
            progress: Progress {
                steps: plan.steps(),
                done: 0,
                read: None,
            },
        };
        let confirmed = plan.confirm();
        let failed_batch = batch.clone();
        let system_trash = self.file_ops.trash.clone();
        crate::app::task::spawn(
            self.tx.clone(),
            self.context.clone(),
            move |tx| {
                let done = crate::catalog::Catalog::open(&catalog)
                    .map_err(|e| format!("{e:#}"))
                    .and_then(|mut catalog| {
                        file_ops::execute(
                            &mut catalog,
                            confirmed,
                            &*system_trash,
                            Cancel::new(&cancel),
                        )
                        .map_err(|e| e.to_string())
                    });
                let _ = tx.send(crate::app::worker::Event::FileOpDone(batch, Box::new(done)));
            },
            move |tx, message| {
                let _ = tx.send(crate::app::worker::Event::FileOpDone(
                    failed_batch,
                    Box::new(Err(message)),
                ));
            },
        );
    }

    /// The run finished, failed or its thread stopped: what it did is read
    /// from the journal and applied, and the catalog is let go.
    pub(in crate::app) fn file_op_done(&mut self, batch: BatchId, done: Result<Outcome, String>) {
        let State::Running {
            batch: running,
            catalog,
            photos,
            cancel,
            verb,
            progress,
        } = std::mem::take(&mut self.file_ops.state)
        else {
            return;
        };
        if running != batch {
            self.file_ops.state = State::Running {
                batch: running,
                catalog,
                photos,
                cancel,
                verb,
                progress,
            };
            return;
        }
        if !self.showing_catalog(&catalog) {
            self.release_files();
            return;
        }
        let read = self
            .library
            .as_ref()
            .map(|l| file_ops::outcome(l.session.catalog(), &batch));
        let outcome = match (read, done) {
            (Some(Ok(mut outcome)), done) => {
                outcome.stopped = match done {
                    Ok(done) => done.stopped,
                    Err(e) => Some(e),
                };
                outcome
            }
            (_, Ok(outcome)) => outcome,
            // Neither the journal nor the worker says what was done: any of
            // the photos may be gone or moved, so all are forgotten as if
            // they were, and the catalog's own lists say where they are.
            (_, Err(e)) => {
                self.messages.fail(format!(
                    "The file operation stopped ({e}); the catalog was read again"
                ));
                self.forget_removed_photos(&photos);
                self.reread_after_files(&photos, &[]);
                self.release_files();
                return;
            }
        };
        let summary = summary_of(&outcome, &verb);
        match outcome_level(&outcome) {
            Level::Failure => self.messages.fail(summary),
            Level::Warning => self.messages.warn(summary),
            _ => self.messages.done(summary),
        }
        // The tree's selection and unfolded folders follow a folder renamed
        // or moved.
        let followed = match &verb {
            Verb::RenameFolder { root, from, to } => Some((*root, from, *root, to)),
            Verb::MoveFolder {
                root,
                from,
                to_root,
                to,
                ..
            } => Some((*root, from, *to_root, to)),
            _ => None,
        };
        if let Some((root, from, to_root, to)) = followed
            && outcome.items.iter().any(|i| {
                matches!(
                    i.result,
                    ItemResult::FolderRenamed | ItemResult::FolderMoved
                )
            })
            && let Some(library) = &mut self.library
        {
            library.folder_renamed(root, from, to_root, to);
        }
        // A selection in a folder put in the Trash goes to its parent.
        let trashed_folder = match &verb {
            Verb::TrashFolder { root, logical, .. }
                if outcome
                    .items
                    .iter()
                    .any(|i| i.result == ItemResult::Trashed) =>
            {
                Some((*root, logical.clone()))
            }
            _ => None,
        };
        if let (Some((root, logical)), Some(library)) = (&trashed_folder, &mut self.library) {
            library.folder_trashed(*root, logical);
        }
        // After the summary: a catalog that can't be read again says so.
        self.apply_file_outcome(&outcome);
        self.release_files();
    }

    /// Brings the app in step with what file operations did: removed
    /// photos forgotten, moved ones followed (the open photo, preview
    /// requests), the catalog read again for those and for folders made.
    fn apply_file_outcome(&mut self, outcome: &Outcome) {
        let ids = |f: fn(&ItemResult) -> bool| -> Vec<PhotoId> {
            outcome
                .items
                .iter()
                .filter(|i| f(&i.result))
                .flat_map(|i| i.photos.iter().copied())
                .collect()
        };
        let removed = ids(|r| {
            matches!(
                r,
                ItemResult::Removed | ItemResult::Trashed | ItemResult::Deleted
            )
        });
        // A folder renamed, moved or put in the Trash (by a run, recovery
        // or the user's choice) is read again, photos in it or not.
        let folder_changed = outcome.items.iter().any(|i| {
            matches!(
                i.result,
                ItemResult::FolderRenamed
                    | ItemResult::FolderMoved
                    | ItemResult::Removed
                    | ItemResult::Trashed
            )
        });
        // Each a photo whose file is at another path now.
        let moved = ids(|r| {
            matches!(
                r,
                ItemResult::Moved { .. }
                    | ItemResult::Renamed { .. }
                    | ItemResult::FolderRenamed
                    | ItemResult::FolderMoved
            )
        });
        let created = outcome
            .items
            .iter()
            .any(|i| matches!(i.result, ItemResult::Created { .. }));
        self.forget_removed_photos(&removed);
        if created && let Some(library) = &mut self.library {
            library.unfold_new_folder();
        }
        if !removed.is_empty() || !moved.is_empty() || created || folder_changed {
            self.reread_after_files(&removed, &moved);
        }
    }

    /// Forgets photos removed from the catalog, whose ids new photos may
    /// be given: their previews, undo steps and selection, the reference,
    /// and the open photo, which nothing may save into now.
    fn forget_removed_photos(&mut self, removed: &[PhotoId]) {
        for &id in removed {
            self.forget_preview_intent(id);
            self.undo_log.forget_photo(id);
        }
        if self.reference.photo.is_some_and(|id| removed.contains(&id)) {
            self.clear_reference();
        }
        if self
            .document
            .catalog_photo
            .is_some_and(|id| removed.contains(&id))
        {
            self.close_removed_document();
        }
    }

    /// Reads the catalog again after photos were `removed` or `moved`
    /// (their cached thumbnails are dropped), moves preview requests with
    /// moved photos, and has the open photo follow its file.
    fn reread_after_files(&mut self, removed: &[PhotoId], moved: &[PhotoId]) {
        let Some(library) = &mut self.library else {
            return;
        };
        if let Err(e) = library.reread_after(removed, moved) {
            self.messages.fail(format!(
                "Done, but the catalog could not be read again: {e:#}"
            ));
            return;
        }
        // Each moved photo, its copies included, at its file now.
        let files: Vec<(PhotoId, std::path::PathBuf)> = library
            .session
            .photos()
            .iter()
            .filter(|p| moved.contains(&p.id) || p.master.is_some_and(|m| moved.contains(&m)))
            .map(|p| (p.id, p.path.clone()))
            .collect();
        let catalog = library.session.catalog().location().clone();
        // The open photo's file is where the catalog says now: its edit
        // saves there.
        let open = self
            .document
            .catalog_photo
            .and_then(|id| library.photo(id))
            .map(|p| p.path.clone())
            .filter(|path| self.document.path.as_ref() != Some(path));
        self.move_preview_intents(&catalog, &files);
        if let Some(path) = open {
            // A load that may still read the old path (under way, or the
            // full-size decode after the half-size one shown) or failed
            // there, leaving no full-size image, is dropped, and the photo
            // opened again where it is now. Its edit was saved before the
            // move, so nothing is lost.
            let unfinished =
                self.document.loading() || self.document.full().is_none_or(|image| image.fast);
            if unfinished && let Some(id) = self.document.catalog_photo {
                self.document.invalidate_load();
                self.file_ops.reopen = Some((id, path.clone()));
            }
            self.document.relink(path);
        }
    }

    /// The top bar's part while an operation runs: what it does, and Stop.
    pub(in crate::app) fn file_op_progress(&mut self, ui: &mut egui::Ui) {
        let ui_language = crate::app::ui::i18n::language(ui.ctx());

        if let Some((text, stoppable)) = self.import_progress() {
            let palette = crate::app::ui::theme::palette(ui.ctx());
            ui.label(
                egui::RichText::new(text)
                    .size(text::LABEL)
                    .color(palette.tone(Tone::SOFT)),
            );
            if stoppable
                && ui
                    .small_button(crate::app::ui::i18n::tr(ui.ctx(), "Stop"))
                    .on_hover_text(ui_language.text("Stop after the photo under way"))
                    .clicked()
            {
                self.file_ops.stop();
            }
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(250));
            return;
        }
        let text = match &mut self.file_ops.state {
            State::Recovering { .. } | State::Resolving { .. } => {
                "Checking unfinished file operations…".to_string()
            }
            State::Running {
                batch,
                photos,
                cancel,
                verb,
                progress,
                ..
            } => {
                if cancel.load(Ordering::Relaxed) {
                    verb.stopping().to_string()
                } else {
                    // How far it is, read from the journal now and then.
                    let due = progress
                        .read
                        .is_none_or(|at| at.elapsed() >= Duration::from_millis(250));
                    if due && let Some(library) = &self.library {
                        progress.read = Some(Instant::now());
                        if let Ok(outcome) = file_ops::outcome(library.session.catalog(), batch) {
                            progress.done = outcome
                                .items
                                .iter()
                                .filter(|i| i.result != ItemResult::Interrupted)
                                .count();
                        }
                    }
                    match verb {
                        Verb::Remove | Verb::Delete { .. } => format!(
                            "Removing {} from the catalog",
                            widgets::plural(photos.len(), "photo", "photos")
                        ),
                        Verb::Trash => {
                            let at = (progress.done + 1).min(progress.steps);
                            format!("Moving {at} of {} to the Trash…", progress.steps)
                        }
                        Verb::DeletePermanently => {
                            let at = (progress.done + 1).min(progress.steps);
                            format!("Deleting {at} of {}…", progress.steps)
                        }
                        Verb::Rename { .. } => {
                            let at = (progress.done + 1).min(progress.steps);
                            format!("Renaming {at} of {}…", progress.steps)
                        }
                        Verb::RenameFolder { .. } => "Renaming the folder…".to_string(),
                        Verb::MoveFolder { name, .. } => format!("Moving folder {name}…"),
                        Verb::TrashFolder { name, .. } => {
                            format!("Moving folder {name} to the Trash…")
                        }
                        Verb::Move { to } => {
                            let at = (progress.done + 1).min(progress.steps);
                            format!("Moving {at} of {} to {to}…", progress.steps)
                        }
                        Verb::Create { name, .. } if progress.done == 0 => {
                            format!("Making folder {name}…")
                        }
                        Verb::Create { name, .. } => format!(
                            "Moving {} of {} into {name}…",
                            progress.done,
                            progress.steps.saturating_sub(1)
                        ),
                    }
                }
            }
            _ => return,
        };
        let palette = crate::app::ui::theme::palette(ui.ctx());
        let stoppable = matches!(
            &self.file_ops.state,
            State::Running { cancel, .. } if !cancel.load(Ordering::Relaxed)
        );
        ui.label(
            egui::RichText::new(text)
                .size(text::LABEL)
                .color(palette.tone(Tone::SOFT)),
        );
        if stoppable
            && ui
                .small_button(crate::app::ui::i18n::tr(ui.ctx(), "Stop"))
                .on_hover_text(ui_language.text("Stop after the photo under way"))
                .clicked()
        {
            self.file_ops.stop();
        }
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(250));
    }

    /// Whether the Library still shows catalog `location`.
    fn showing_catalog(&self, location: &CatalogLocation) -> bool {
        self.library
            .as_ref()
            .is_some_and(|l| l.session.catalog().location() == location)
    }

    /// Lets the catalog go: what waited may write again, and the
    /// background reads go on.
    fn release_files(&mut self) {
        self.activity.finish_file_change();
        if let Some(library) = &mut self.library {
            library.resume_background_reads();
        }
        if let Some((id, path)) = self.file_ops.reopen.take()
            && self.document.catalog_photo == Some(id)
        {
            // What the operation did stays on the top bar.
            let line = self.messages.saved_line();
            self.load_raw(path, Some(id));
            self.messages.restore_line(line);
        }
    }
}

#[cfg(test)]
mod import_tests;
#[cfg(test)]
mod move_folder_tests;
#[cfg(test)]
mod move_tests;
#[cfg(test)]
mod rename_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod trash_folder_tests;
#[cfg(test)]
mod trash_tests;
