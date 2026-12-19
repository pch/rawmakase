//! Lightroom's Auto Sync: while it is on, each History step of the open photo goes
//! to the other photos selected with it. A step takes only the groups it changed
//! among those of the sync scope ([`Editor::sync_groups`]), at their new values, so
//! the other photos keep the rest of their settings; an Auto or Auto White Balance
//! is measured on each photo instead.
//!
//! The other photos are written off the UI thread, one batch at a time, with no
//! progress window and nothing disabled. Steps made while a batch runs wait, joined
//! with the step before them when they go the same way to the same photos, so a
//! held key or a run of quick changes makes one batch, not one per step. Each batch
//! joins the open photo's steps it carries into one undo command with what it wrote
//! (see `UndoLog::attach_synced`), so one Undo takes back both.
//!
//! A step goes to the photos selected when it was made, with the open photo's
//! settings of then, wherever the editor is when its batch runs. Leaving the open
//! photo, Undo and anything else that saves first (`Editor::flush`) wait until every
//! step has been written ([`Editor::settle_auto_sync`]), so no photo opens with an
//! edit a batch is about to replace. A wait that runs out refuses what asked for it,
//! with a note, rather than going on while a batch still writes; closing the window
//! waits for Auto Sync as for any batch (see `docs/shutdown.md`).
//!
//! The grid and filmstrip mark the photos a step is still to be written to, as
//! they mark those of any batch ([`Editor::mark_edits_coming`]), and then,
//! once written, until their new thumbnail is in. Their old thumbnail stays
//! shown meanwhile. Like the open
//! photo, the photos written get a Standard preview of their edit, for the
//! magnifier, when the open photo is left ([`Editor::take_auto_synced`]), not
//! one per step.
use crate::app::develop::settings_transfer::Settings;
use crate::app::history::Recorded;
use crate::app::library::sync::{
    AutoSyncChange, BatchChange, BatchProgress, Decoding, SyncResult, SyncSource, SyncTarget,
};
use crate::app::worker::AutoKind;
use crate::app::{Editor, Module};
use crate::catalog::{CatalogLocation, PhotoId};
use crate::model::settings_groups::{GroupInclusion, GroupSelection, SettingGroup};
use std::collections::{BTreeSet, VecDeque};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// How long a batch runs before the Sync button shows that it is still working.
pub(in crate::app) const SLOW: Duration = Duration::from_secs(1);
/// How long leaving the open photo or Undo waits, on the UI thread, for Auto Sync
/// to write every step; past it, they are refused until it has.
const SETTLE_WAIT: Duration = Duration::from_secs(3);

/// Auto Sync's batches: the steps waiting, oldest first, and the batch writing.
#[derive(Default)]
pub(in crate::app) struct AutoSync {
    waiting: VecDeque<Waiting>,
    running: Option<Running>,
    /// An Auto estimate landing on the open photo: its step is measured on each
    /// other photo rather than copied.
    measured: Option<AutoKind>,
    /// The name of the mask the next step deletes, which the user asked to
    /// delete from the other photos too.
    deleting: Option<String>,
    /// The photos batches wrote since the open photo was last left, in the
    /// catalog they were written in: their Standard previews are built when
    /// it is.
    written: Option<(CatalogLocation, BTreeSet<PhotoId>)>,
    /// Holds each batch until the test sends a value.
    #[cfg(test)]
    pub(in crate::app) gate: Option<std::sync::Arc<std::sync::Mutex<mpsc::Receiver<()>>>>,
    /// Batches started.
    #[cfg(test)]
    pub(in crate::app) started: usize,
}

/// Steps of the open photo still to go to `targets`.
struct Waiting {
    /// The catalog the steps were made in: a batch for another is dropped.
    catalog: CatalogLocation,
    photo: PhotoId,
    targets: Vec<SyncTarget>,
    change: AutoSyncChange,
    /// The open photo's settings after the latest of the steps.
    source: Settings,
    /// The steps' sequences, which name their undo commands. They follow one
    /// another in the photo's History: a step Auto Sync does not take closes them.
    steps: Vec<u64>,
    /// A step since the last of `steps` went nowhere, so none joins them.
    closed: bool,
}

/// A batch writing the other photos.
struct Running {
    steps: Vec<u64>,
    /// Its progress, which names the photos it writes.
    progress: Arc<BatchProgress>,
    started: Instant,
    result: mpsc::Receiver<SyncResult>,
    /// Its worker, for the exit sequence to wait for.
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Editor {
    /// The sync scope: the groups Sync Now and Auto Sync both apply. It is Sync's
    /// own, apart from what Copy chose; until it is changed, it is
    /// [`GroupSelection::sync_default`].
    pub(in crate::app) fn sync_groups(&self) -> GroupSelection {
        self.core
            .session
            .sync_groups
            .clone()
            .unwrap_or_else(GroupSelection::sync_default)
    }
    /// Keeps `groups` as the sync scope, writing nothing to any photo. With
    /// none left, Auto Sync turns off: it would have nothing to carry.
    pub(in crate::app) fn set_sync_groups(&mut self, groups: GroupSelection) {
        if groups.is_empty() && self.core.session.auto_sync {
            self.core.session.auto_sync = false;
        }
        self.core.session.sync_groups = Some(groups);
        let _ = self.save_session();
    }
    /// Turns Auto Sync on or off, as Lightroom's switch on the Sync button; the
    /// session keeps it. Steps made while it was on still go. The filmstrip
    /// bar shows it for as long as it is on, so there is no passing note.
    pub(in crate::app) fn toggle_auto_sync(&mut self) {
        if !self.core.session.auto_sync && self.sync_groups().is_empty() {
            self.core
                .messages
                .warn("Auto Sync needs at least one setting to sync: choose some in Sync Scope");
            return;
        }
        self.core.session.auto_sync = !self.core.session.auto_sync;
        let _ = self.save_session();
    }
    /// The photos Auto Sync writes a step of the open photo to: those selected with
    /// it, when it is selected and its settings are its own (not a protected edit).
    fn auto_sync_targets(&self) -> Vec<SyncTarget> {
        let (Some(library), Some(open)) = (&self.core.library, self.core.document.catalog_photo)
        else {
            return Vec::new();
        };
        if !library.is_selected(open)
            || self.core.document.metadata.is_none()
            || self.core.document.edit.save_state().is_protected()
        {
            return Vec::new();
        }
        self.selected_besides(open)
    }
    /// How many photos Auto Sync would write an edit of the open photo to now,
    /// for controls drawn every frame: as [`Self::auto_sync_targets`] finds them.
    pub(in crate::app) fn auto_sync_target_count(&self) -> usize {
        let (Some(library), Some(open)) = (&self.core.library, self.core.document.catalog_photo)
        else {
            return 0;
        };
        if !library.is_selected(open)
            || self.core.document.metadata.is_none()
            || self.core.document.edit.save_state().is_protected()
        {
            return 0;
        }
        library.selected_photos().len().saturating_sub(1)
    }
    /// The photos Auto Sync would write the open photo's next edit to: none
    /// while it is off, outside Develop or with nothing in the scope.
    pub(in crate::app) fn auto_sync_linked(&self) -> std::collections::HashSet<PhotoId> {
        if !self.core.session.auto_sync
            || self.core.module != Module::Develop
            || self.auto_sync_target_count() == 0
            || self.sync_groups().is_empty()
        {
            return Default::default();
        }
        let (Some(library), Some(open)) = (&self.core.library, self.core.document.catalog_photo)
        else {
            return Default::default();
        };
        library
            .selected_photos()
            .into_iter()
            .filter(|id| *id != open)
            .collect()
    }
    /// The next step recorded is Auto's estimate of `kind` landing, which each
    /// other photo measures for itself.
    pub(in crate::app) fn auto_sync_measure(&mut self, kind: AutoKind) {
        self.auto_sync.measured = Some(kind);
    }
    /// Whether Auto Sync would carry the open photo's mask shown as `name`
    /// to other photos, and to how many: it is on, in Develop, with the mask
    /// in the sync scope and other photos selected.
    pub(in crate::app) fn auto_sync_carries_mask(&self, name: &str) -> Option<usize> {
        let groups = self.sync_groups();
        let carried = self.core.session.auto_sync
            && self.core.module == Module::Develop
            && groups.contains(SettingGroup::Masking)
            && groups.masks().includes(name);
        let photos = self.auto_sync_target_count();
        (carried && photos > 0).then_some(photos)
    }
    /// The next step recorded deletes the mask shown as `name`, which the
    /// other photos delete too.
    pub(in crate::app) fn auto_sync_delete_mask(&mut self, name: String) {
        self.auto_sync.deleting = Some(name);
    }
    /// Auto's step has been taken, or there was none.
    pub(in crate::app) fn auto_sync_measure_done(&mut self) {
        self.auto_sync.measured = None;
    }
    /// Takes a step of the open photo, as the shared undo log takes it, for Auto
    /// Sync. A History click moves within the photo's own History and is not an
    /// edit to synchronize. A step that goes nowhere (a click, an edit made with
    /// Auto Sync off or of groups outside the sync scope) ends the run of steps
    /// waiting, so their one undo command never takes it in.
    pub(in crate::app) fn note_for_auto_sync(&mut self, step: &Recorded) {
        let measure = self.auto_sync.measured.take();
        let deleting = self.auto_sync.deleting.take();
        if !self.queue_auto_sync(step, measure, deleting)
            && let Some(last) = self.auto_sync.waiting.back_mut()
        {
            last.closed = true;
        }
    }
    /// Moves the Develop steps made since the last frame into the undo log, as
    /// [`Self::sync_undo`] does, but for Auto Sync to leave alone: they go to
    /// the other photos another way (Paste on the selection). They end the run
    /// of steps waiting, as a step that goes nowhere does. Returns their
    /// sequences.
    pub(in crate::app) fn record_unsynced_steps(&mut self) -> Vec<u64> {
        let recorded = self.core.sync_undo_core();
        if !recorded.is_empty()
            && let Some(last) = self.auto_sync.waiting.back_mut()
        {
            last.closed = true;
        }
        recorded.iter().map(|r| r.sequence).collect()
    }
    /// [`Self::note_for_auto_sync`]'s step queued, or false when it goes nowhere.
    fn queue_auto_sync(
        &mut self,
        step: &Recorded,
        measure: Option<AutoKind>,
        deleting: Option<String>,
    ) -> bool {
        let Some(photo) = self.core.document.catalog_photo else {
            return false;
        };
        if !self.core.session.auto_sync || self.core.module != Module::Develop || step.click {
            return false;
        }
        let chosen = self.sync_groups();
        let mut groups = chosen.changed(&step.before, &step.after);
        // A deleted mask goes from the other photos only when the user said so.
        if let Some(name) = deleting {
            groups.set(SettingGroup::Masking, GroupInclusion::Included);
            *groups.masks_mut() =
                chosen
                    .masks()
                    .deleting(&step.before.masks, &step.after.masks, &name);
        }
        let change = AutoSyncChange {
            groups,
            // An Auto's step sets sliders: a panel it turned on is turned on by each
            // photo's own Auto.
            switches: match measure {
                Some(_) => Default::default(),
                None => chosen.switches_changed(&step.before, &step.after),
            },
            measure,
        };
        if change.groups.is_empty() && change.switches.is_empty() {
            return false;
        }
        let targets = self.auto_sync_targets();
        let (Some(library), Some(metadata)) = (&self.core.library, self.document_metadata()) else {
            return false;
        };
        if targets.is_empty() {
            return false;
        }
        let catalog = library.session.catalog().location().clone();
        // The step's own settings: a later step of the same frame (a History click,
        // say) may have moved the open photo on since.
        let source = Settings {
            recipe: step.after.clone(),
            metadata,
        };
        let joins = |w: &Waiting| {
            !w.closed
                && w.catalog == catalog
                && w.photo == photo
                && w.targets.len() == targets.len()
                && w.targets.iter().zip(&targets).all(|(a, b)| a.id == b.id)
        };
        // Joined with the step before when it goes the same way to the same photos;
        // an Auto measures each photo and is never joined. Nor is a rename or a
        // delete of a mask, with a step either side: what it does on a target
        // turns on the masks the target has, and joined it could act on another.
        let alone = change.groups.contains(SettingGroup::Masking)
            && change.groups.masks().renames_or_deletes();
        if let Some(last) = self.auto_sync.waiting.back_mut()
            && !alone
            && joins(last)
            && last.change.measure.is_none()
            && change.measure.is_none()
        {
            last.change.groups.add(&change.groups);
            last.change.switches.extend(change.switches);
            last.source = source;
            last.steps.push(step.sequence);
            return true;
        }
        self.auto_sync.waiting.push_back(Waiting {
            catalog,
            photo,
            targets,
            change,
            source,
            steps: vec![step.sequence],
            closed: alone,
        });
        true
    }
    /// Takes in a batch that finished and starts the next waiting one, once nothing
    /// else is writing the catalog's edits. Called every frame.
    pub(in crate::app) fn run_auto_sync(&mut self) {
        self.core.poll_autosave_core();
        self.drain_settled_autosaves();
        if let Some(running) = &self.auto_sync.running {
            match running.result.try_recv() {
                Ok(result) => self.auto_synced(result),
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => self.auto_sync.running = None,
            }
        }
        if !self.auto_sync_held() {
            self.start_auto_sync();
        }
    }
    /// The photos Auto Sync is still to write: its steps waiting and the
    /// batch writing.
    pub(in crate::app) fn auto_sync_coming(&self) -> impl Iterator<Item = PhotoId> + '_ {
        let waiting = self
            .auto_sync
            .waiting
            .iter()
            .flat_map(|w| w.targets.iter().map(|t| t.id));
        let running = self
            .auto_sync
            .running
            .iter()
            .flat_map(|r| r.progress.photos().iter().copied());
        waiting.chain(running)
    }
    /// The photos Auto Sync wrote since the open photo was last left, in the
    /// catalog open, and forgets them: [`Self::left_photo`] builds their
    /// Standard previews as it does the photo's.
    pub(in crate::app) fn take_auto_synced(&mut self) -> Vec<PhotoId> {
        let catalog = self
            .core
            .library
            .as_ref()
            .map(|l| l.session.catalog().location());
        match self.auto_sync.written.take() {
            Some((written, ids)) if Some(&written) == catalog => ids.into_iter().collect(),
            _ => Vec::new(),
        }
    }
    /// Whether the next waiting Auto Sync batch targets a photo that still has
    /// an in-flight or queued background autosave: starting the batch now would
    /// race with that autosave and clobber one of the two writes. Targets with
    /// a retained failed save are not held here (they are skipped when the
    /// batch starts) so a failed save can never deadlock navigation.
    fn waiting_targets_in_flight_autosave(&self) -> bool {
        let Some(catalog) = self
            .core
            .library
            .as_ref()
            .map(|l| l.session.catalog().location())
        else {
            return false;
        };
        self.auto_sync
            .waiting
            .iter()
            .find(|w| w.catalog == *catalog)
            .is_some_and(|w| {
                w.targets
                    .iter()
                    .any(|t| matches!(self.core.unsaved_autosave_for(t.id), Some((_, None))))
            })
    }
    /// Whether something else writes the catalog's edits, or decides what they
    /// mean, so no batch starts: a Sync or file operation, profiles being
    /// imported, Read Metadata from Files, or an in-flight autosave on a target.
    fn auto_sync_held(&self) -> bool {
        self.core.activity.holds_catalog_writes()
            || self.core.importing.is_some()
            || self.core.library.as_ref().is_none_or(|l| l.rereading())
            || self.waiting_targets_in_flight_autosave()
    }
    /// Whether a batch has been writing for longer than [`SLOW`].
    pub(in crate::app) fn auto_sync_slow(&self) -> bool {
        self.auto_sync
            .running
            .as_ref()
            .is_some_and(|r| r.started.elapsed() >= SLOW)
    }
    /// Whether steps are waiting or a batch is writing.
    pub(in crate::app) fn auto_sync_busy(&self) -> bool {
        self.auto_sync.running.is_some() || !self.auto_sync.waiting.is_empty()
    }
    /// Writes every step still waiting and waits for it, so the other photos'
    /// edits are final: before the open photo is left or saved, and before Undo.
    /// False, with a note, when they are not within [`SETTLE_WAIT`] or something
    /// else holds the catalog: what asked must not go on as if they were.
    pub(in crate::app) fn settle_auto_sync(&mut self) -> bool {
        let until = Instant::now() + SETTLE_WAIT;
        loop {
            self.core.poll_autosave_core();
            self.drain_settled_autosaves();
            if let Some(running) = &self.auto_sync.running {
                let left = until.saturating_duration_since(Instant::now());
                match running.result.recv_timeout(left) {
                    Ok(result) => self.auto_synced(result),
                    Err(mpsc::RecvTimeoutError::Disconnected) => self.auto_sync.running = None,
                    Err(mpsc::RecvTimeoutError::Timeout) => break,
                }
            } else if self.auto_sync.waiting.is_empty() {
                return true;
            } else if self.waiting_targets_in_flight_autosave()
                && !self.core.activity.holds_catalog_writes()
                && self.core.importing.is_none()
                && !self.core.library.as_ref().is_some_and(|l| l.rereading())
            {
                if self.core.autosave.busy() && self.core.wait_autosave_until(until) {
                    self.drain_settled_autosaves();
                    continue;
                }
                break;
            } else if self.auto_sync_held() {
                break;
            } else {
                self.start_auto_sync();
            }
        }
        self.core
            .messages
            .note("Auto Sync is still writing the other selected photos: try again in a moment");
        false
    }
    /// Forgets every step not written yet, and a batch writing, whose result is no
    /// longer taken in: for closing the window anyway. The batch's worker goes on
    /// alone, writing in one transaction, which the process ending rolls back.
    pub(in crate::app) fn abandon_auto_sync(&mut self) {
        self.auto_sync.waiting.clear();
        self.auto_sync.running = None;
        self.mark_edits_coming();
    }
    /// The exit sequence's step: no step waiting starts, and the batch writing is
    /// handed over to be waited for under the deadline.
    pub(in crate::app) fn stop_auto_sync(&mut self) -> Vec<crate::app::task::Stopping> {
        self.auto_sync.waiting.clear();
        let worker = self.auto_sync.running.take().and_then(|r| r.worker);
        vec![crate::app::task::Stopping::new(worker)]
    }
    /// Starts the oldest waiting batch, dropping any made in another catalog.
    fn start_auto_sync(&mut self) {
        if self.auto_sync.running.is_some() {
            return;
        }
        let Some(library) = &self.core.library else {
            self.auto_sync.waiting.clear();
            return;
        };
        let catalog = library.session.catalog().location().clone();
        while self
            .auto_sync
            .waiting
            .front()
            .is_some_and(|w| w.catalog != catalog)
        {
            self.auto_sync.waiting.pop_front();
        }
        let Some(waiting) = self.auto_sync.waiting.pop_front() else {
            return;
        };
        let defaults = self.core.raw_defaults().clone();
        let decoding = Decoding {
            demosaic: self.core.session.demosaic,
            cache: Some(self.core.libraries.decoded.clone()),
            libraries: self.core.libraries.clone(),
        };
        let change = BatchChange::AutoSync(Box::new(waiting.change));
        let source = SyncSource::Open(Box::new(waiting.source));
        // Skip any target with a retained failed autosave rather than holding
        // the batch indefinitely or overwriting its unsaved edit.
        let mut targets = Vec::with_capacity(waiting.targets.len());
        let mut skipped = Vec::new();
        for target in waiting.targets {
            if matches!(
                self.core.unsaved_autosave_for(target.id),
                Some((_, Some(_)))
            ) {
                skipped.push(target.name);
            } else {
                targets.push(target);
            }
        }
        let had_skipped = !skipped.is_empty();
        if skipped.len() == 1 {
            self.core.messages.note(format!(
                "Auto Sync: {} not changed: its earlier edit is not saved yet",
                skipped[0]
            ));
        } else if !skipped.is_empty() {
            self.core.messages.note(format!(
                "Auto Sync: {} photos not changed: earlier edits not saved yet ({})",
                skipped.len(),
                skipped.join(", ")
            ));
        }
        if targets.is_empty() {
            self.mark_edits_coming();
            return;
        }
        let progress = Arc::new(
            BatchProgress::new(change.name(), targets.len())
                .with_photos(targets.iter().map(|t| t.id).collect()),
        );
        let work = progress.clone();
        let (tx, result) = mpsc::channel();
        let ctx = self.context.clone();
        #[cfg(test)]
        let gate = self.auto_sync.gate.clone();
        #[cfg(test)]
        {
            self.auto_sync.started += 1;
        }
        let worker = std::thread::spawn(move || {
            #[cfg(test)]
            if let Some(gate) = gate {
                let _ = gate.lock().map(|g| g.recv());
            }
            // A panic (in Upright's analysis, say) still finishes the batch.
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                crate::catalog_environment::catalogs()
                    .open(&catalog)
                    .map(|mut c| {
                        crate::app::library::sync::synchronize(
                            &mut c,
                            Some(&source),
                            &change,
                            &targets,
                            &defaults,
                            &decoding,
                            &work,
                        )
                    })
            }));
            let _ = tx.send(crate::app::library::sync::finished(
                outcome, &change, &catalog,
            ));
            ctx.request_repaint();
        });
        self.auto_sync.running = Some(Running {
            steps: waiting.steps,
            progress,
            started: Instant::now(),
            result,
            worker: Some(worker),
        });
        if had_skipped {
            self.mark_edits_coming();
        }
    }
    /// The photos a batch wrote: their Standard previews are built when the
    /// open photo is left, or at once when it was left already (another
    /// module shown while the batch ran).
    fn note_auto_synced(&mut self, catalog: &CatalogLocation, ids: &[PhotoId]) {
        if ids.is_empty() {
            return;
        }
        if self.core.module != Module::Develop {
            self.refresh_left_previews(ids);
            return;
        }
        match &mut self.auto_sync.written {
            Some((written, set)) if written == catalog => set.extend(ids),
            written => *written = Some((catalog.clone(), ids.iter().copied().collect())),
        }
    }
    /// A finished batch: the photos it wrote show their new edits, the steps it
    /// carried become one undo command with it, and only a photo it could not
    /// write is mentioned.
    fn auto_synced(&mut self, result: SyncResult) {
        let Some(running) = self.auto_sync.running.take() else {
            return;
        };
        // A result for a catalog no longer open must not reach this one.
        if self
            .core
            .library
            .as_ref()
            .map(|l| l.session.catalog().location())
            != Some(&result.catalog)
        {
            return;
        }
        let ids: Vec<PhotoId> = result.synced.iter().map(|e| e.id).collect();
        if let Some(library) = &mut self.core.library {
            library.edits_changed(ids.iter().copied());
        }
        self.refresh_previews(&ids);
        self.note_auto_synced(&result.catalog, &ids);
        self.reopen_synced(&ids);
        self.load_reference();
        if !result.synced.is_empty() {
            let command = Box::new(crate::app::library::sync::SyncCommand {
                sequence: crate::app::shell::undo::sequence(),
                change: result.change.clone(),
                edits: result.synced,
            });
            if let Err(command) = self.core.undo_log.attach_synced(&running.steps, command) {
                self.core
                    .undo_log
                    .push(crate::app::shell::undo::Command::Sync(command));
            }
        }
        for failure in &result.failed {
            self.core.messages.note(format!(
                "Auto Sync: {} not changed: {}",
                failure.name, failure.reason
            ));
        }
        // A mask that arrived on other photos, left them or couldn't go is
        // said quietly, in the status line: the photos changed in a way their
        // sliders don't show.
        let masks = result.masks.noteworthy().sentences(true);
        if !masks.is_empty() {
            self.core
                .messages
                .note(format!("Auto Sync: {}", masks.join(" · ")));
        }
    }
}

#[cfg(test)]
#[path = "auto_sync_tests.rs"]
pub(in crate::app) mod tests;
