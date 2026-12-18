//! Mutually exclusive foreground operations, and Import Photos, which runs
//! beside them. Background previews are independent.
use crate::app::library::batch_progress::BatchProgress;
use std::sync::Arc;

/// What the app is doing that other work waits for.
///
/// A foreground operation keeps the user from everything else that changes the
/// catalog. An import only adds photos, each whole in a transaction of its own,
/// so photos are opened, edited and culled while it runs; but it counts on the
/// folders and files it planned with. So while one runs, no folder change and no
/// file operation begins ([`Self::begin_folder_change`],
/// [`Self::begin_file_change`]), and no other catalog opens
/// ([`Self::is_importing`], which whoever opens one asks).
#[derive(Default)]
pub struct Activity {
    foreground: Foreground,
    importing: bool,
}

#[derive(Default)]
enum Foreground {
    #[default]
    Idle,
    ChoosingFile,
    /// A folder change (relink, clear or add) is writing the catalog. It ends as a
    /// dialog does, once the catalog has opened again.
    ChangingFolder,
    /// A batch edit (Sync Settings, Auto Settings or a preset on the selection) is
    /// preparing or writing photos' edits: moving to another photo or catalog waits
    /// for it. It ends when its worker reports back, cancelled or not.
    Syncing(Arc<BatchProgress>),
    /// A file operation (Remove from Catalog, moving, renaming or trashing) is
    /// planned, confirmed or running: from just after the open edit was saved
    /// until its outcome is applied, nothing else writes the photos' rows (see
    /// `file_ops`).
    ChangingFiles,
}

impl Activity {
    /// A foreground operation is under way. An import alone is none.
    pub fn is_busy(&self) -> bool {
        !matches!(self.foreground, Foreground::Idle)
    }
    /// Takes the foreground for `operation`, when nothing has it.
    fn begin(&mut self, operation: Foreground) -> bool {
        if self.is_busy() {
            return false;
        }
        self.foreground = operation;
        true
    }
    pub fn is_dialog(&self) -> bool {
        matches!(
            self.foreground,
            Foreground::ChoosingFile | Foreground::ChangingFolder
        )
    }
    /// A folder change is writing the catalog: closing waits for it.
    pub fn is_changing_folder(&self) -> bool {
        matches!(self.foreground, Foreground::ChangingFolder)
    }
    /// Not while an import runs, nor does [`Self::begin_file_change`].
    pub fn begin_folder_change(&mut self) -> bool {
        !self.importing && self.begin(Foreground::ChangingFolder)
    }
    pub fn begin_dialog(&mut self) -> bool {
        self.begin(Foreground::ChoosingFile)
    }
    pub fn begin_sync(&mut self, progress: Arc<BatchProgress>) -> bool {
        self.begin(Foreground::Syncing(progress))
    }
    pub fn is_syncing(&self) -> bool {
        matches!(self.foreground, Foreground::Syncing(_))
    }
    /// The running batch's progress and Cancel.
    pub fn batch(&self) -> Option<&BatchProgress> {
        match &self.foreground {
            Foreground::Syncing(progress) => Some(progress),
            _ => None,
        }
    }
    /// Something else is writing the open photo's or other photos' rows:
    /// autosave, saving before navigation and undo wait for it.
    pub fn holds_catalog_writes(&self) -> bool {
        matches!(
            self.foreground,
            Foreground::Syncing(_) | Foreground::ChangingFiles
        )
    }
    pub fn begin_file_change(&mut self) -> bool {
        !self.importing && self.begin(Foreground::ChangingFiles)
    }
    /// A file operation holds the catalog: closing waits for it.
    pub fn is_changing_files(&self) -> bool {
        matches!(self.foreground, Foreground::ChangingFiles)
    }
    pub fn finish_file_change(&mut self) {
        if self.is_changing_files() {
            self.foreground = Foreground::Idle;
        }
    }
    /// An import of photos began, with nothing else under way, or ended.
    pub fn set_importing(&mut self, importing: bool) {
        debug_assert!(!importing || !self.is_busy());
        self.importing = importing;
    }
    /// Photos are being imported: closing waits for it.
    pub fn is_importing(&self) -> bool {
        self.importing
    }
    pub fn finish_sync(&mut self) {
        if self.is_syncing() {
            self.foreground = Foreground::Idle;
        }
    }
    pub fn finish_dialog(&mut self) {
        if self.is_dialog() {
            self.foreground = Foreground::Idle;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn batch() -> Arc<BatchProgress> {
        Arc::new(BatchProgress::new("Sync", 2))
    }
    #[test]
    fn a_file_dialog_blocks_another_until_it_closes() {
        let mut activity = Activity::default();
        assert!(activity.begin_dialog());
        assert!(!activity.begin_dialog());
        activity.finish_dialog();
        assert!(!activity.is_busy());
    }
    #[test]
    fn a_folder_change_ends_as_a_dialog_does() {
        let mut activity = Activity::default();
        assert!(activity.begin_folder_change());
        assert!(activity.is_changing_folder() && activity.is_dialog());
        assert!(!activity.begin_dialog() && !activity.begin_folder_change());
        activity.finish_dialog();
        assert!(!activity.is_busy());
    }
    #[test]
    fn a_file_change_holds_catalog_writes_until_it_finishes() {
        let mut activity = Activity::default();
        assert!(!activity.holds_catalog_writes());
        assert!(activity.begin_file_change());
        assert!(activity.holds_catalog_writes() && activity.is_busy());
        assert!(!activity.is_dialog() && !activity.is_syncing());
        assert!(
            !activity.begin_file_change()
                && !activity.begin_sync(batch())
                && !activity.begin_dialog()
        );
        // Only its own end ends it.
        activity.finish_dialog();
        activity.finish_sync();
        assert!(activity.is_changing_files());
        activity.finish_file_change();
        assert!(!activity.is_busy());
        assert!(activity.begin_sync(batch()));
        assert!(activity.holds_catalog_writes());
    }
    #[test]
    fn a_sync_keeps_dialogs_and_other_syncs_waiting() {
        let mut activity = Activity::default();
        assert!(activity.begin_sync(batch()));
        assert!(activity.is_busy() && !activity.is_dialog());
        assert!(!activity.begin_dialog() && !activity.begin_sync(batch()));
        activity.finish_dialog();
        assert!(activity.is_syncing());
        activity.finish_sync();
        assert!(!activity.is_busy());
    }
    #[test]
    fn an_import_keeps_folders_and_files_as_they_are_and_nothing_else_waiting() {
        let mut activity = Activity::default();
        activity.set_importing(true);
        assert!(!activity.is_busy() && !activity.holds_catalog_writes());
        assert!(!activity.begin_folder_change() && !activity.begin_file_change());
        // A batch edit beside it begins and ends as ever, and leaves it running.
        assert!(activity.begin_sync(batch()));
        activity.finish_sync();
        activity.finish_dialog();
        activity.finish_file_change();
        assert!(activity.is_importing());
        activity.set_importing(false);
        assert!(activity.begin_folder_change());
    }
}
