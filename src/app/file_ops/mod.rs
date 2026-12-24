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
//! confirmed in a dialog where Cancel has the focus (except for operations
//! already asked for, or Lightroom's direct Remove from Catalog and Move to
//! Trash when none of the files need Delete Permanently…), run on a worker with
//! its own connection, and what it did is read back from the journal: the
//! same after success, an error, a panic or a lost thread. The open photo
//! follows its file when it moved.
//!
//! The dialogs that come before a plan (Move to Folder…, New Folder
//! Inside…) and the one for what a crash left unfinished, recovered when a
//! catalog opens, are in `dialogs.rs`.
use crate::app::shell::messages::Level;
use crate::app::ui::design::{Tone, space, text};
use crate::app::{Editor, ui::widgets};
#[cfg(test)]
use crate::catalog::file_ops::Summary;
#[cfg(test)]
use crate::catalog::file_ops::TrashReceipt;
use crate::catalog::file_ops::{
    self, BatchId, FileOp, ItemResult, MergeCounts, Outcome, Plan, Trash, TrashError, Unfinished,
};
use crate::catalog::{CatalogLocation, PhotoId};
use eframe::egui;
use rawmakase_cancel::Cancel;
#[cfg(test)]
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub(in crate::app) use rawmakase_app::app::file_ops::types;
pub(in crate::app) use types::Pick as ImportPick;
pub(crate) use types::Planned;

mod dialogs;
use dialogs::{Choosing, Naming};
mod rename;
use rename::{Renaming, RenamingFolder};
mod folders;
use folders::ChoosingParent;
mod merge;
use merge::Merged;
mod import;
#[cfg(test)]
pub(in crate::app) use import::ImportMode;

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
        /// What it merged with the folder of its name there, once confirmed.
        merged: Merged,
    },
    /// Moves several folders, each by its root and logical path, into
    /// logical folder `to` of `to_root`, the folder named `into`; those
    /// the plan found can't go stay, each by name with why.
    MoveFolders {
        folders: Vec<(crate::catalog::RootId, String)>,
        to_root: crate::catalog::RootId,
        to: String,
        into: String,
        stays: Vec<(String, String)>,
        /// What they merged with folders of their names there, once
        /// confirmed.
        merged: Merged,
    },
    /// Moves folders, each by its root and logical path, out of their
    /// roots into folder `dir` beside the root folders of drive `drive`,
    /// each a root of its own; those the plan found can't go stay, each by
    /// name with why.
    MoveBeside {
        folders: Vec<(crate::catalog::RootId, String)>,
        dir: std::path::PathBuf,
        drive: String,
        stays: Vec<(String, String)>,
        /// What they merged with root folders of their names there, once
        /// confirmed.
        merged: Merged,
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
            Self::MoveFolders { .. } | Self::MoveBeside { .. } => {
                "Stopping: a folder being renamed finishes, one being copied to another drive is undone…"
            }
        }
    }

    /// What Stop's tip says it does while this runs, or, with `comparing`,
    /// while the files a merge clashes with are compared before the
    /// question.
    fn stop_tip(&self, comparing: bool) -> &'static str {
        if comparing {
            return "Stop comparing the files: nothing is moved";
        }
        match self {
            Self::Rename { .. } | Self::Move { .. } | Self::Create { .. } => {
                "Stop after the photos under way"
            }
            Self::Remove
            | Self::Delete { .. }
            | Self::Trash
            | Self::DeletePermanently
            | Self::MoveFolder { .. }
            | Self::TrashFolder { .. }
            | Self::RenameFolder { .. } => "Stop after the photo under way",
            Self::MoveFolders { .. } | Self::MoveBeside { .. } => {
                "Stop: the folders not begun stay where they are, a folder being renamed finishes, and one being copied to another drive is undone"
            }
        }
    }

    /// "nothing was removed", for a status line.
    fn nothing(&self) -> &'static str {
        match self {
            Self::Remove | Self::Delete { .. } => "nothing was removed",
            Self::Trash | Self::TrashFolder { .. } => "nothing was moved to the Trash",
            Self::DeletePermanently => "nothing was deleted",
            Self::Rename { .. } | Self::RenameFolder { .. } => "nothing was renamed",
            Self::MoveFolder { .. } | Self::MoveFolders { .. } | Self::MoveBeside { .. } => {
                "nothing was moved"
            }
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
            Self::MoveFolder { .. } | Self::MoveFolders { .. } | Self::MoveBeside { .. } => {
                "Nothing to move"
            }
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
            Self::MoveFolders { .. } => "Folders not moved",
            Self::MoveBeside { folders, .. } if folders.len() == 1 => "Folder not moved",
            Self::MoveBeside { .. } => "Folders not moved",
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
    /// Import Photos' thumbnails still read after it stopped them.
    stopped: import::Stopped,
    /// Tests stop a run before its worker looks, to see it obeys Stop.
    #[cfg(test)]
    stop_first: bool,
    /// Tests stop a plan before its worker looks, to see it obeys Stop.
    #[cfg(test)]
    stop_planning: bool,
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
    /// Called on an import's worker with how many photos it has decided, after
    /// each: a test holds the run there.
    #[cfg(test)]
    import_hold: Option<Arc<dyn Fn(usize) + Send + Sync>>,
    /// Called as a run begins to read a chunk of a file, within its time.
    #[cfg(test)]
    #[allow(clippy::type_complexity)]
    import_reading: Option<Arc<dyn Fn(&Path) + Send + Sync>>,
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
    /// Planned on a worker, for this catalog; `cancel` stops a plan that
    /// compares files (folders merged), and `hashing` says how far it is.
    Planning {
        catalog: CatalogLocation,
        verb: Verb,
        cancel: Arc<AtomicBool>,
        hashing: Arc<file_ops::Hashing>,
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
    /// `skipped` holds the refusal reasons of photos left out during
    /// planning, so direct runs still report what stayed behind.
    Running {
        batch: BatchId,
        catalog: CatalogLocation,
        photos: Vec<PhotoId>,
        skipped: Vec<String>,
        cancel: Arc<AtomicBool>,
        verb: Verb,
        progress: Progress,
    },
    /// Import Photos…, open. Holds nothing.
    Importing(Box<import::Importing>),
    /// Import Photos (Copy) running on a worker; holds the catalog.
    ImportRunning(Box<import::RunningImport>),
    /// Import Photos (Add) running on a worker; holds the catalog.
    AddImportRunning(Box<import::RunningAddImport>),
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
            stopped: Default::default(),
            #[cfg(test)]
            stop_first: false,
            #[cfg(test)]
            stop_planning: false,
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
            #[cfg(test)]
            import_hold: None,
            #[cfg(test)]
            import_reading: None,
        }
    }
}

impl FileOps {
    /// Asks a running operation to stop after the photo under way (the
    /// top bar's Stop, closing the window). What it did by then stands.
    pub(in crate::app) fn stop(&self) {
        match &self.state {
            State::Running { cancel, .. } | State::Planning { cancel, .. } => {
                cancel.store(true, Ordering::Relaxed);
            }
            State::ImportRunning(running) => running.stop(),
            State::AddImportRunning(running) => running.stop(),
            _ => {}
        }
    }
    /// Closes an open Import Photos dialog when switching to another catalog.
    pub(in crate::app) fn cancel_importing(&mut self) {
        if matches!(self.state, State::Importing(_)) {
            self.state = State::Idle;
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
            State::AddImportRunning(_) => "AddImportRunning".into(),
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
                let q = question(plan, trash.as_deref(), permanent.as_deref(), verb);
                Some((q.title, q.lines, q.actions.iter().map(|a| a.0).collect()))
            }
            _ => None,
        }
    }
    /// Chooses what merging folders does, as the open question's choices
    /// do.
    #[cfg(test)]
    pub(in crate::app) fn choose_merge(&mut self, choice: Option<file_ops::MergeChoice>) {
        if let State::Confirming { plan, .. } = &mut self.state {
            plan.choose(choice);
        }
    }
    /// The open question's choices for merging folders, each marked when
    /// chosen.
    #[cfg(test)]
    pub(in crate::app) fn merge_choices(&self) -> Vec<String> {
        match &self.state {
            State::Confirming { plan, .. } => merge::choices_offered(plan),
            _ => Vec::new(),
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
            } => question(plan, trash.as_deref(), permanent.as_deref(), verb).warning,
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
        let skipped = if matches!(verb, Verb::Remove | Verb::Trash) {
            plan.skipped()
                .iter()
                .map(|s| s.reason.to_string())
                .collect()
        } else {
            Vec::new()
        };
        self.state = State::Running {
            batch: batch.clone(),
            catalog,
            photos: plan.photos(),
            skipped,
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
fn names_line(names: &[String]) -> String {
    let shown: Vec<&str> = names.iter().take(8).map(String::as_str).collect();
    let more = names.len().saturating_sub(shown.len());
    if more > 0 {
        format!("{} and {more} more", shown.join(", "))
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
fn question(plan: &Plan, trash: Option<&Plan>, permanent: Option<&Plan>, verb: &Verb) -> Question {
    let mut q = delete_or(plan, trash, permanent, verb);
    if let (Some(p), Verb::Delete { .. } | Verb::Trash) = (permanent, verb) {
        let n = p.summary().files;
        q.lines.push(format!(
            "Delete Permanently… deletes the {} on a drive with no Trash for good, once you confirm.",
            match n {
                1 => "file of the 1 photo".to_string(),
                n => format!("files of the {n} photos"),
            }
        ));
        // Never the primary action.
        let at = q.actions.len().saturating_sub(1);
        q.actions
            .insert(at, ("Delete Permanently…", Choice::Permanent));
    }
    q
}

/// [`question`] before Delete Permanently… is offered.
fn delete_or(plan: &Plan, trash: Option<&Plan>, permanent: Option<&Plan>, verb: &Verb) -> Question {
    let (title, lines, actions) = match (verb, trash) {
        (Verb::Delete { rejected }, Some(trash)) => {
            let (s, t) = (plan.summary(), trash.summary());
            let mut lines = Vec::new();
            if s.names.len() > 1 {
                lines.push(names_line(&s.names));
            }
            lines.push(trash_line(t));
            // What Remove takes and Move to Trash leaves: files that can't go.
            let only_removed: Vec<&file_ops::Skipped> = trash
                .skipped()
                .iter()
                .filter(|k| plan.skipped().iter().all(|r| r.photo != k.photo))
                .collect();
            if let Some(first) = only_removed.first() {
                let n = only_removed.len();
                lines.push(format!(
                    "{} can only be removed from the catalog; Move to Trash leaves {}: {}",
                    widgets::plural(n, "photo", "photos"),
                    if n == 1 { "it" } else { "them" },
                    first.reason
                ));
            }
            // Either way, these go with the photos removed.
            copies_line(&mut lines, s);
            edits_line(&mut lines, s);
            shared_line(&mut lines, t);
            if t.other_computers {
                lines.push(OTHER_COMPUTERS_TRASH.into());
            }
            if let Some(first) = plan.skipped().first() {
                let n = plan.skipped().len();
                lines.push(format!(
                    "{} {}: {}",
                    widgets::plural(n, "photo is", "photos are"),
                    if n == 1 {
                        "left as it is"
                    } else {
                        "left as they are"
                    },
                    first.reason
                ));
            }
            let title = match s.names.as_slice() {
                [one] if !rejected => {
                    format!("Move “{one}” to the Trash, or just remove it from the catalog?")
                }
                names => format!(
                    "Move the {} {} to the Trash, or just remove {} from the catalog?",
                    names.len(),
                    match (rejected, names.len()) {
                        (true, 1) => "rejected photo",
                        (true, _) => "rejected photos",
                        (false, 1) => "selected photo",
                        (false, _) => "selected photos",
                    },
                    if names.len() == 1 { "it" } else { "them" }
                ),
            };
            (
                title,
                lines,
                vec![
                    ("Remove from Catalog", Choice::Plan),
                    ("Move to Trash", Choice::Trash),
                ],
            )
        }
        // None of the files can go to the Trash, and some can only be
        // deleted permanently.
        (Verb::Delete { rejected }, None) if permanent.is_some() => {
            let (_, lines, action) = question_of(plan, &Verb::Remove);
            let s = plan.summary();
            let title = match s.names.as_slice() {
                [one] if !rejected => {
                    format!("Remove “{one}” from the catalog, or delete it permanently?")
                }
                names => format!(
                    "Remove the {} {} from the catalog, or delete {} permanently?",
                    names.len(),
                    match (rejected, names.len()) {
                        (true, 1) => "rejected photo",
                        (true, _) => "rejected photos",
                        (false, 1) => "selected photo",
                        (false, _) => "selected photos",
                    },
                    if names.len() == 1 { "it" } else { "them" }
                ),
            };
            (title, lines, vec![(action, Choice::Plan)])
        }
        (Verb::Delete { .. }, None) => {
            let (title, lines, action) = question_of(plan, &Verb::Remove);
            (title, lines, vec![(action, Choice::Plan)])
        }
        _ => {
            let (title, lines, action) = question_of(plan, verb);
            (title, lines, vec![(action, Choice::Plan)])
        }
    };
    Question {
        title,
        warning: (*verb == Verb::DeletePermanently).then_some(PERMANENT_WARNING),
        lines,
        actions,
    }
}

/// `files` files, and `companions` sidecar files when there are any.
fn files_and_sidecars(files: usize, companions: usize) -> String {
    if companions > 0 {
        format!(
            "{} (and {})",
            widgets::plural(files, "file", "files"),
            widgets::plural(companions, "sidecar file", "sidecar files")
        )
    } else {
        widgets::plural(files, "file", "files")
    }
}

/// What a move does on disk: copied to another drive, with the rest (on
/// the destination's drive already) moved by renaming.
fn move_lines(s: &file_ops::Summary) -> Vec<String> {
    let mut lines = Vec::new();
    let (mut files, mut companions) = (s.files, s.companions);
    if let Some(across) = &s.across {
        lines.push(across_line(across));
        files = files.saturating_sub(across.files);
        companions = companions.saturating_sub(across.companions);
    }
    if files > 0 || s.across.is_none() {
        lines.push(format!(
            "{} will be moved on disk.",
            files_and_sidecars(files, companions)
        ));
    }
    lines
}

/// What a move to another drive does: copies the files there, checks
/// them, then puts their originals in the Trash; those on a network share,
/// which has no Trash, stay there.
fn across_line(across: &file_ops::Across) -> String {
    let (files, companions) = (across.files, across.companions);
    let what = files_and_sidecars(files, companions);
    let drive = crate::platform::volume::name_of_mount(&across.volume);
    let (copied, free) = (size(across.bytes), size(across.available));
    if across.originals_stay > 0 && across.originals_stay >= files {
        let stay = match files + companions {
            1 => "Its original stays",
            _ => "Their originals stay",
        };
        return format!(
            "{what} will be copied to “{drive}” ({copied} of {free} free) and checked. {stay} on the network share: it has no Trash."
        );
    }
    let mut line = format!(
        "{what} will be copied to “{drive}” ({copied} of {free} free), checked, and then {} put in the Trash.",
        if files + companions == 1 {
            "its original"
        } else {
            "their originals"
        }
    );
    match across.originals_stay {
        0 => {}
        1 => line.push_str(" The original of 1 file stays on its network share: it has no Trash."),
        n => line.push_str(&format!(
            " The originals of {n} files stay on their network share: it has no Trash."
        )),
    }
    line
}

/// What moving a folder to another drive does: copies all of it there,
/// checks it, then puts the folder in the Trash; one on a network share,
/// which has no Trash, stays there.
fn folder_across_line(across: &file_ops::Across) -> String {
    let drive = crate::platform::volume::name_of_mount(&across.volume);
    let stays = across.originals_stay > 0;
    let then = match stays {
        true => ". The folder stays on the network share: it has no Trash.",
        false => ", and then the folder put in the Trash.",
    };
    if across.files == 0 {
        return format!("Its folders will be made on “{drive}”{then}");
    }
    let checked = match stays {
        true => " and checked",
        false => ", checked",
    };
    format!(
        "Its {} will be copied to “{}” ({} of {} free){checked}{then}",
        widgets::plural(across.files, "file", "files"),
        drive,
        size(across.bytes),
        size(across.available),
    )
}

/// What several folders' question says of those of the `total` moved
/// that are copied to another drive, `copied` of them: how many, their
/// files and the room they take there, and what then becomes of the
/// originals; those on a network share stay there, as it has no Trash.
fn folders_across_line(total: usize, copied: usize, across: &file_ops::Across) -> String {
    let drive = crate::platform::volume::name_of_mount(&across.volume);
    let who = match (copied, total) {
        (1, 1) => "The folder is".to_string(),
        (2, 2) => "Both folders are".to_string(),
        (c, t) if c == t => format!("All {t} folders are"),
        (1, t) => format!("1 of the {t} folders is"),
        (c, t) => format!("{c} of the {t} folders are"),
    };
    let stay = across.originals_stay;
    let then = match (stay, copied) {
        (0, 1) => ", and then the original put in the Trash.".to_string(),
        (0, _) => ", and then the originals put in the Trash.".to_string(),
        (1, 1) => ". The original stays on the network share: it has no Trash.".to_string(),
        (s, c) if s == c => ". The originals stay on the network share: it has no Trash.".to_string(),
        (1, _) => ", and then the originals put in the Trash, but for 1 on a network share, which has no Trash: it stays there.".to_string(),
        (s, _) => format!(", and then the originals put in the Trash, but for {s} on a network share, which has no Trash: they stay there."),
    };
    if across.files == 0 {
        return format!("{who} made on “{drive}”{then}");
    }
    let checked = if stay == copied {
        " and checked"
    } else {
        ", checked"
    };
    format!(
        "{who} copied to “{drive}” with {} ({} of {} free){checked}{then}",
        widgets::plural(across.files, "file", "files"),
        size(across.bytes),
        size(across.available),
    )
}

/// How many folders `plan` merges as chosen: none when they are left where
/// they are.
fn merging(plan: &Plan) -> usize {
    match plan.merging() {
        Some(_) => plan.summary().merges.len(),
        None => 0,
    }
}

/// What a question that only merges folders says of what merging copies to
/// another drive: its files and the room they take there, and what then
/// becomes of the originals (a merged folder itself goes to the Trash only
/// when nothing is left in it, which the choices say); those on a network
/// share stay there, as it has no Trash.
fn merges_across_line(across: &file_ops::Across) -> String {
    let drive = crate::platform::volume::name_of_mount(&across.volume);
    let then = match across.originals_stay {
        0 => ", and then puts the originals in the Trash.",
        _ => {
            ", and then puts the originals in the Trash, but for those on a network share, which has no Trash: they stay there."
        }
    };
    if across.files == 0 {
        return format!("Merging makes the folders it moves on “{drive}”{then}");
    }
    format!(
        "Merging copies {} to “{drive}” ({} of {} free), checks them{then}",
        widgets::plural(across.files, "file", "files"),
        size(across.bytes),
        size(across.available),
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
fn question_of(plan: &Plan, verb: &Verb) -> (String, Vec<String>, &'static str) {
    let s = plan.summary();
    let mut lines = Vec::new();
    if s.names.len() > 1 {
        lines.push(names_line(&s.names));
    }
    let left = |lines: &mut Vec<String>, stay: (&str, &str)| {
        if !plan.skipped().is_empty() {
            let n = plan.skipped().len();
            lines.push(format!(
                "{} {}: {}",
                widgets::plural(n, "photo is", "photos are"),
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
            lines.push("Remove from Catalog leaves the files on disk.".into());
            if s.copies > 0 {
                lines.push(format!(
                    "{} removed with {}.",
                    widgets::plural(s.copies, "virtual copy is", "virtual copies are"),
                    if s.copies == 1 {
                        "its photo"
                    } else {
                        "their photos"
                    }
                ));
            }
            if s.edited > 0 {
                lines.push(format!(
                    "{} edits in RAWmakase; they are removed too. Adding the file again doesn't bring them back.",
                    widgets::plural(s.edited, "photo has", "photos have")
                ));
            }
            left(&mut lines, ("left as it is", "left as they are"));
            let title = match s.names.as_slice() {
                [one] if s.photos == 1 => format!("Remove “{one}” from the catalog?"),
                _ => format!(
                    "Remove {} from the catalog?",
                    widgets::plural(s.photos, "photo", "photos")
                ),
            };
            (title, "Remove from Catalog")
        }
        Verb::Trash => {
            lines.push(trash_line(s));
            copies_line(&mut lines, s);
            edits_line(&mut lines, s);
            shared_line(&mut lines, s);
            if s.other_computers {
                lines.push(OTHER_COMPUTERS_TRASH.into());
            }
            left(&mut lines, ("left as it is", "left as they are"));
            let title = match s.names.as_slice() {
                [one] => format!("Move “{one}” to the Trash?"),
                names => format!(
                    "Move {} to the Trash?",
                    widgets::plural(names.len(), "photo", "photos")
                ),
            };
            (title, "Move to Trash")
        }
        Verb::DeletePermanently => {
            lines.push(format!(
                "{} will be deleted from disk.",
                files_and_sidecars(s.files, s.companions)
            ));
            if s.copies > 0 {
                lines.push(format!(
                    "{} removed with {}.",
                    widgets::plural(s.copies, "virtual copy is", "virtual copies are"),
                    if s.copies == 1 {
                        "its photo"
                    } else {
                        "their photos"
                    }
                ));
            }
            if s.edited > 0 {
                lines.push(format!(
                    "{} edits in RAWmakase; they are deleted too.",
                    widgets::plural(s.edited, "photo has", "photos have")
                ));
            }
            shared_line(&mut lines, s);
            if s.other_computers {
                lines.push("Other computers using this catalog lose these photos too.".into());
            }
            left(&mut lines, ("left as it is", "left as they are"));
            let title = match s.names.as_slice() {
                [one] => format!("Delete “{one}” permanently?"),
                names => format!(
                    "Delete {} permanently?",
                    widgets::plural(names.len(), "photo", "photos")
                ),
            };
            (title, "Delete Permanently")
        }
        Verb::TrashFolder { name, .. } => {
            let tree = s.tree.clone().unwrap_or_default();
            lines.extend(trash_folder_lines(s, &tree));
            (trash_folder_title(name, &tree), "Move to Trash")
        }
        Verb::MoveFolder { name, into, .. } if merge::only_merges(plan) => {
            lines.extend(merge::lines(plan, into));
            if let Some(across) = &s.across {
                lines.push(merges_across_line(across));
            }
            (
                format!("Merge folder “{name}” into the one in “{into}”?"),
                "Merge",
            )
        }
        Verb::MoveFolder {
            name, into, joins, ..
        } => {
            lines.push(format!(
                "The folder moves on disk with the {} and the folders in it.",
                widgets::plural(s.photos, "photo", "photos")
            ));
            if let Some(joins) = joins {
                lines.push(format!(
                    "“{name}” is no longer a root folder: it becomes a folder of “{joins}”."
                ));
            }
            if let Some(across) = &s.across {
                lines.push(folder_across_line(across));
            }
            if s.other_computers {
                lines.push(
                    "Other computers using this catalog find these photos missing until the folder moves there too."
                        .into(),
                );
            }
            (format!("Move folder “{name}” into “{into}”?"), "Move")
        }
        Verb::MoveBeside { dir, drive, .. } => beside_question(plan, &mut lines, dir, drive),
        Verb::MoveFolders { into, .. } if merge::only_merges(plan) => {
            lines.extend(stays_lines(&s.stays));
            lines.extend(merge::lines(plan, into));
            if let Some(across) = &s.across {
                lines.push(merges_across_line(across));
            }
            let title = match s.merges.as_slice() {
                [one] => format!("Merge folder “{}” into the one in “{into}”?", one.folder),
                several => format!(
                    "Merge {} into the ones in “{into}”?",
                    widgets::plural(several.len(), "folder", "folders")
                ),
            };
            (title, "Merge")
        }
        Verb::MoveFolders { into, .. } => {
            lines.push(format!(
                "The folders move on disk with the {} and the folders in them.",
                widgets::plural(s.photos, "photo", "photos")
            ));
            lines.push(names_line(&s.folders));
            lines.extend(stays_lines(&s.stays));
            lines.extend(merge::lines(plan, into));
            if let Some(across) = &s.across {
                lines.push(folders_across_line(
                    s.folders.len() + merging(plan),
                    s.folders_across,
                    across,
                ));
            }
            if s.other_computers {
                lines.push(
                    "Other computers using this catalog find these photos missing until the folders move there too."
                        .into(),
                );
            }
            (
                format!(
                    "Move {} into “{into}”?",
                    widgets::plural(s.folders.len() + merging(plan), "folder", "folders")
                ),
                "Move",
            )
        }
        // Their dialogs ask; this is what they planned.
        Verb::Rename { .. } | Verb::RenameFolder { .. } => {
            for (old, new) in s.renames.iter().take(8) {
                lines.push(format!("{old} → {new}"));
            }
            left(&mut lines, ("left as it is", "left as they are"));
            (
                format!(
                    "Rename {}?",
                    widgets::plural(s.renames.len(), "photo", "photos")
                ),
                "Rename",
            )
        }
        Verb::Move { .. } | Verb::Create { .. } => {
            lines.extend(move_lines(s));
            if s.copies > 0 {
                lines.push(format!(
                    "{} with {}.",
                    widgets::plural(s.copies, "virtual copy goes", "virtual copies go"),
                    if s.copies == 1 {
                        "its photo"
                    } else {
                        "their photos"
                    }
                ));
            }
            shared_line(&mut lines, s);
            if s.other_computers {
                lines.push(
                    "Other computers using this catalog find these photos missing until the files move there too."
                        .into(),
                );
            }
            left(
                &mut lines,
                ("staying where it is", "staying where they are"),
            );
            let photos = match s.names.as_slice() {
                [one] => format!("“{one}”"),
                _ => widgets::plural(s.files, "photo", "photos"),
            };
            match verb {
                Verb::Create { name, parent, .. } => (
                    format!("Make folder “{name}” in “{parent}” and move {photos} into it?"),
                    "Make Folder and Move",
                ),
                Verb::Move { to } => (format!("Move {photos} to “{to}”?"), "Move"),
                Verb::Remove
                | Verb::Delete { .. }
                | Verb::Trash
                | Verb::DeletePermanently
                | Verb::Rename { .. }
                | Verb::RenameFolder { .. }
                | Verb::MoveFolder { .. }
                | Verb::MoveFolders { .. }
                | Verb::MoveBeside { .. }
                | Verb::TrashFolder { .. } => unreachable!(),
            }
        }
    };
    (title, lines, action)
}

/// The question for folders moved onto drive `drive`'s row, into `dir`
/// beside its root folders: each becomes a root folder there. Its title and
/// action; its lines go into `lines`.
fn beside_question(
    plan: &Plan,
    lines: &mut Vec<String>,
    dir: &std::path::Path,
    drive: &str,
) -> (String, &'static str) {
    let s = plan.summary();
    if merge::only_merges(plan) {
        lines.extend(stays_lines(&s.stays));
        lines.extend(merge::lines(plan, drive));
        if let Some(across) = &s.across {
            lines.push(merges_across_line(across));
        }
        lines.extend(becoming_roots(plan));
        // A folder there the catalog has no root for isn't a root folder yet,
        // so the title doesn't call it one.
        let roots = s
            .merges
            .iter()
            .all(|m| matches!(m.with, file_ops::MergeWith::Folder(..)));
        let title = match (s.merges.as_slice(), roots) {
            ([one], true) => format!(
                "Merge folder “{}” into the root folder of its name?",
                one.folder
            ),
            ([one], false) => format!("Merge folder “{}” into the folder of its name?", one.folder),
            (several, true) => format!(
                "Merge {} into the root folders of their names?",
                widgets::plural(several.len(), "folder", "folders")
            ),
            (several, false) => format!(
                "Merge {} into the folders of their names?",
                widgets::plural(several.len(), "folder", "folders")
            ),
        };
        return (title, "Merge");
    }
    let photos = widgets::plural(s.photos, "photo", "photos");
    match s.folders.as_slice() {
        [one] => lines.push(format!(
            "It leaves its root folder and becomes a root folder of its own at {}, with its {photos} and the folders in it.",
            shown(&dir.join(one))
        )),
        several => {
            lines.push(format!(
                "They leave their root folders and each becomes a root folder of its own in {}, with the {photos} and the folders in them.",
                shown(dir)
            ));
            lines.push(names_line(several));
        }
    }
    lines.extend(stays_lines(&s.stays));
    lines.extend(merge::lines(plan, drive));
    lines.extend(becoming_roots(plan));
    if let Some(across) = &s.across {
        lines.push(folders_across_line(
            s.folders.len() + merging(plan),
            s.folders_across,
            across,
        ));
    }
    if s.other_computers {
        lines.push(
            "Other computers using this catalog find them there if they located the root folder they leave; otherwise they locate them once the folders are there too."
                .into(),
        );
    }
    let title = match (s.folders.as_slice(), merging(plan)) {
        ([one], 0) => format!("Move folder “{one}” to “{drive}”?"),
        (folders, merging) => format!(
            "Move {} to “{drive}”?",
            widgets::plural(folders.len() + merging, "folder", "folders")
        ),
    };
    (title, "Move")
}

/// `path` as the question shows it. A shot (`crate::app::ui::shots`) may
/// show its temporary folder as the drive it stands for (`SHOWN_AS`);
/// nothing else changes it.
fn shown(path: &std::path::Path) -> String {
    #[cfg(test)]
    if let Some(as_shown) = SHOWN_AS.with(|s| {
        let (real, as_shown) = s.borrow().clone()?;
        let rest = path.strip_prefix(real).ok()?;
        Some(match rest.as_os_str().is_empty() {
            true => as_shown,
            false => as_shown.join(rest),
        })
    }) {
        return as_shown.display().to_string();
    }
    path.display().to_string()
}

#[cfg(test)]
thread_local! {
    /// A folder a shot shows as another: its temporary folder, as the drive
    /// it stands for.
    pub(super) static SHOWN_AS: std::cell::RefCell<Option<(std::path::PathBuf, std::path::PathBuf)>> =
        const { std::cell::RefCell::new(None) };
}

/// What the question to move folders beside the roots says of the folders
/// they merge with that the catalog has no root for: each becomes one, and
/// what is in it already stays out of the catalog.
fn becoming_roots(plan: &Plan) -> Option<String> {
    let new: Vec<String> = plan
        .summary()
        .merges
        .iter()
        .filter(|m| matches!(m.with, file_ops::MergeWith::NewRoot(_)))
        .map(|m| m.folder.clone())
        .collect();
    match new.as_slice() {
        [] => None,
        [one] => Some(format!(
            "“{one}” there isn't in the catalog yet: it becomes a root folder, and the files already in it stay as they are, not added to the catalog."
        )),
        several => Some(format!(
            "{} there aren't in the catalog yet: each becomes a root folder, and the files already in them stay as they are, not added to the catalog.",
            names_line(several)
        )),
    }
}

/// "Move folder “trip” and its 3 folders, 120 photos and 14 other files
/// to the Trash?", each part left out when there is none.
fn trash_folder_title(name: &str, t: &file_ops::TreeCounts) -> String {
    let parts: Vec<String> = [
        (t.folders, "folder", "folders"),
        (t.photos, "photo", "photos"),
        (t.other_files, "other file", "other files"),
    ]
    .into_iter()
    .filter(|(n, ..)| *n > 0)
    .map(|(n, one, many)| widgets::plural(n, one, many))
    .collect();
    match parts.as_slice() {
        [] => format!("Move empty folder “{name}” to the Trash?"),
        [one] => format!("Move folder “{name}” and its {one} to the Trash?"),
        [rest @ .., last] => format!(
            "Move folder “{name}” and its {} and {last} to the Trash?",
            rest.join(", ")
        ),
    }
}

/// What a folder's question says below its title: its other files by name,
/// the virtual copies and edits that go, and what the catalog has in it
/// that isn't on disk.
fn trash_folder_lines(s: &file_ops::Summary, t: &file_ops::TreeCounts) -> Vec<String> {
    let mut lines = Vec::new();
    if t.other_files > 0 {
        let more = t.other_files - t.other_names.len();
        let names = t.other_names.join(", ");
        lines.push(match more {
            0 => format!("Other files: {names}."),
            n => format!("Other files: {names} and {n} more."),
        });
    }
    // Copies of photos elsewhere are said apart.
    let own = file_ops::Summary {
        copies: s.copies.saturating_sub(t.stray_copies),
        ..s.clone()
    };
    copies_line(&mut lines, &own);
    if t.stray_copies > 0 {
        lines.push(format!(
            "{} in it, of {} elsewhere, {} removed too.",
            widgets::plural(t.stray_copies, "virtual copy", "virtual copies"),
            if t.stray_copies == 1 {
                "a photo"
            } else {
                "photos"
            },
            if t.stray_copies == 1 { "is" } else { "are" }
        ));
    }
    edits_line(&mut lines, s);
    if t.missing_photos > 0 {
        lines.push(format!(
            "{} in the catalog whose {} missing {} removed from the catalog too.",
            widgets::plural(t.missing_photos, "photo", "photos"),
            if t.missing_photos == 1 {
                "file is"
            } else {
                "files are"
            },
            if t.missing_photos == 1 { "is" } else { "are" }
        ));
    }
    if t.missing_folders > 0 {
        lines.push(format!(
            "{} in the catalog that {} missing on disk {} removed from the catalog too.",
            widgets::plural(t.missing_folders, "folder", "folders"),
            if t.missing_folders == 1 { "is" } else { "are" },
            if t.missing_folders == 1 { "is" } else { "are" }
        ));
    }
    if s.other_computers {
        lines.push(OTHER_COMPUTERS_TRASH.into());
    }
    lines
}

/// "2 files (and 1 sidecar file) go to the Trash."
fn trash_line(s: &file_ops::Summary) -> String {
    let files = match (s.files, s.companions) {
        (n, 0) => widgets::plural(n, "file", "files"),
        (n, c) => format!(
            "{} (and {})",
            widgets::plural(n, "file", "files"),
            widgets::plural(c, "sidecar file", "sidecar files")
        ),
    };
    format!(
        "{files} {} to the Trash.",
        if s.files == 1 { "goes" } else { "go" }
    )
}

/// "1 virtual copy is removed with its photo."
fn copies_line(lines: &mut Vec<String>, s: &file_ops::Summary) {
    if s.copies > 0 {
        lines.push(format!(
            "{} removed with {}.",
            widgets::plural(s.copies, "virtual copy is", "virtual copies are"),
            if s.copies == 1 {
                "its photo"
            } else {
                "their photos"
            }
        ));
    }
}

/// That edits made in RAWmakase go with photos removed, and don't come
/// back with a file put back from the Trash.
fn edits_line(lines: &mut Vec<String>, s: &file_ops::Summary) {
    match s.edited {
        0 => {}
        1 => lines.push("1 photo has edits in RAWmakase; they are removed with it. Putting the file back from the Trash brings back the file, not its edits.".into()),
        n => lines.push(format!(
            "{n} photos have edits in RAWmakase; they are removed with them. Putting the files back from the Trash brings back the files, not their edits."
        )),
    }
}

/// What other computers sharing the catalog see of photos trashed here.
const OTHER_COMPUTERS_TRASH: &str =
    "Other computers using this catalog lose these photos too; their copies of the files stay.";

/// "1 sidecar file stays where it is: other files read it too."
fn shared_line(lines: &mut Vec<String>, s: &file_ops::Summary) {
    let n = s.shared_companions.len();
    if n > 0 {
        lines.push(format!(
            "{} where {}: other files read {} too.",
            widgets::plural(n, "sidecar file stays", "sidecar files stay"),
            if n == 1 { "it is" } else { "they are" },
            if n == 1 { "it" } else { "them" }
        ));
    }
}

/// How a finished operation is reported: stopped or left unfinished is a
/// failure, items it left as they were (or skipped when planning) a warning.
fn outcome_level(outcome: &Outcome, skipped: &[String]) -> Level {
    let unfinished =
        |r: &ItemResult| matches!(r, ItemResult::NeedsRecovery(_) | ItemResult::Interrupted);
    let left = |r: &ItemResult| matches!(r, ItemResult::Unchanged(_) | ItemResult::Kept);
    if outcome.stopped.is_some() || outcome.items.iter().any(|i| unfinished(&i.result)) {
        Level::Failure
    } else if !skipped.is_empty() || outcome.items.iter().any(|i| left(&i.result)) {
        Level::Warning
    } else {
        Level::Done
    }
}

/// The top bar after a run: "Removed 3 photos from the catalog", with
/// what was left and why.
fn summary_of(outcome: &Outcome, verb: &Verb, skipped: &[String]) -> String {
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
        Verb::MoveFolder { into, merged, .. } if merged.choice.is_some() => {
            merge::outcome_text(outcome, verb, merged, into)
        }
        Verb::MoveFolder { name, .. } if !folder_moved => format!("Folder {name} not moved"),
        Verb::MoveFolder { name, into, .. } => format!("Moved folder {name} into {into}"),
        Verb::MoveBeside {
            folders,
            drive,
            stays,
            merged,
            ..
        } if folders.len() == 1 && merged.choice.is_none() => {
            let name = folders[0].1.rsplit('/').next().unwrap_or_default();
            match outcome
                .items
                .iter()
                .find(|i| i.folder.as_ref() == Some(&folders[0]))
            {
                Some(i) if i.result == ItemResult::FolderMoved => {
                    format!("Moved folder {name} to {drive}: it is a root folder now")
                }
                found => {
                    let why = match found.map(|i| &i.result) {
                        Some(ItemResult::Unchanged(why)) => why.clone(),
                        Some(ItemResult::NeedsRecovery(why)) => Some(why.clone()),
                        Some(ItemResult::Kept) => Some("kept as it is".into()),
                        Some(_) => Some("interrupted".into()),
                        None => None,
                    };
                    let mut text = format!("Folder {name} not moved");
                    for why in why.iter().chain(stays.iter().map(|(_, why)| why)) {
                        text.push_str(&format!(": {why}"));
                    }
                    text
                }
            }
        }
        Verb::MoveFolders {
            folders,
            into,
            stays,
            merged,
            ..
        }
        | Verb::MoveBeside {
            folders,
            drive: into,
            stays,
            merged,
            ..
        } => {
            let merging = merge::outcome_text(outcome, verb, merged, into);
            let whither = match verb {
                Verb::MoveBeside { .. } => format!("to {into}"),
                _ => format!("into {into}"),
            };
            // With nothing left to move but folders that stay, the merge
            // and those folders are said alone.
            let moving = match merged.choice {
                Some(_) => folders.len() - merged.counts.len(),
                None => folders.len(),
            };
            match (moving.saturating_sub(stays.len()), merging.is_empty()) {
                (0, false) => {
                    let mut text = merging;
                    for (folder, why) in stays {
                        text.push_str(&format!(" · {folder} stayed: {why}"));
                    }
                    text
                }
                (_, true) => folders_moved(outcome, folders, &whither, stays, merged),
                (_, false) => format!(
                    "{} · {merging}",
                    folders_moved(outcome, folders, &whither, stays, merged)
                ),
            }
        }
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
    let mut left: Vec<String> = outcome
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
    left.extend(skipped.iter().cloned());
    // Several folders' summary, a folder moved onto a drive's and a merge's
    // name what was left of them themselves.
    let said = match verb {
        Verb::MoveFolders { .. } | Verb::MoveBeside { .. } => true,
        Verb::MoveFolder { merged, .. } => merged.choice.is_some(),
        _ => false,
    };
    if !left.is_empty() && !said {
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

/// The catalog folders of `folders` at or below logical path `from` of
/// `root`.
fn in_subtree<'f>(
    folders: &'f [crate::catalog::Folder],
    root: crate::catalog::RootId,
    from: &'f str,
) -> impl Iterator<Item = &'f crate::catalog::Folder> {
    folders.iter().filter(move |f| {
        f.root == root
            && f.relative
                .strip_prefix(from)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })
}

/// What the top bar says while `verb` runs: `done` of its `steps` done,
/// of `photos` photos.
fn running_line(verb: &Verb, done: usize, steps: usize, photos: usize) -> String {
    match verb {
        Verb::Remove | Verb::Delete { .. } => format!(
            "Removing {} from the catalog",
            widgets::plural(photos, "photo", "photos")
        ),
        Verb::Trash => {
            let at = (done + 1).min(steps);
            format!("Moving {at} of {} to the Trash…", steps)
        }
        Verb::DeletePermanently => {
            let at = (done + 1).min(steps);
            format!("Deleting {at} of {}…", steps)
        }
        Verb::Rename { .. } => {
            let at = (done + 1).min(steps);
            format!("Renaming {at} of {}…", steps)
        }
        Verb::RenameFolder { .. } => "Renaming the folder…".to_string(),
        Verb::MoveFolder { name, .. } => format!("Moving folder {name}…"),
        // A merge's steps are its folders, photos and
        // duplicates, not folders alone.
        Verb::MoveFolders { merged, .. } | Verb::MoveBeside { merged, .. }
            if merged.choice.is_some() && !merged.counts.is_empty() =>
        {
            let at = (done + 1).min(steps);
            format!("Moving and merging folders: step {at} of {}…", steps)
        }
        Verb::MoveFolders { .. } | Verb::MoveBeside { .. } => {
            let at = (done + 1).min(steps);
            format!("Moving folder {at} of {}…", steps)
        }
        Verb::TrashFolder { name, .. } => {
            format!("Moving folder {name} to the Trash…")
        }
        Verb::Move { to } => {
            let at = (done + 1).min(steps);
            format!("Moving {at} of {} to {to}…", steps)
        }
        Verb::Create { name, .. } if done == 0 => {
            format!("Making folder {name}…")
        }
        Verb::Create { name, .. } => format!(
            "Moving {} of {} into {name}…",
            done,
            steps.saturating_sub(1)
        ),
    }
}

/// What several folders' question says of those that stay where they are:
/// each by name, with why, the first 8 and how many more.
fn stays_lines(stays: &[(String, String)]) -> Vec<String> {
    let mut lines: Vec<String> = stays
        .iter()
        .take(8)
        .map(|(name, why)| format!("“{name}” stays where it is: {why}"))
        .collect();
    if stays.len() > 8 {
        lines.push(format!("{} more stay where they are.", stays.len() - 8));
    }
    lines
}

/// The top bar after several folders were moved into `into`: how many of
/// `folders` moved, each that didn't by name with why (those the plan found
/// can't go are `stays`), and those the run never came to, which are as
/// they were.
fn folders_moved(
    outcome: &Outcome,
    folders: &[(crate::catalog::RootId, String)],
    into: &str,
    stays: &[(String, String)],
    merged: &Merged,
) -> String {
    let name = |from: &str| from.rsplit('/').next().unwrap_or_default().to_string();
    // Of the chosen folders: what merged is said on its own.
    let chosen =
        |i: &&file_ops::ItemOutcome| i.folder.as_ref().is_some_and(|f| folders.contains(f));
    let merging: Vec<&MergeCounts> = match merged.choice {
        Some(_) => merged.counts.iter().collect(),
        None => Vec::new(),
    };
    let moving = folders.len() - merging.len();
    let moved = outcome
        .items
        .iter()
        .filter(chosen)
        .filter(|i| i.result == ItemResult::FolderMoved)
        .count();
    let mut text = match moved == moving {
        true => format!(
            "Moved {} {into}",
            widgets::plural(moved, "folder", "folders")
        ),
        false => format!("Moved {moved} of {moving} folders {into}"),
    };
    for item in outcome.items.iter().filter(chosen) {
        let why = match &item.result {
            ItemResult::FolderMoved => continue,
            ItemResult::Unchanged(why) => why.clone().unwrap_or_else(|| "unchanged".into()),
            ItemResult::NeedsRecovery(why) => why.clone(),
            ItemResult::Kept => "kept as it is".into(),
            _ => "interrupted".into(),
        };
        let folder = item
            .folder
            .as_ref()
            .map(|(_, f)| name(f))
            .unwrap_or_default();
        text.push_str(&format!(" · {folder} not moved: {why}"));
    }
    for (folder, why) in stays {
        text.push_str(&format!(" · {folder} stayed: {why}"));
    }
    // Each folder that stayed is one of those the run didn't touch. The
    // plan names them only, and two chosen folders may share a name, so
    // each stay accounts for one folder of its name, not all of them.
    let mut stayed: Vec<&str> = stays.iter().map(|(name, _)| name.as_str()).collect();
    let untouched: Vec<String> = folders
        .iter()
        .filter(|f| !outcome.items.iter().any(|i| i.folder.as_ref() == Some(*f)))
        .filter(|(root, from)| !merging.iter().any(|m| m.root == *root && m.from == *from))
        .map(|(_, f)| name(f))
        .filter(|f| match stayed.iter().position(|s| s == f) {
            Some(at) => {
                stayed.swap_remove(at);
                false
            }
            None => true,
        })
        .collect();
    if !untouched.is_empty() {
        text.push_str(&format!(" · Left as they are: {}", names_line(&untouched)));
    }
    text
}

/// The folders of `counts` that their merge left nothing of in the catalog
/// (its folders `now`, its `roots`), each with the folder it is shown as
/// now, the one it merged with: `(root, from, to_root, to)`. None when
/// either can't be read: a folder not read isn't one the merge emptied.
fn merged_away(
    counts: &[MergeCounts],
    now: anyhow::Result<Vec<crate::catalog::Folder>>,
    roots: anyhow::Result<Vec<(crate::catalog::RootId, String, Option<String>)>>,
) -> Vec<(
    crate::catalog::RootId,
    String,
    crate::catalog::RootId,
    String,
)> {
    let (Ok(now), Ok(roots)) = (now, roots) else {
        return Vec::new();
    };
    let mut followed = Vec::new();
    for m in counts {
        if in_subtree(&now, m.root, &m.from).next().is_some() {
            continue;
        }
        match &m.with {
            file_ops::MergeWith::Folder(to_root, to) => {
                followed.push((m.root, m.from.clone(), *to_root, to.clone()));
            }
            // The folder merged with became a root, added at the path the
            // merge named: shown as that root.
            file_ops::MergeWith::NewRoot(dir) => {
                let new = roots
                    .iter()
                    .find(|(_, original, _)| std::path::Path::new(original) == dir);
                if let Some((new, ..)) = new {
                    followed.push((m.root, m.from.clone(), *new, String::new()));
                }
            }
        }
    }
    followed
}

impl Editor {
    /// Remove from Catalog for `photos` (⌥Delete, the thumbnail menu):
    /// saves what is open, keeps the catalog quiet and plans it, then runs
    /// directly without asking, as in Lightroom. Nothing is held when the
    /// save fails.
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

    /// Move to Trash for `photos` (⌘⌥⇧Delete, the thumbnail menu): runs
    /// directly without asking when none of the photos are on a drive with
    /// no Trash, as in Lightroom; otherwise asks and offers Delete
    /// Permanently… for those that are.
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
        if self.core.library.is_none() {
            return;
        }
        // Saved before the photos are chosen: saving the open edit or a
        // metadata draft can change which photos a smart collection shows.
        if !self.flush() {
            self.core.messages.fail(format!(
                "The open photo's edit could not be saved; {}",
                Verb::Delete { rejected: true }.nothing()
            ));
            return;
        }
        let Some(library) = &self.core.library else {
            return;
        };
        if !library.source_settled() {
            self.core
                .messages
                .warn("This smart collection is still updating; try again in a moment");
            return;
        }
        let rejected = library.rejected_in_source();
        if rejected.is_empty() {
            self.core.messages.warn("No rejected photos here");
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
        if self.core.activity.is_busy() || !matches!(self.file_ops.state, State::Idle) {
            self.core.messages.warn("Finish what is running first");
            return;
        }
        let Some(location) = self
            .core
            .library
            .as_ref()
            .map(|l| l.session.catalog().location().clone())
        else {
            return;
        };
        // Saved first, with nothing processed in between: a failed save
        // stops here.
        if !self.flush() {
            self.core.messages.fail(format!(
                "The open photo's edit could not be saved; {}",
                verb.nothing()
            ));
            return;
        }
        if !self.core.activity.begin_file_change() {
            return;
        }
        let pause_gate = self.core.library.as_ref().map(|l| l.sidecar_pause_gate());
        if let Some(library) = &mut self.core.library {
            library.suspend_background_reads();
        }
        #[cfg(test)]
        let cancel = Arc::new(AtomicBool::new(self.file_ops.stop_planning));
        #[cfg(not(test))]
        let cancel: Arc<AtomicBool> = Default::default();
        let hashing: Arc<file_ops::Hashing> = Default::default();
        self.file_ops.state = State::Planning {
            catalog: location.clone(),
            verb,
            cancel: cancel.clone(),
            hashing: hashing.clone(),
        };
        let system_trash = self.file_ops.trash.clone();
        crate::app::task::spawn(
            self.core.tx.clone(),
            self.core.wake.clone(),
            move |tx| {
                let planned = wait_for_sidecar_idle(pause_gate.as_deref())
                    .and_then(|()| {
                        if cancel.load(Ordering::Relaxed) {
                            return Err(file_ops::FileOpError::Cancelled.to_string());
                        }
                        crate::catalog_environment::catalogs()
                            .open(&location)
                            .map_err(|e| format!("{e:#}"))
                    })
                    .and_then(|catalog| {
                        // The Trash runs put files in, which is asked
                        // which drives have none.
                        let planned = |op| {
                            file_ops::plan_with_trash(&catalog, op, &*system_trash)
                                .map_err(|e| e.to_string())
                        };
                        // Moving folders where folders of their names are
                        // compares the files they hold, which Stop stops.
                        let plan = file_ops::plan_watched(
                            &catalog,
                            op,
                            &*system_trash,
                            Cancel::new(&cancel),
                            &hashing,
                        )
                        .map_err(|e| e.to_string())?;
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
    /// photo. Not behind a menu or a dialog, nor plain Delete while a tool is
    /// open, as tools take it for their own spots, masks and guides.
    pub(in crate::app) fn develop_delete_key(&mut self, ctx: &egui::Context) {
        if egui::Popup::is_any_open(ctx) || self.command_modal() {
            return;
        }
        // Which of the delete commands was pressed (see `Library::delete_command`).
        use crate::app::shell::commands::registry::bindings as b;
        let bindings = [
            &b::DEVELOP_DELETE,
            &b::DEVELOP_REMOVE_FROM_CATALOG,
            &b::DEVELOP_DELETE_REJECTED,
            &b::DEVELOP_TRASH,
        ];
        let keys = self.keys(ctx);
        // An open tool keeps plain Delete; the other delete keys and the
        // menu's items still reach the photo.
        let tool = !self.view.is(crate::app::develop::state::Tool::None);
        let pressed = keys.presses().into_iter().find_map(|p| {
            let i = bindings.iter().position(|b| keys.is(&p, b))?;
            if tool && i == 0 && p.chosen.is_none() {
                return None;
            }
            keys.take_press(&p);
            Some(i)
        });
        let pressed = pressed.map(|i| {
            use crate::app::library::DeleteKey;
            [
                DeleteKey::Delete,
                DeleteKey::Remove,
                DeleteKey::DeleteRejected,
                DeleteKey::Trash,
            ][i]
        });
        let (Some(command), Some(open), Some(library)) = (
            pressed,
            self.core.document.catalog_photo,
            self.core.library.as_mut(),
        ) else {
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
        let State::Planning {
            catalog,
            verb,
            cancel,
            ..
        } = std::mem::take(&mut self.file_ops.state)
        else {
            return;
        };
        if !self.showing_catalog(&catalog) {
            self.release_files();
            return;
        }
        if cancel.load(Ordering::Relaxed) {
            let why = match planned {
                Err(e) => e,
                Ok(_) => file_ops::FileOpError::Cancelled.to_string(),
            };
            self.core.messages.fail(format!("{}: {why}", verb.failed()));
            self.release_files();
            return;
        }
        let planned = planned.map(|mut p| {
            // Folders of the names of those moved are there: asked with
            // merging them chosen.
            if !p.plan.summary().merges.is_empty() {
                p.plan.choose(Some(merge::FIRST_CHOICE));
            }
            Planned {
                permanent: p.permanent.filter(|p| !p.is_empty()),
                ..p
            }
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
                self.core.messages.warn(text);
                self.release_files();
            }
            Ok(Planned {
                plan,
                trash,
                permanent,
            }) => {
                let generation = self
                    .core
                    .library
                    .as_ref()
                    .map_or(0, |l| l.session.generation());
                // Run directly without a confirmation sheet when the dialog
                // already asked (Create, Rename Folder…), or for Lightroom's
                // direct photo actions: Remove from Catalog (⌥Delete) and
                // Move to Trash (⌘⌥⇧Delete) when none of the files need
                // Delete Permanently….
                let direct = matches!(
                    verb,
                    Verb::Create { moving: false, .. } | Verb::RenameFolder { .. } | Verb::Remove
                ) || (verb == Verb::Trash && permanent.is_none());
                self.file_ops.state = State::Confirming {
                    plan: Box::new(plan),
                    // None of the files can go: Remove from Catalog alone.
                    trash: trash.filter(|t| !t.is_empty()).map(Box::new),
                    permanent: permanent.map(Box::new),
                    catalog,
                    generation,
                    verb,
                };
                if direct {
                    self.confirm_file_op();
                }
            }
            Err(e) => {
                self.core.messages.fail(format!("{}: {e}", verb.failed()));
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
        let q = question(plan, trash.as_deref(), permanent.as_deref(), verb);
        let id = match verb {
            Verb::Remove => "remove-photos",
            Verb::Delete { .. } => "delete-photos",
            Verb::Trash => "trash-photos",
            Verb::DeletePermanently => "delete-permanently",
            Verb::Move { .. } | Verb::Create { .. } => "move-photos",
            Verb::Rename { .. } | Verb::RenameFolder { .. } => "rename",
            Verb::MoveFolder { .. } | Verb::MoveFolders { .. } | Verb::MoveBeside { .. } => {
                "move-folder"
            }
            Verb::TrashFolder { .. } => "trash-folder",
        };
        let labels: Vec<&str> = q.actions.iter().map(|a| a.0).collect();
        // Folders of the names of those moved are there: how to merge them
        // is chosen below the question.
        let chosen = match &mut self.file_ops.state {
            State::Confirming { plan, .. } if !plan.summary().merges.is_empty() => {
                widgets::destructive_choice_with(
                    ctx,
                    id,
                    &q.title,
                    q.warning,
                    &q.lines,
                    &mut |ui| merge::choices(ui, plan),
                    "Cancel",
                    &labels,
                )
            }
            _ => widgets::destructive_choice_warned(
                ctx, id, &q.title, q.warning, &q.lines, "Cancel", &labels,
            ),
        };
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
        let (plan, mut verb) = match (verb, trashing) {
            (Verb::Delete { .. }, Some(plan)) if trash => (plan, Verb::Trash),
            (Verb::Delete { .. }, _) => (plan, Verb::Remove),
            (verb, _) => (plan, verb),
        };
        // What stays and what merges, as last chosen in the question.
        match &mut verb {
            Verb::MoveFolders { stays, merged, .. } => {
                stays.clone_from(&plan.summary().stays);
                *merged = Merged::of(&plan);
            }
            Verb::MoveFolder { merged, .. } => *merged = Merged::of(&plan),
            Verb::MoveBeside { stays, merged, .. } => {
                stays.clone_from(&plan.summary().stays);
                *merged = Merged::of(&plan);
            }
            _ => {}
        }
        // Still the catalog it was planned for, not read again since.
        let current = self.core.library.as_ref().map(|l| l.session.generation());
        if !self.showing_catalog(&catalog) || current != Some(generation) {
            self.core.messages.warn(format!(
                "The catalog changed; {}. Try again.",
                verb.nothing()
            ));
            self.release_files();
            return;
        }
        let batch = plan.batch().clone();
        let skipped = if matches!(verb, Verb::Remove | Verb::Trash) {
            plan.skipped()
                .iter()
                .map(|s| s.reason.to_string())
                .collect()
        } else {
            Vec::new()
        };
        #[cfg(test)]
        let cancel = Arc::new(AtomicBool::new(self.file_ops.stop_first));
        #[cfg(not(test))]
        let cancel: Arc<AtomicBool> = Default::default();
        self.file_ops.state = State::Running {
            batch: batch.clone(),
            catalog: catalog.clone(),
            photos: plan.photos(),
            skipped,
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
        let pause_gate = self.core.library.as_ref().map(|l| l.sidecar_pause_gate());
        crate::app::task::spawn(
            self.core.tx.clone(),
            self.core.wake.clone(),
            move |tx| {
                let done = wait_for_sidecar_idle(pause_gate.as_deref())
                    .and_then(|()| {
                        crate::catalog_environment::catalogs()
                            .open(&catalog)
                            .map_err(|e| format!("{e:#}"))
                    })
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
            skipped,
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
                skipped,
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
            .core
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
                self.core.messages.fail(format!(
                    "The file operation stopped ({e}); the catalog was read again"
                ));
                self.forget_removed_photos(&photos);
                self.reread_after_files(&photos, &[]);
                self.release_files();
                return;
            }
        };
        let summary = summary_of(&outcome, &verb, &skipped);
        match outcome_level(&outcome, &skipped) {
            Level::Failure => self.core.messages.fail(summary),
            Level::Warning => self.core.messages.warn(summary),
            _ => self.core.messages.done(summary),
        }
        // The tree's selection and unfolded folders follow a folder renamed
        // or moved (a merged one's folders moving whole don't move it).
        let followed = match &verb {
            Verb::RenameFolder { root, from, to } => Some((*root, from, *root, to)),
            Verb::MoveFolder {
                root,
                from,
                to_root,
                to,
                merged,
                ..
            } if merged.choice.is_none() => Some((*root, from, *to_root, to)),
            _ => None,
        };
        if let Some((root, from, to_root, to)) = followed
            && outcome.items.iter().any(|i| {
                matches!(
                    i.result,
                    ItemResult::FolderRenamed | ItemResult::FolderMoved
                )
            })
            && let Some(library) = &mut self.core.library
        {
            library.folder_renamed(root, from, to_root, to);
        }
        // Each of several folders moved, as one moved is.
        if let (
            Verb::MoveFolders {
                to_root,
                to,
                folders,
                ..
            },
            Some(library),
        ) = (&verb, &mut self.core.library)
        {
            for item in &outcome.items {
                if let (ItemResult::FolderMoved, Some((root, from))) = (&item.result, &item.folder)
                    && folders.contains(&(*root, from.clone()))
                {
                    let name = from.rsplit('/').next().unwrap_or_default();
                    library.folder_renamed(*root, from, *to_root, &folders::join(to, name));
                }
            }
        }
        // A folder that became a root is shown as that root: the one the
        // catalog has its folders in now (read from the catalog alone: a
        // root offline mustn't hold up the window).
        if let (Verb::MoveBeside { folders, .. }, Some(library)) = (&verb, &mut self.core.library) {
            let now = library.session.catalog().folders().unwrap_or_default();
            for item in &outcome.items {
                let (ItemResult::FolderMoved, Some((root, from))) = (&item.result, &item.folder)
                else {
                    continue;
                };
                if !folders.contains(&(*root, from.clone())) {
                    continue;
                }
                let before = library.session.folders();
                let new = in_subtree(before, *root, from)
                    .find_map(|f| now.iter().find(|n| n.id == f.id))
                    .map(|n| n.root)
                    .filter(|new| new != root);
                if let Some(new) = new {
                    library.folder_renamed(*root, from, new, "");
                }
            }
        }
        // A folder merged is shown where its photos went, the folder of its
        // name, once nothing of it is left in the catalog; a merge that left
        // anything in it, or didn't run, leaves it shown where it is.
        let merged = match &verb {
            Verb::MoveFolder { merged, .. }
            | Verb::MoveFolders { merged, .. }
            | Verb::MoveBeside { merged, .. }
                if merged.choice.is_some() =>
            {
                Some(merged.counts.clone())
            }
            _ => None,
        };
        if let (Some(counts), Some(library)) = (merged, &mut self.core.library) {
            let catalog = library.session.catalog();
            let followed = merged_away(&counts, catalog.folders(), catalog.roots());
            for (root, from, to_root, to) in followed {
                library.folder_renamed(root, &from, to_root, &to);
            }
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
        if let (Some((root, logical)), Some(library)) = (&trashed_folder, &mut self.core.library) {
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
        // An import a crash cut short, finished: its photos aren't listed yet.
        let imported = (outcome.items.iter()).any(|i| i.result == ItemResult::Imported);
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
        if created && let Some(library) = &mut self.core.library {
            library.unfold_new_folder();
        }
        if !removed.is_empty() || !moved.is_empty() || created || folder_changed || imported {
            self.reread_after_files(&removed, &moved);
        }
    }

    /// Forgets photos removed from the catalog, whose ids new photos may
    /// be given: their previews, undo steps and selection, the reference,
    /// and the open photo, which nothing may save into now.
    fn forget_removed_photos(&mut self, removed: &[PhotoId]) {
        for &id in removed {
            self.forget_preview_intent(id);
            self.core.undo_log.forget_photo(id);
        }
        self.forget_reference_photos(removed);
        if self
            .core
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
        let Some(library) = &mut self.core.library else {
            return;
        };
        if let Err(e) = library.reread_after(removed, moved) {
            self.core.messages.fail(format!(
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
            .core
            .document
            .catalog_photo
            .and_then(|id| library.photo(id))
            .map(|p| p.path.clone())
            .filter(|path| self.core.document.path.as_ref() != Some(path));
        self.move_preview_intents(&catalog, &files);
        if let Some(path) = open {
            // A load that may still read the old path (under way, or the
            // full-size decode after the half-size one shown) or failed
            // there, leaving no full-size image, is dropped, and the photo
            // opened again where it is now. Its edit was saved before the
            // move, so nothing is lost.
            let unfinished = self.core.document.loading()
                || self.core.document.full().is_none_or(|image| image.fast);
            if unfinished && let Some(id) = self.core.document.catalog_photo {
                self.core.document.invalidate_load();
                self.file_ops.reopen = Some((id, path.clone()));
            }
            self.core.document.relink(path);
        }
    }

    /// The top bar's part while an operation runs: what it does, and Stop.
    pub(in crate::app) fn file_op_progress(&mut self, ui: &mut egui::Ui) {
        if let Some((text, stoppable)) = self.import_progress() {
            let palette = crate::app::ui::theme::palette(ui.ctx());
            ui.label(
                egui::RichText::new(text)
                    .size(text::LABEL)
                    .color(palette.tone(Tone::SOFT)),
            );
            ui.add_space(space::S);
            if stoppable
                && ui
                    .small_button("Stop")
                    .on_hover_text("Stop after the photo under way")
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
            // Folders merged: their files compared with those there.
            State::Planning {
                hashing, cancel, ..
            } => match hashing.progress() {
                _ if cancel.load(Ordering::Relaxed) => "Stopping…".to_string(),
                Some((done, total)) => format!(
                    "Comparing files with those already there… {}%",
                    done.saturating_mul(100) / total.max(1)
                ),
                None => return,
            },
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
                    if due && let Some(library) = &self.core.library {
                        progress.read = Some(Instant::now());
                        if let Ok(outcome) = file_ops::outcome(library.session.catalog(), batch) {
                            progress.done = outcome
                                .items
                                .iter()
                                .filter(|i| i.result != ItemResult::Interrupted)
                                .count();
                        }
                    }
                    running_line(verb, progress.done, progress.steps, photos.len())
                }
            }
            _ => return,
        };
        let palette = crate::app::ui::theme::palette(ui.ctx());
        let stoppable = matches!(
            &self.file_ops.state,
            State::Running { cancel, .. } | State::Planning { cancel, .. }
                if !cancel.load(Ordering::Relaxed)
        );
        ui.label(
            egui::RichText::new(text)
                .size(text::LABEL)
                .color(palette.tone(Tone::SOFT)),
        );
        let tip = match &self.file_ops.state {
            State::Running { verb, .. } => verb.stop_tip(false),
            State::Planning { verb, .. } => verb.stop_tip(true),
            _ => "",
        };
        ui.add_space(space::S);
        if stoppable && ui.small_button("Stop").on_hover_text(tip).clicked() {
            self.file_ops.stop();
        }
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(250));
    }

    /// Whether the Library still shows catalog `location`.
    fn showing_catalog(&self, location: &CatalogLocation) -> bool {
        self.core
            .library
            .as_ref()
            .is_some_and(|l| l.session.catalog().location() == location)
    }

    /// Lets the catalog go: what waited may write again, and the
    /// background reads go on.
    fn release_files(&mut self) {
        // Close anyway was refused for an edit not saved yet, and only an import
        // let it close by itself once that is. It is asked for again as any
        // close that waited is.
        let close = &mut self.core.close;
        if self.core.activity.is_importing()
            && close.is_confirming_work()
            && !close.is_waiting_for_work()
        {
            close.finish_close_evaluation(
                crate::app::shell::close::CloseOutcome::SaveLate,
                Instant::now(),
            );
        }
        self.core.activity.finish_file_change();
        self.core.activity.set_importing(false);
        if let Some(library) = &mut self.core.library {
            library.resume_background_reads();
        }
        self.reopen_after_files();
    }

    /// Opens the open photo again where an operation put its file, once the
    /// foreground is free.
    fn reopen_after_files(&mut self) {
        if let Some((id, path)) = self.file_ops.reopen.take()
            && self.core.document.catalog_photo == Some(id)
        {
            // What the operation did stays on the top bar.
            let line = self.core.messages.saved_line();
            self.load_raw(path, Some(id));
            self.core.messages.restore_line(line);
        }
    }
}

/// Waits off the UI thread for at most one in-flight XMP sidecar write to
/// finish and drop its operation lock before a file operation or folder
/// synchronization touches catalog rows or files.
pub(in crate::app) fn wait_for_sidecar_idle(
    gate: Option<&crate::app::library::sidecar_writer::PauseGate>,
) -> Result<(), String> {
    if let Some(gate) = gate {
        gate.wait_idle(crate::app::library::sidecar_writer::PAUSE_WAIT_TIMEOUT)
            .map_err(str::to_string)?;
    }
    Ok(())
}

#[cfg(test)]
mod import_tests;
#[cfg(test)]
mod merge_folders_tests;
#[cfg(test)]
mod move_beside_tests;
#[cfg(test)]
mod move_folder_tests;
#[cfg(test)]
mod move_folders_tests;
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
