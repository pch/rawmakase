//! Batch edits of the selected photos, each one change that one Undo reverses.
//!
//! Sync Settings and Match Total Exposures take one photo's settings onto the other
//! photos selected with it. In Develop the source is the open photo; in the Library it
//! is the active photo of the selection, as Lightroom's most-selected photo. Each
//! target's settings are worked out for its own camera (see `model::settings_groups`).
//!
//! Auto Settings, Auto Negative Levels and a Develop preset have no source: they
//! apply to every selected photo, measured on each as Develop measures the open
//! photo.
//!
//! Every batch runs off the UI thread, reports its progress and can be cancelled
//! until it starts saving (see [`BatchProgress`]).
use crate::app::develop::settings_transfer_state::Settings;
use crate::edit_session::history::History;
use crate::model::recipe::Recipe;
#[cfg(test)]
use crate::model::settings_groups::GroupSelection;
use crate::model::settings_groups::MaskReport;
use crate::{
    catalog::{
        Catalog, CatalogLocation, EditChange, EditToSave, HistoryUpdate, PhotoId, SavedHistory,
    },
    edits::{self, Origin},
    export_settings::ExportOptions,
    model::settings_groups::{self, Source, Target},
    raw_defaults::DevelopDefaults,
};
use anyhow::{Context, Result};
use rawmakase_cancel::Cancel;
use std::path::PathBuf;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

#[path = "sync_masks.rs"]
mod sync_masks;
pub use sync_masks::{BatchMaskClient, BatchMaskHost};

/// A photo settings are synchronized to.
#[derive(Clone, Debug)]
pub struct SyncTarget {
    pub id: PhotoId,
    pub path: PathBuf,
    pub name: String,
}

/// Where a Sync's settings come from.
#[derive(Clone, Debug)]
pub enum SyncSource {
    /// Settings in hand: the open photo's as Develop shows them, or those Copy
    /// took, for Paste.
    Open(Box<Settings>),
    /// A photo not open in Develop: its edit as Develop would open it with, worked
    /// out with the targets'.
    Photo(SyncTarget),
}

pub use super::undo_commands::{
    AutoSyncChange, BatchChange, BatchPreset, EditBefore, ProposedSettings, SyncFailure, SyncNote,
    SyncResult, Synced,
};
pub use super::undo_commands::{ProposalOutcome, ProposedOutcome, SyncCommand};

/// How a batch decodes a photo it measures: in full, with the demosaic Develop
/// uses, from the decode cache when it has the photo (which a batch never fills),
/// so each photo is measured on the image Develop measures.
#[derive(Clone)]
pub struct Decoding {
    pub demosaic: crate::camera_data::Demosaic,
    pub cache: Option<crate::decode_cache::DecodeCache>,
    /// What each photo is opened with and its edit resolved among.
    pub libraries: crate::libraries::Libraries,
}
#[cfg(test)]
impl Default for Decoding {
    /// No cache and no installed library: what the tests decode with.
    fn default() -> Self {
        Self {
            demosaic: Default::default(),
            cache: None,
            libraries: crate::libraries::Libraries {
                profiles: crate::camera_profiles::ProfileLibrary::none(),
                ..Default::default()
            },
        }
    }
}

pub use super::batch_progress::{BatchProgress, BatchStage};

/// Which edits an undo or redo of a Sync writes back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncSide {
    Before,
    After,
}

/// The new edits of `targets`, prepared photo by photo and saved in one transaction.
/// A photo that cannot be prepared (offline, changed since its edit was saved) is
/// reported and left out; if saving fails, nothing is saved (a source's new negatives
/// are saved apart from this rule, by [`save_unedited`]). A source whose settings
/// can't be read changes nothing, nor does a batch cancelled before it saves.
/// `source` is the photo a change that has one ([`BatchChange::has_source`]) takes
/// its settings from.
pub fn synchronize(
    catalog: &mut Catalog,
    source: Option<&SyncSource>,
    change: &BatchChange,
    targets: &[SyncTarget],
    defaults: &DevelopDefaults,
    decoding: &Decoding,
    progress: &BatchProgress,
) -> SyncResult {
    synchronize_with(
        catalog, source, change, targets, defaults, decoding, progress, None,
    )
}

/// Like [`synchronize`], with an optional [`BatchMaskClient`] to generate
/// automatic AI masks (`Subject`, `Sky`, `Background`) on target photos that
/// do not yet have one.
#[allow(clippy::too_many_arguments)]
pub fn synchronize_with(
    catalog: &mut Catalog,
    source: Option<&SyncSource>,
    change: &BatchChange,
    targets: &[SyncTarget],
    defaults: &DevelopDefaults,
    decoding: &Decoding,
    progress: &BatchProgress,
    masks: Option<&BatchMaskClient>,
) -> SyncResult {
    let mut result = SyncResult {
        change: change.clone(),
        catalog: catalog.location().clone(),
        synced: Vec::new(),
        failed: Vec::new(),
        notes: Vec::new(),
        masks: Default::default(),
        cancelled: false,
    };
    let read;
    let source = match source {
        _ if !change.has_source() => None,
        None => {
            result.failed.push(SyncFailure {
                name: change.name(),
                reason: "there is no photo to take its settings from".into(),
            });
            return result;
        }
        Some(SyncSource::Open(settings)) => Some(settings.as_ref()),
        Some(SyncSource::Photo(photo)) => {
            match photo_settings(catalog, photo, defaults, &decoding.libraries) {
                Ok((settings, warnings)) => {
                    result
                        .notes
                        .extend(warnings.into_iter().map(|note| SyncNote {
                            name: photo.name.clone(),
                            note,
                        }));
                    read = settings;
                    Some(&read)
                }
                Err(e) => {
                    result.failed.push(SyncFailure {
                        name: photo.name.clone(),
                        reason: format!("its settings can't be read to sync from: {e:#}"),
                    });
                    return result;
                }
            }
        }
    };
    // Matching to a photo without aperture, shutter speed and ISO means nothing.
    if *change == BatchChange::MatchTotalExposures
        && source.is_some_and(|source| capture_stops(&source.metadata).is_none())
    {
        result.failed.push(SyncFailure {
            name: "Match Total Exposures".into(),
            reason: "the source photo has no aperture, shutter speed or ISO".into(),
        });
        return result;
    }
    let cancelled = |mut result: SyncResult| {
        result.cancelled = true;
        result.failed.clear();
        result.notes.clear();
        result.masks = Default::default();
        result
    };
    if progress.cancelled() {
        return cancelled(result);
    }
    let cancel = Cancel::new(&progress.stop);
    // The edits a source's negatives were found without, to save over nothing
    // newer (see `save_unedited`).
    let mut unedited = std::collections::HashMap::new();
    let raw_outcomes: Vec<Option<Result<PreparedWithoutHistory>>> = {
        let records: Vec<Result<edits::EditRecord>> = targets
            .iter()
            .map(|target| catalog.edit_record(target.id))
            .collect();
        if matches!(change, BatchChange::ConvertNegative(_)) {
            for (target, record) in targets.iter().zip(&records) {
                if let Ok(record) = record {
                    unedited.insert(target.id, record.clone());
                }
            }
        }
        if targets.len() <= 1 || progress.serial() || change.measures_photo() {
            let mut out = Vec::with_capacity(targets.len());
            for (target, record) in targets.iter().zip(records) {
                if progress.cancelled() {
                    return cancelled(result);
                }
                progress.preparing(&target.name);
                let prepared = record.and_then(|record| {
                    prepare_record(
                        &record, source, change, target, defaults, decoding, None, masks, cancel,
                    )
                });
                out.push(Some(prepared));
                progress.prepared();
            }
            out
        } else {
            let slots: Vec<Mutex<Option<Result<PreparedWithoutHistory>>>> =
                (0..targets.len()).map(|_| Mutex::new(None)).collect();
            let decode_gate = Mutex::new(());
            let next = AtomicUsize::new(0);
            let workers = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1)
                .clamp(1, 8)
                .min(targets.len());
            std::thread::scope(|scope| {
                for _ in 0..workers {
                    scope.spawn(|| {
                        loop {
                            if progress.cancelled() {
                                break;
                            }
                            let index = next.fetch_add(1, Ordering::Relaxed);
                            if index >= targets.len() {
                                break;
                            }
                            let target = &targets[index];
                            progress.preparing(&target.name);
                            let prepared = match &records[index] {
                                Ok(record) => prepare_record(
                                    record,
                                    source,
                                    change,
                                    target,
                                    defaults,
                                    decoding,
                                    Some(&decode_gate),
                                    masks,
                                    cancel,
                                ),
                                Err(e) => Err(anyhow::anyhow!("{e:#}")),
                            };
                            if let Ok(mut slot) = slots[index].lock() {
                                *slot = Some(prepared);
                            }
                            progress.prepared();
                        }
                    });
                }
            });
            if progress.cancelled() {
                return cancelled(result);
            }
            slots
                .into_iter()
                .map(|slot| slot.into_inner().ok().flatten())
                .collect()
        }
    };
    let mut prepared = Vec::new();
    for (target, outcome) in targets.iter().zip(raw_outcomes) {
        if progress.cancelled() {
            return cancelled(result);
        }
        let Some(outcome) = outcome else {
            continue;
        };
        match outcome.and_then(|p| finish_prepared(catalog, change, p)) {
            Ok(p) => {
                result.notes.extend(p.notes.iter().map(|note| SyncNote {
                    name: target.name.clone(),
                    note: note.clone(),
                }));
                // A photo the batch writes is counted once written, below.
                match p.edit {
                    Some(edit) => prepared.push(edit),
                    None => result.masks.add(&p.masks),
                }
            }
            Err(e) => result.failed.push(SyncFailure {
                name: target.name.clone(),
                reason: format!("{e:#}"),
            }),
        }
    }
    // A file replaced since it was read gets nothing: its settings were worked out
    // for the file that was there.
    let (mut prepared, replaced): (Vec<_>, Vec<_>) = prepared.into_iter().partition(|p| {
        crate::storage::Identity::read(&p.synced.path)
            .is_ok_and(|now| now.same_photo(&p.synced.identity))
    });
    result.failed.extend(replaced.iter().map(|p| SyncFailure {
        name: p.name.clone(),
        reason: "the file changed during the Sync".into(),
    }));
    // Cancel is checked once more right before saving; once saving starts, it is
    // too late to cancel and the outcome is the save's.
    if !progress.begin_saving() {
        return cancelled(result);
    }
    // Collect batch-wide generator warnings (e.g. missing model pack) once
    // preparation finished without cancellation, even if the photo that first
    // hit them failed History/identity checks.
    if let Some(client) = masks {
        for note in client.take_notes() {
            result.notes.push(SyncNote {
                name: change.name(),
                note,
            });
        }
    }
    if matches!(change, BatchChange::ConvertNegative(_)) {
        save_unedited(catalog, prepared, &unedited, &mut result);
        return result;
    }
    // Publish newly generated mask rasters into the global asset store only now
    // that cancellation and file-identity checks have passed and these edits are
    // about to be written. Track newly inserted entries with their publish token
    // so a failed save discards them only if no concurrent edit also claimed the
    // same content ID. Each ID is published once: publishing it again for a
    // second photo with the same raster would move its token on, and the
    // failed save would then keep the entry it inserted.
    let mut seen = std::collections::HashSet::new();
    let mut published = Vec::new();
    for p in &mut prepared {
        for asset in p.pending_assets.drain(..) {
            if !seen.insert(asset.id().to_string()) {
                continue;
            }
            let (id, token) = crate::storage::mask_assets::publish_tracked(asset);
            if let Some(token) = token {
                published.push((id, token));
            }
        }
    }
    let edits: Vec<EditToSave> = prepared.iter().map(PreparedEdit::to_save).collect();
    match catalog.save_edits(&edits) {
        Ok(()) => {
            for p in &prepared {
                result.masks.add(&p.masks);
            }
            result.synced = prepared.into_iter().map(|p| p.synced).collect();
        }
        Err(e) => {
            for (id, token) in &published {
                crate::storage::mask_assets::discard_tracked(id, *token);
            }
            result.failed.extend(prepared.iter().map(|p| SyncFailure {
                name: p.name.clone(),
                reason: format!("{e:#}"),
            }));
        }
    }
    result
}

/// Saves `prepared`, the conversions of a source's new negatives, on the photos
/// whose edit is still the one in `read`, which they were worked out from: the
/// user didn't ask for this change, so an edit another window saved meanwhile
/// stays, and the photo is reported. Each write is conditional on the photo's
/// fingerprint ([`Catalog::change_edits_if`]). That covers its metadata too, which
/// the Library may still be reading for a new photo, so a photo that moved is
/// looked at again.
fn save_unedited(
    catalog: &mut Catalog,
    prepared: Vec<PreparedEdit>,
    read: &std::collections::HashMap<PhotoId, edits::EditRecord>,
    result: &mut SyncResult,
) {
    const TRIES: usize = 5;
    let failure = |p: &PreparedEdit, reason: String| SyncFailure {
        name: p.name.clone(),
        reason,
    };
    let mut left = prepared;
    for _ in 0..TRIES {
        let mut still = Vec::new();
        for p in left {
            let id = p.synced.id;
            // The fingerprint first: an edit saved after it is seen by the write.
            let now = catalog.photo_fingerprint(id).and_then(|print| {
                // None once the photo is gone, and its record with it.
                print
                    .map(|print| Ok((print, catalog.edit_record(id)?)))
                    .transpose()
            });
            match now {
                Ok(Some((print, now))) if read.get(&id).is_some_and(|was| same_edit(was, &now)) => {
                    still.push((print, p));
                }
                Ok(_) => result.failed.push(failure(
                    &p,
                    "it was edited or removed during the conversion".into(),
                )),
                Err(e) => result.failed.push(failure(&p, format!("{e:#}"))),
            }
        }
        if still.is_empty() {
            return;
        }
        let saves: Vec<EditToSave> = still.iter().map(|(_, p)| p.to_save()).collect();
        let changes: Vec<(&str, EditChange)> = still
            .iter()
            .zip(&saves)
            .map(|((print, _), save)| (print.as_str(), EditChange::Save(save)))
            .collect();
        let written = catalog.change_edits_if(&changes, &|| true);
        drop(changes);
        drop(saves);
        left = Vec::new();
        match written {
            Ok(written) => {
                for ((_, p), written) in still.into_iter().zip(written.unwrap_or_default()) {
                    match written {
                        crate::catalog::Conditional::Written => result.synced.push(p.synced),
                        crate::catalog::Conditional::Moved => left.push(p),
                    }
                }
            }
            Err(e) => {
                let failed = still.iter().map(|(_, p)| failure(p, format!("{e:#}")));
                result.failed.extend(failed);
            }
        }
    }
    let failed = left
        .iter()
        .map(|p| failure(p, "it kept changing during the conversion".into()));
    result.failed.extend(failed);
}

/// Whether two reads of a photo's record hold the same edit, its own or
/// Lightroom's.
fn same_edit(was: &edits::EditRecord, now: &edits::EditRecord) -> bool {
    (&was.recipe, &was.local, &was.lightroom, was.orientation)
        == (&now.recipe, &now.local, &now.lightroom, now.orientation)
}

/// One photo of an extension's proposal, as the worker applies it: the
/// photo, the catalog fingerprint and file it was read with, and its change.
pub struct ProposedPhoto {
    pub target: SyncTarget,
    pub expected: String,
    pub identity: crate::storage::Identity,
    pub change: BatchChange,
}

/// Applies an extension's proposal to `photos`, none of them open in Develop
/// (the caller saved the open one first and passes it as any other), as a
/// batch applies a change: off the UI thread, photo by photo, then written
/// in one transaction.
///
/// The cheap checks come first: a photo whose catalog fingerprint or file is
/// no longer the one it was read with is [`ProposedOutcome::Moved`] before
/// any file is opened. `progress` is the proposal's cancel, taken between
/// photos and inside their decodes; a cancel leaves every photo unchanged.
/// The write is [`Catalog::change_edits_if`]: inside its transaction the
/// proposal must still be admitted (`progress` moves to saving, so a cancel
/// from then on is too late, and `deadline` hasn't passed) and each photo
/// must still have its fingerprint. Not admitted, nothing is written.
pub fn apply_proposal(
    catalog: &mut Catalog,
    photos: &[ProposedPhoto],
    defaults: &DevelopDefaults,
    decoding: &Decoding,
    progress: &BatchProgress,
    deadline: Option<std::time::Instant>,
) -> ProposalOutcome {
    let refused = || ProposalOutcome {
        admitted: false,
        photos: Vec::new(),
    };
    let mut outcomes = Vec::new();
    let mut still = Vec::new();
    for (index, photo) in photos.iter().enumerate() {
        if progress.cancelled() {
            return refused();
        }
        let same = catalog
            .photo_fingerprint(photo.target.id)
            .ok()
            .flatten()
            .is_some_and(|now| now == photo.expected)
            && crate::storage::Identity::read(&photo.target.path)
                .is_ok_and(|now| now.same_photo(&photo.identity));
        if same {
            still.push((index, photo));
        } else {
            outcomes.push((index, ProposedOutcome::Moved));
        }
    }
    let mut prepared = Vec::new();
    for (index, photo) in still {
        if progress.cancelled() {
            return refused();
        }
        progress.preparing(&photo.target.name);
        match prepare(
            catalog,
            None,
            &photo.change,
            &photo.target,
            defaults,
            decoding,
            Cancel::new(&progress.stop),
        ) {
            Ok(Prepared { edit: None, .. }) => {
                outcomes.push((index, ProposedOutcome::Applied(None)));
            }
            Ok(Prepared {
                edit: Some(edit), ..
            }) => {
                if edit.synced.identity.same_photo(&photo.identity) {
                    prepared.push((index, photo, edit));
                } else {
                    outcomes.push((index, ProposedOutcome::Moved));
                }
            }
            // A decode stopped by the cancel is the cancel, not a failure.
            Err(_) if progress.cancelled() => return refused(),
            Err(e) => outcomes.push((index, ProposedOutcome::Failed(format!("{e:#}")))),
        }
        progress.prepared();
    }
    // A file replaced while its settings were worked out gets nothing, as in
    // a Sync.
    let (prepared, replaced): (Vec<_>, Vec<_>) = prepared.into_iter().partition(|(_, _, p)| {
        crate::storage::Identity::read(&p.synced.path)
            .is_ok_and(|now| now.same_photo(&p.synced.identity))
    });
    outcomes.extend(
        replaced
            .into_iter()
            .map(|(index, _, _)| (index, ProposedOutcome::Moved)),
    );
    // Asked inside the write transaction. `begin_saving` is where the
    // proposal and its cancellation race: whichever comes first wins, and
    // the write is never retried, so it is asked once.
    let admitted = || {
        (progress.begin_saving() || progress.stage() == BatchStage::Saving)
            && deadline.is_none_or(|d| std::time::Instant::now() < d)
    };
    if prepared.is_empty() {
        if !admitted() {
            return refused();
        }
    } else {
        let saves: Vec<EditToSave> = prepared.iter().map(|(_, _, p)| p.to_save()).collect();
        let changes: Vec<(&str, EditChange)> = prepared
            .iter()
            .zip(&saves)
            .map(|((_, photo, _), save)| (photo.expected.as_str(), EditChange::Save(save)))
            .collect();
        let written = catalog.change_edits_if(&changes, &admitted);
        drop(changes);
        drop(saves);
        match written {
            Ok(None) => return refused(),
            Ok(Some(written)) => {
                for ((index, _, p), written) in prepared.into_iter().zip(written) {
                    outcomes.push((
                        index,
                        match written {
                            crate::catalog::Conditional::Written => {
                                ProposedOutcome::Applied(Some(Box::new(p.synced)))
                            }
                            crate::catalog::Conditional::Moved => ProposedOutcome::Moved,
                        },
                    ));
                }
            }
            Err(e) => outcomes.extend(
                prepared
                    .into_iter()
                    .map(|(index, _, _)| (index, ProposedOutcome::Failed(format!("{e:#}")))),
            ),
        }
    }
    outcomes.sort_by_key(|(index, _)| *index);
    ProposalOutcome {
        admitted: true,
        photos: outcomes,
    }
}

/// A target's new edit, ready to save.
struct PreparedEdit {
    synced: Synced,
    name: String,
    export: ExportOptions,
    /// What became of the masks sent to it.
    masks: Vec<MaskReport>,
    /// Newly generated mask rasters referenced by `synced.after`, kept local
    /// until `save_edits` is about to commit.
    pending_assets: Vec<crate::storage::mask_assets::Prepared>,
}
impl PreparedEdit {
    fn to_save(&self) -> EditToSave<'_> {
        EditToSave {
            id: self.synced.id,
            original: (&self.synced.path).into(),
            source: &self.synced.identity,
            recipe: &self.synced.after,
            export: &self.export,
            history: HistoryUpdate::Replace(&self.synced.history),
        }
    }
}

/// A target's new edit (`None` when the Sync changes nothing on it), and what could
/// not be applied as asked.
struct Prepared {
    edit: Option<PreparedEdit>,
    notes: Vec<String>,
    /// What became of the masks sent, when it changes nothing; otherwise the
    /// edit's.
    masks: Vec<MaskReport>,
}

/// A target as it was opened, decoded in full the first time a setting measures it.
struct Opened {
    path: PathBuf,
    opened: Option<crate::photo::Opened>,
    image: Option<crate::camera_data::CameraImage>,
}
impl Opened {
    fn image(
        &mut self,
        decoding: &Decoding,
        cancel: Cancel<'_>,
    ) -> Result<&crate::camera_data::CameraImage> {
        if self.image.is_none() {
            // Only its metadata may have been read so far.
            let opened = match self.opened.take() {
                Some(opened) => opened,
                None => crate::photo::open_source(&self.path, &decoding.libraries.lenses, cancel)?,
            };
            let image = match opened {
                crate::photo::Opened::Raw(raw) => match &decoding.cache {
                    Some(cache) => {
                        let full = crate::decode::FullSize::with_cache(
                            &self.path,
                            decoding.demosaic,
                            cache.clone(),
                        );
                        match full.cached(&raw.metadata) {
                            Some(image) => image,
                            None => {
                                full.decode(raw, crate::decode::DecodePolicy::Export, cancel)?
                            }
                        }
                    }
                    None => {
                        raw.develop(crate::camera_data::Decode::full(decoding.demosaic), cancel)?
                    }
                },
                crate::photo::Opened::Rendered(image) => image,
            };
            self.image = Some(image);
        }
        self.image.as_ref().context("the photo is not decoded")
    }
}

/// A target's new edit before its History is loaded from the catalog.
struct PreparedEditWithoutHistory {
    id: PhotoId,
    path: PathBuf,
    before: EditBefore,
    after: Recipe,
    identity: crate::storage::Identity,
    name: String,
    export: ExportOptions,
    pending_assets: Vec<crate::storage::mask_assets::Prepared>,
}

/// [`Prepared`] before loading History from the catalog, so it can run off the
/// catalog's connection in parallel across targets.
struct PreparedWithoutHistory {
    edit: Option<PreparedEditWithoutHistory>,
    notes: Vec<String>,
    masks: Vec<MaskReport>,
}

fn prepare(
    catalog: &Catalog,
    source: Option<&Settings>,
    change: &BatchChange,
    target: &SyncTarget,
    defaults: &DevelopDefaults,
    decoding: &Decoding,
    cancel: Cancel<'_>,
) -> Result<Prepared> {
    let record = catalog.edit_record(target.id)?;
    let prepared = prepare_record(
        &record, source, change, target, defaults, decoding, None, None, cancel,
    )?;
    finish_prepared(catalog, change, prepared)
}

fn finish_prepared(
    catalog: &Catalog,
    change: &BatchChange,
    prepared: PreparedWithoutHistory,
) -> Result<Prepared> {
    let Some(edit) = prepared.edit else {
        return Ok(Prepared {
            edit: None,
            notes: prepared.notes,
            masks: prepared.masks,
        });
    };
    let before_recipe = edit.before.recipe().clone();
    // A History this release can't read is not replaced.
    let saved = catalog
        .load_history(edit.id)
        .readable()?
        .unwrap_or_else(|| SavedHistory {
            origin: before_recipe.clone(),
            steps: Vec::new(),
            applied: 0,
        });
    let history_before = saved.clone();
    let mut history = History::restored(saved, &before_recipe);
    let mut current = before_recipe;
    history.set(&edit.after, &mut current, change.step());
    Ok(Prepared {
        edit: Some(PreparedEdit {
            synced: Synced {
                id: edit.id,
                path: edit.path,
                before: edit.before,
                after: edit.after,
                history: history.saved(&current),
                history_before,
                identity: edit.identity,
            },
            name: edit.name,
            export: edit.export,
            masks: prepared.masks,
            pending_assets: edit.pending_assets,
        }),
        notes: prepared.notes,
        masks: Vec::new(),
    })
}

#[allow(clippy::too_many_arguments)]
fn prepare_record(
    record: &edits::EditRecord,
    source: Option<&Settings>,
    change: &BatchChange,
    target: &SyncTarget,
    defaults: &DevelopDefaults,
    decoding: &Decoding,
    decode_gate: Option<&Mutex<()>>,
    masks: Option<&BatchMaskClient>,
    cancel: Cancel<'_>,
) -> Result<PreparedWithoutHistory> {
    // Read first, so a file replaced while its settings are worked out is noticed.
    let identity = crate::storage::Identity::read(&target.path)?;
    // A saved edit already holds its recipe and export settings; only an edit
    // that falls back to Lightroom/defaults, or a change that depends on the
    // target's camera or profiles, needs to read the file's header or profiles.
    let saved_edit = record.saved_for(&identity)?;
    let (needs_metadata, needs_profiles) = match (&saved_edit, change) {
        (None, _) => (true, true),
        (Some(_), BatchChange::Settings(groups) | BatchChange::Paste(groups)) => (
            groups.needs_target_metadata(),
            groups.needs_target_profiles(),
        ),
        (Some(_), BatchChange::AutoSync(c)) if c.measure.is_none() => (
            c.groups.needs_target_metadata(),
            c.groups.needs_target_profiles(),
        ),
        (
            Some(_),
            BatchChange::AutoSync(_)
            | BatchChange::AutoSettings
            | BatchChange::NegativeLevels
            | BatchChange::ConvertNegative(_)
            | BatchChange::Turn(_),
        ) => (false, false),
        (
            Some(_),
            BatchChange::MatchTotalExposures
            | BatchChange::Proposed(_)
            | BatchChange::ApplyAspectMarker,
        ) => (true, false),
        (Some(_), BatchChange::Preset(_)) => (true, true),
    };
    // A proposal, a Sync, Match Total Exposures or a turn sets settings and
    // measures nothing: a file's header is all it reads, unless an Upright or
    // Straighten Auto has to be analysed.
    let sets_only = match change {
        BatchChange::Proposed(_)
        | BatchChange::Settings(_)
        | BatchChange::Paste(_)
        | BatchChange::Turn(_)
        | BatchChange::MatchTotalExposures
        | BatchChange::ApplyAspectMarker => true,
        BatchChange::AutoSync(c) => c.measure.is_none(),
        _ => false,
    };
    let (metadata, opened) = if needs_metadata {
        let header = sets_only
            .then(|| crate::photo::source_metadata(&target.path, &decoding.libraries.lenses).ok())
            .flatten();
        match header {
            Some(metadata) => (metadata, None),
            None => {
                // Serialize full-file opens/decodes across parallel workers and
                // release any decoded pixels before dropping the gate when only
                // metadata is needed, bounding peak memory to one decode at a time.
                let _decode =
                    decode_gate.map(|gate| gate.lock().unwrap_or_else(|e| e.into_inner()));
                cancel.check("Batch cancelled")?;
                let opened =
                    crate::photo::open_source(&target.path, &decoding.libraries.lenses, cancel)
                        .with_context(|| format!("{} can't be read", target.name))?;
                let metadata = opened.metadata().clone();
                if decode_gate.is_some() {
                    drop(opened);
                    (metadata, None)
                } else {
                    (metadata, Some(opened))
                }
            }
        }
    } else {
        (crate::camera_data::Metadata::default(), None)
    };
    let mut photo = Opened {
        path: target.path.clone(),
        opened,
        image: None,
    };
    // Skip unmarked photos before loading camera profiles, fitting a Camera
    // Look, or resolving Lightroom edits.
    if *change == BatchChange::ApplyAspectMarker && metadata.aspect_marker_crop().is_none() {
        return Ok(PreparedWithoutHistory {
            edit: None,
            notes: Vec::new(),
            masks: Vec::new(),
        });
    }
    let profiles = if needs_profiles {
        let (profiles, _) = decoding.libraries.profiles.installed(&metadata);
        // An uncached Camera Look fit for a camera without a color matrix reads
        // and decodes the RAW; serialize it under `decode_gate` with other
        // full-file decodes so peak memory stays bounded.
        let _decode = (crate::camera_profiles::fitted::eligibility(&metadata, &profiles)
            == crate::camera_profiles::fitted::Eligibility::Absent)
            .then(|| decode_gate.map(|gate| gate.lock().unwrap_or_else(|e| e.into_inner())));
        if _decode.is_some() {
            cancel.check("Batch cancelled")?;
        }
        crate::camera_look::with_default(
            &target.path,
            &decoding.libraries.lenses,
            &decoding.libraries.fits,
            &metadata,
            profiles,
            cancel,
        )
    } else {
        Vec::new()
    };
    // Whether the photo starts from the defaults alone: it has no saved edit, and
    // no sidecar brought it Lightroom's settings.
    let mut from_defaults = false;
    let (before, export, starting_warnings) = match saved_edit {
        Some(saved) => (
            EditBefore::Saved(Box::new(saved.recipe)),
            saved.export,
            Vec::new(),
        ),
        None => {
            let resolved = edits::resolve(record, &target.path, &metadata, &profiles, defaults)?;
            from_defaults = resolved.origin == Origin::Defaults;
            let warnings = starting_warnings(resolved.origin, resolved.warnings);
            let before = match resolved.origin {
                Origin::Saved => EditBefore::Saved(Box::new(resolved.recipe)),
                _ => EditBefore::None {
                    starting: Box::new(resolved.recipe),
                },
            };
            (before, resolved.export, warnings)
        }
    };
    // Auto Negative Levels has nothing to measure on a photo without a conversion:
    // it is left as it is, and not decoded.
    if *change == BatchChange::NegativeLevels && before.recipe().negative.is_none() {
        return Ok(PreparedWithoutHistory {
            edit: None,
            notes: Vec::new(),
            masks: Vec::new(),
        });
    }
    // A source's new negative is converted only while nothing has edited it: an
    // edit it came with (a saved one, a sidecar's) or defaults that already convert
    // it are someone's choice, and stay. Such a photo's pixels are not decoded.
    if matches!(change, BatchChange::ConvertNegative(_))
        && (!from_defaults || before.recipe().negative.is_some())
    {
        return Ok(PreparedWithoutHistory {
            edit: None,
            notes: Vec::new(),
            masks: Vec::new(),
        });
    }
    // Camera Aspect Marker leaves unmarked photos and any photo that already
    // carries a manual crop or straighten angle untouched.
    if *change == BatchChange::ApplyAspectMarker {
        let cur = before.recipe();
        let uncropped =
            cur.crop == [0., 0., 1., 1.] && cur.straighten == 0. && !cur.straighten_pending();
        if !uncropped || metadata.aspect_marker_crop().is_none() {
            return Ok(PreparedWithoutHistory {
                edit: None,
                notes: Vec::new(),
                masks: Vec::new(),
            });
        }
    }
    let source = || source.context("there is no photo to take settings from");
    // A change that measures the photo measures it as Develop would: an Upright or
    // Straighten Auto the saved edit still had to analyse is analysed first, as
    // opening the photo does before its Auto can run. Undo still returns `before`.
    let measures = change.measures_photo();
    let mut start = before.recipe().clone();
    if measures && (start.upright.needs_analysis() || start.straighten_pending()) {
        crate::develop::upright::complete(&mut start, photo.image(decoding, cancel)?);
    }
    let mut pending_assets = Vec::new();
    let transferred = match change {
        BatchChange::Settings(groups) | BatchChange::Paste(groups) => {
            let source = source()?;
            let src = Source {
                recipe: &source.recipe,
                metadata: &source.metadata,
            };
            let mut generated = std::collections::BTreeMap::new();
            let mut gen_notes = Vec::new();
            let mut prepared_assets = Vec::new();
            if let Some(client) = masks {
                let needed =
                    settings_groups::needed_mask_features(src, before.recipe(), groups, &metadata);
                let mut runnable: Vec<_> =
                    needed.into_iter().filter(|&f| client.can_try(f)).collect();
                if !runnable.is_empty() {
                    let _decode =
                        decode_gate.map(|gate| gate.lock().unwrap_or_else(|e| e.into_inner()));
                    cancel.check("Batch cancelled")?;
                    // Recheck after acquiring decode_gate so a batch-wide
                    // failure recorded by an earlier worker skips decoding.
                    runnable.retain(|&f| client.can_try(f));
                    if !runnable.is_empty() {
                        match photo.image(decoding, cancel) {
                            Ok(image) => {
                                for feature in runnable {
                                    if !client.can_try(feature) {
                                        continue;
                                    }
                                    let mask = client.generate(feature, image, &start, cancel)?;
                                    if let Some(note) = mask.note {
                                        gen_notes.push(note);
                                    }
                                    if let Some(asset) = mask.asset {
                                        prepared_assets.push(asset);
                                    }
                                    generated.insert(feature, mask.raster);
                                }
                                // Release decoded pixels once the selection inputs have been rendered.
                                photo.image = None;
                            }
                            Err(e) => {
                                cancel.check("Batch cancelled")?;
                                gen_notes
                                    .push(format!("could not decode photo for AI mask: {e:#}"));
                            }
                        }
                    }
                }
            }
            let mut out = settings_groups::transfer_with(
                src,
                before.recipe(),
                groups,
                Target {
                    metadata: &metadata,
                    profiles: &profiles,
                },
                &decoding.libraries.lensfun,
                &generated,
            );
            // Keep only generated rasters actually referenced by the merged masks.
            let used_ids: std::collections::HashSet<&str> = out
                .recipe
                .masks
                .iter()
                .flat_map(|m| &m.components)
                .filter_map(|c| match &c.shape {
                    crate::model::masks::MaskShape::Bitmap(b) => Some(b.id.as_str()),
                    _ => None,
                })
                .collect();
            pending_assets = prepared_assets
                .into_iter()
                .filter(|a| used_ids.contains(a.id()))
                .collect();
            out.notes.extend(gen_notes);
            out
        }
        BatchChange::MatchTotalExposures => settings_groups::Transferred {
            recipe: crate::model::recipe::Recipe {
                exposure: matched_exposure(source()?, &metadata).with_context(|| {
                    format!("{} has no aperture, shutter speed or ISO", target.name)
                })?,
                ..before.recipe().clone()
            },
            notes: Vec::new(),
            masks: Vec::new(),
        },
        // Develop's Auto: the same estimate on the same image.
        BatchChange::AutoSettings => settings_groups::Transferred {
            recipe: crate::develop::auto_tone(photo.image(decoding, cancel)?, &start, cancel)?,
            notes: Vec::new(),
            masks: Vec::new(),
        },
        // The Negative panel's Auto: only the levels change. A frame it can't level
        // (blank or flat inside the crop) fails whole.
        BatchChange::NegativeLevels => {
            let mut recipe = start.clone();
            level_negative(photo.image(decoding, cancel)?, &mut recipe, cancel)?;
            settings_groups::Transferred {
                recipe,
                notes: Vec::new(),
                masks: Vec::new(),
            }
        }
        // The Negative panel's Film choice, then its Auto. A frame Auto can't level
        // (blank or flat inside the crop) keeps the conversion with its levels not
        // measured, as choosing the film alone leaves it, and says why.
        BatchChange::ConvertNegative(film) => {
            use crate::model::negative::FilmType;
            let film = film.unwrap_or(match metadata.monochrome {
                true => FilmType::BlackWhite,
                false => FilmType::Colour,
            });
            let mut recipe = start.clone();
            recipe.set_negative_film(Some(film));
            let mut notes = Vec::new();
            let image = photo.image(decoding, cancel)?;
            if let Err(e) = level_negative(image, &mut recipe, cancel) {
                cancel.check("Batch cancelled")?;
                notes.push(format!("levels not measured: {e:#}"));
            }
            settings_groups::Transferred {
                recipe,
                notes,
                masks: Vec::new(),
            }
        }
        BatchChange::AutoSync(c) => {
            use crate::app::worker::AutoKind;
            match c.measure {
                None => {
                    let source = source()?;
                    let mut t = settings_groups::transfer(
                        Source {
                            recipe: &source.recipe,
                            metadata: &source.metadata,
                        },
                        before.recipe(),
                        &c.groups,
                        Target {
                            metadata: &metadata,
                            profiles: &profiles,
                        },
                        &decoding.libraries.lensfun,
                    );
                    for panel in &c.switches {
                        t.recipe
                            .panels
                            .set(*panel, source.recipe.panels.state(*panel));
                    }
                    t
                }
                // Develop's Auto on this photo, of which only the groups the open
                // photo's Auto changed, and Synchronize chose, are taken.
                Some(kind) => {
                    let image = photo.image(decoding, cancel)?;
                    let mut recipe = match kind {
                        AutoKind::Settings => crate::develop::auto_tone(image, &start, cancel)?,
                        // That slider of this photo's Auto, set on its settings and
                        // nothing else: copying the other groups back would rewrite
                        // them (Spot Removal puts AI Remove patches last).
                        AutoKind::Slider(slider) => {
                            let auto = crate::develop::auto_tone(image, &start, cancel)?;
                            let mut recipe = start.clone();
                            slider.apply(&auto, &mut recipe);
                            recipe
                        }
                        AutoKind::WhiteBalance => {
                            let auto = crate::develop::auto_white_balance(image, &start, cancel)?;
                            let mut recipe = start.clone();
                            crate::app::develop::auto_kind::apply_white_balance(&auto, &mut recipe);
                            recipe
                        }
                        // Each frame's own levels, through its own conversion.
                        AutoKind::Negative => {
                            let mut recipe = start.clone();
                            level_negative(image, &mut recipe, cancel)?;
                            recipe
                        }
                    };
                    if !matches!(kind, AutoKind::Slider(_)) {
                        c.groups.complement().copy_as_set(&start, &mut recipe);
                    }
                    settings_groups::Transferred {
                        recipe,
                        notes: Vec::new(),
                        masks: Vec::new(),
                    }
                }
            }
        }
        // As a click in Develop applies it; decoded only to measure an Auto in it.
        BatchChange::Preset(p) => {
            let image = if p.preset.measures_photo() {
                Some(photo.image(decoding, cancel)?)
            } else {
                None
            };
            let measures = image.map(crate::develop::Measures);
            let applied = crate::presets::apply_to_photo(
                &p.preset,
                &start,
                &metadata,
                &profiles,
                measures
                    .as_ref()
                    .map(|m| m as &dyn crate::xmp::PhotoMeasures),
                &decoding.libraries.lensfun,
            )?;
            let mut notes: Vec<String> = applied
                .substitute
                .map(|used| format!("{} renders with {used}", p.name))
                .into_iter()
                .collect();
            notes.extend(applied.skipped.into_iter().map(|s| format!("skipped: {s}")));
            settings_groups::Transferred {
                recipe: applied.recipe,
                notes,
                masks: Vec::new(),
            }
        }
        BatchChange::Turn(turn) => {
            let mut recipe = before.recipe().clone();
            crate::model::orientation::turn(&mut recipe, *turn);
            settings_groups::Transferred {
                recipe,
                notes: Vec::new(),
                masks: Vec::new(),
            }
        }
        BatchChange::ApplyAspectMarker => {
            let mut recipe = before.recipe().clone();
            if let Some(marker_crop) = metadata.aspect_marker_crop() {
                recipe.crop = crate::model::orientation::turned_crop(marker_crop, recipe.rotation);
            }
            settings_groups::Transferred {
                recipe,
                notes: Vec::new(),
                masks: Vec::new(),
            }
        }
        // As `set` changes the open photo's settings (see `apply_open_settings`).
        BatchChange::Proposed(p) => {
            use crate::app::develop::ops::{Param, apply_param_batch};
            let settings: Vec<(Param, f32)> = p
                .settings
                .iter()
                .map(|(name, value)| {
                    Param::parse(name)
                        .map(|param| (param, *value))
                        .ok_or_else(|| anyhow::anyhow!("{name} is not a setting"))
                })
                .collect::<anyhow::Result<_>>()?;
            let mut recipe = start.clone();
            apply_param_batch(&mut recipe, &settings, None, 0, &p.name, Some(&metadata))
                .map_err(|e| anyhow::anyhow!("{}", e.message()))?;
            settings_groups::Transferred {
                recipe,
                notes: Vec::new(),
                masks: Vec::new(),
            }
        }
    };
    // What its starting edit could not bring along is said, as when it is opened.
    let mut notes = starting_warnings;
    notes.extend(transferred.notes);
    let masks = transferred.masks;
    let mut after = transferred.recipe;
    // As the same change made in Develop: one that only edits a switched-off panel
    // turns it on. The change is from the photo as analysed: an analysis landing is
    // not an edit.
    crate::model::edit::turn_on_edited_panel(&start, &mut after);
    // Upright's corrections and a Straighten Auto are measured on each photo; the
    // open photo's editor does it on Paste, and here the photo is developed for it.
    // Guided solves this photo's own guides beside that analysis.
    if after.upright.needs_analysis() || after.straighten_pending() {
        let _decode = decode_gate.map(|gate| gate.lock().unwrap_or_else(|e| e.into_inner()));
        cancel.check("Batch cancelled")?;
        let image = photo.image(decoding, cancel)?;
        if let Some(issue) = crate::develop::upright::complete(&mut after, image)
            && after.upright.mode == crate::model::transform::UprightMode::Guided
        {
            notes.push(issue.message().into());
        }
        if decode_gate.is_some() {
            photo.image = None;
        }
    }
    if after == *before.recipe() {
        return Ok(PreparedWithoutHistory {
            edit: None,
            notes,
            masks,
        });
    }
    Ok(PreparedWithoutHistory {
        edit: Some(PreparedEditWithoutHistory {
            id: target.id,
            path: target.path.clone(),
            before,
            after,
            identity,
            name: target.name.clone(),
            export,
            pending_assets,
        }),
        notes,
        masks,
    })
}

/// The Negative panel's Auto measured on `image` through `recipe`'s own conversion
/// and crop, as Develop measures the open photo, with only the levels it sets
/// (`dmin`, `dmax`) taken onto `recipe`: the film and a picked base stay, the levels
/// moved onto that base by [`crate::model::negative::NegativeConversion::with_base`].
/// Fails, changing nothing, where Auto does: no conversion, a blank or flat frame, or
/// a cancel.
fn level_negative(
    image: &crate::camera_data::CameraImage,
    recipe: &mut Recipe,
    cancel: Cancel<'_>,
) -> Result<()> {
    let auto = Recipe {
        negative: Some(crate::develop::auto_negative(image, recipe, cancel)?.conversion),
        ..recipe.clone()
    };
    crate::app::develop::auto_kind::apply_negative_levels(&auto, recipe);
    Ok(())
}

/// The settings of `photo`, a photo not open, as Develop would open it with (see
/// `edits::resolve`), and what its starting edit could not bring along. An edit that
/// is protected (its file changed) or can't be read is an error, never the defaults.
fn photo_settings(
    catalog: &Catalog,
    photo: &SyncTarget,
    defaults: &DevelopDefaults,
    libraries: &crate::libraries::Libraries,
) -> Result<(Settings, Vec<String>)> {
    let metadata = match crate::photo::source_metadata(&photo.path, &libraries.lenses) {
        Ok(metadata) => metadata,
        Err(_) => crate::photo::open_source(&photo.path, &libraries.lenses, Cancel::NEVER)
            .with_context(|| format!("{} can't be read", photo.name))?
            .metadata()
            .clone(),
    };
    let record = catalog.edit_record(photo.id)?;
    if let Some(saved) = record.saved(&photo.path)? {
        return Ok((
            Settings {
                recipe: saved.recipe,
                metadata,
            },
            Vec::new(),
        ));
    }
    let (profiles, _) = libraries.profiles.installed(&metadata);
    let profiles = crate::camera_look::with_default(
        &photo.path,
        &libraries.lenses,
        &libraries.fits,
        &metadata,
        profiles,
        Cancel::NEVER,
    );
    let resolved = edits::resolve(&record, &photo.path, &metadata, &profiles, defaults)?;
    let warnings = starting_warnings(resolved.origin, resolved.warnings);
    Ok((
        Settings {
            recipe: resolved.recipe,
            metadata,
        },
        warnings,
    ))
}

/// The settings `target`, a photo not open, starts from as a proposal sees it
/// ([`prepare`], and Develop opening it: `edits::resolve`): its saved edit as
/// it is, else its Lightroom edit or the raw defaults worked out for its file,
/// of which a RAW's header is all that is read. What an extension reads of a
/// photo not open. An edit that is protected or can't be read is an error,
/// never the defaults.
pub fn starting_recipe(
    catalog: &Catalog,
    target: &SyncTarget,
    defaults: &Arc<DevelopDefaults>,
    libraries: &crate::libraries::Libraries,
    cancel: Cancel<'_>,
) -> Result<Recipe> {
    let record = catalog.edit_record(target.id)?;
    let start = edits::Start::capture(&record, &target.path, defaults.clone())?;
    if let edits::Start::Saved(saved) = start {
        return Ok(saved.recipe);
    }
    let metadata = match crate::photo::source_metadata(&target.path, &libraries.lenses) {
        Ok(metadata) => metadata,
        Err(_) => crate::photo::open_source(&target.path, &libraries.lenses, cancel)
            .with_context(|| format!("{} can't be read", target.name))?
            .metadata()
            .clone(),
    };
    let (profiles, _) = libraries.profiles.installed(&metadata);
    let profiles = crate::camera_look::with_default(
        &target.path,
        &libraries.lenses,
        &libraries.fits,
        &metadata,
        profiles,
        cancel,
    );
    Ok(start.resolve(&metadata, &profiles)?.recipe)
}

/// What a photo's starting edit could not bring along, said as when it is opened; a
/// saved edit has none.
fn starting_warnings(origin: Origin, warnings: Vec<String>) -> Vec<String> {
    match origin {
        Origin::Saved => Vec::new(),
        Origin::Lightroom => warnings
            .into_iter()
            .map(|w| format!("Lightroom edit not fully rendered: {w}"))
            .collect(),
        Origin::Defaults => warnings,
    }
}

/// How much light a photo's camera settings let in, in stops from f/1, 1 s, ISO 100:
/// what Match Total Exposures evens out. `None` without all three.
pub fn capture_stops(m: &crate::camera_data::Metadata) -> Option<f32> {
    (m.aperture > 0. && m.shutter > 0. && m.iso > 0.)
        .then(|| m.shutter.log2() - 2. * m.aperture.log2() + (m.iso / 100.).log2())
}

/// The Exposure that makes a photo shot with `target`'s settings as bright as the
/// source: a photo that let in a stop more light gets a stop less Exposure.
fn matched_exposure(source: &Settings, target: &crate::camera_data::Metadata) -> Option<f32> {
    let difference = capture_stops(&source.metadata)? - capture_stops(target)?;
    let valid = &crate::model::params::ParameterId::Exposure
        .descriptor()
        .valid;
    Some((source.recipe.exposure + difference).clamp(*valid.start(), *valid.end()))
}

/// Writes one side of a Sync back, in one transaction, keeping each photo's History,
/// which notices the change when the photo opens. A photo that had no edit before
/// goes back to having none. `path` gives each photo's current location, which a
/// relink may have changed since. The saves in `also` join the same transaction.
pub fn restore(
    session: &mut crate::catalog_session::CatalogSession,
    edits: &[Synced],
    side: SyncSide,
    path: impl Fn(PhotoId) -> Option<PathBuf>,
    also: &[EditToSave<'_>],
) -> std::result::Result<(), SyncRestoreError> {
    // A photo removed since can't be restored; the caller drops the command.
    let paths = edits
        .iter()
        .map(|e| path(e.id))
        .collect::<Option<Vec<_>>>()
        .ok_or(SyncRestoreError::PhotoRemoved)?;
    let mut saves = Vec::with_capacity(edits.len());
    let mut clears = Vec::new();
    for (e, path) in edits.iter().zip(paths) {
        let (recipe, history) = match (side, &e.before) {
            // A clear is checked as a save is: refused while the file can't be read,
            // or when it is no longer the one the Sync read.
            (SyncSide::Before, EditBefore::None { .. }) => {
                clears.push((e.id, path, &e.identity));
                continue;
            }
            // Undo brings back the History it had, redo branch included.
            (SyncSide::Before, EditBefore::Saved(r)) => {
                (r.as_ref(), HistoryUpdate::Replace(&e.history_before))
            }
            // Redo brings back the History the Sync saved, which Undo may have cleared.
            (SyncSide::After, _) => (&e.after, HistoryUpdate::Replace(&e.history)),
        };
        let saved = session
            .catalog()
            .load_edit(e.id, &path)
            .map_err(SyncRestoreError::Write)?;
        // A saved edit's identity, which a verified move of its file refreshes,
        // protects the file. Without an edit there is none: compare with the one
        // the Sync read before writing its settings again.
        let now = crate::storage::Identity::read(&path).map_err(SyncRestoreError::Write)?;
        if saved.is_none() && !now.same_photo(&e.identity) {
            return Err(SyncRestoreError::Write(anyhow::anyhow!(
                "{} changed since the Sync",
                path.display()
            )));
        }
        let export = saved.map(|saved| saved.export).unwrap_or_default();
        saves.push((e.id, path, now, recipe, export, history));
    }
    let saves: Vec<EditToSave> = saves
        .iter()
        .map(|(id, path, source, recipe, export, history)| EditToSave {
            id: *id,
            original: path.into(),
            source,
            recipe,
            export,
            history: *history,
        })
        .collect();
    let mut changes: Vec<EditChange> = saves.iter().chain(also).map(EditChange::Save).collect();
    changes.extend(clears.iter().map(|(id, path, source)| {
        EditChange::Clear(crate::catalog::EditToClear {
            id: *id,
            original: path.into(),
            source,
        })
    }));
    session
        .change_edits(&changes)
        .map_err(SyncRestoreError::Write)
}

/// Why a Sync could not be undone or redone.
#[derive(Debug)]
pub enum SyncRestoreError {
    /// One of its photos was removed from the catalog since.
    PhotoRemoved,
    Write(anyhow::Error),
}
impl std::error::Error for SyncRestoreError {}
impl std::fmt::Display for SyncRestoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SyncRestoreError::PhotoRemoved => {
                f.write_str("a synchronized photo is no longer in the catalog")
            }
            SyncRestoreError::Write(e) => write!(f, "{e:#}"),
        }
    }
}

/// What a batch's worker reports: its result, or why it had none (the catalog did
/// not open, or it panicked), which changed nothing.
pub fn finished(
    outcome: std::thread::Result<Result<SyncResult>>,
    change: &BatchChange,
    catalog: &CatalogLocation,
) -> SyncResult {
    outcome
        .unwrap_or_else(|_| Err(anyhow::anyhow!("the Sync failed unexpectedly")))
        .unwrap_or_else(|e| SyncResult {
            change: change.clone(),
            catalog: catalog.clone(),
            notes: Vec::new(),
            masks: Default::default(),
            synced: Vec::new(),
            failed: vec![SyncFailure {
                name: "Catalog".into(),
                reason: format!("{e:#}"),
            }],
            cancelled: false,
        })
}

/// A catalog photo as a Sync names and reads it.
pub fn sync_target(p: &crate::catalog::Photo) -> SyncTarget {
    SyncTarget {
        id: p.id,
        path: p.path.clone(),
        name: format!("{}{}", p.filename, crate::app::formatting::copy_suffix(p)),
    }
}

#[cfg(any(test, feature = "test-support"))]
pub fn negative_scan_png(path: &std::path::Path, thin: f32, dense: f32) -> anyhow::Result<()> {
    image::ImageBuffer::<image::Rgb<u16>, _>::from_fn(96, 64, |x, y| {
        let t = 0.8 * x as f32 / 95. + 0.2 * y as f32 / 63.;
        let v = 0.85 * 10f32.powf(-(thin + (dense - thin) * t));
        image::Rgb([(65535. * v.powf(1. / 2.2)) as u16; 3])
    })
    .save(path)?;
    Ok(())
}

/// The conversion a roll's frames share once it is synced from one of them: black &
/// white film, levelled on that frame and its base picked.
#[cfg(any(test, feature = "test-support"))]
pub fn synced_conversion() -> crate::model::negative::NegativeConversion {
    use crate::model::negative::{FilmType, MID_GREY, NegativeConversion};
    NegativeConversion::from_levels(FilmType::BlackWhite, [0.3; 3], [1.1; 3])
        .with_base([0.8; 3], MID_GREY)
}

/// Saves `negative` as the edit of catalog photo `id`, a rendered file at `path`,
/// over the settings it opens with.
#[cfg(any(test, feature = "test-support"))]
pub fn save_conversion(
    catalog: &mut crate::catalog::Catalog,
    id: PhotoId,
    path: &std::path::Path,
    negative: crate::model::negative::NegativeConversion,
) -> anyhow::Result<()> {
    let opened = crate::photo::open_source(
        path,
        &crate::photo::LensProfiles::none(),
        rawmakase_cancel::Cancel::NEVER,
    )?;
    let mut recipe = crate::model::recipe::Recipe::with_profiles(opened.metadata(), &[]);
    recipe.negative = Some(negative);
    catalog.save_edit(
        id,
        path,
        &crate::storage::Identity::read(path)?,
        &recipe,
        &Default::default(),
        crate::catalog::HistoryUpdate::Keep,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rawmakase_cancel::Cancel;
    use std::path::Path;

    /// A catalog of copies of the synthetic chart DNG, and one file that isn't a photo.
    struct Fixture {
        _dir: tempfile::TempDir,
        catalog: Catalog,
        photos: Vec<(PhotoId, PathBuf)>,
    }
    fn catalog() -> Result<Fixture> {
        let d = tempfile::tempdir()?;
        let photos = d.path().join("photos");
        std::fs::create_dir(&photos)?;
        let chart = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join("tests/corpus/charts/synthetic-d65.dng");
        for name in ["a.dng", "b.dng", "c.dng"] {
            std::fs::copy(&chart, photos.join(name))?;
        }
        std::fs::write(photos.join("d.dng"), b"not a photo")?;
        let mut c = Catalog::create(&d.path().join("sync.rawmakase"))?;
        c.add_folder(&photos)?;
        let photos = c.photos()?.into_iter().map(|p| (p.id, p.path)).collect();
        Ok(Fixture {
            _dir: d,
            catalog: c,
            photos,
        })
    }
    /// A session on the fixture's catalog, which Undo and Redo restore a Sync
    /// through; the fixture's own connection still sees what it writes.
    fn open_session(dir: &tempfile::TempDir) -> Result<crate::catalog_session::CatalogSession> {
        let location = CatalogLocation::from(&dir.path().join("sync.rawmakase"));
        Ok(crate::catalog_session::CatalogSession::open(&location)?.session)
    }
    fn target(id: PhotoId, path: &Path) -> SyncTarget {
        SyncTarget {
            id,
            path: path.to_path_buf(),
            name: path.file_name().unwrap().to_string_lossy().into(),
        }
    }

    /// A JPEG takes the settings it can from a RAW and keeps its own profile.
    #[test]
    fn sync_saves_a_jpegs_edit_from_a_raws_settings() -> Result<()> {
        let Fixture {
            _dir,
            catalog: mut c,
            photos,
        } = catalog()?;
        let folder = photos[0].1.parent().unwrap().to_path_buf();
        let jpeg = folder.join("e.jpg");
        image::RgbImage::from_pixel(24, 16, image::Rgb([90, 120, 150])).save(&jpeg)?;
        c.add_folder(&folder)?;
        let id = c.photos()?.into_iter().find(|p| p.path == jpeg).unwrap().id;
        let metadata =
            crate::photo::open(&photos[0].1, &crate::photo::LensProfiles::none())?.metadata;
        let (profiles, _) = crate::camera_profiles::ProfileLibrary::none().installed(&metadata);
        let mut source = Recipe::with_profiles(&metadata, &profiles);
        source.exposure = 0.5;
        let source = Settings {
            recipe: source,
            metadata,
        };
        let result = synchronize(
            &mut c,
            Some(&SyncSource::Open(Box::new(source))),
            &BatchChange::Settings(GroupSelection::default()),
            &[target(id, &jpeg)],
            &DevelopDefaults::default(),
            &Decoding::default(),
            &BatchProgress::new("Sync", 0),
        );
        assert!(result.failed.is_empty(), "{:?}", result.failed);
        assert_eq!(result.synced.len(), 1);
        let saved = c.load_edit(id, &jpeg)?.unwrap().recipe;
        assert_eq!(saved.exposure, 0.5);
        assert!(saved.profile.is_some_and(|p| p.is_embedded()));
        Ok(())
    }

    /// Issue 594: an angle the Crop panel's Auto measured is measured on each photo
    /// synchronized, not copied as Lightroom copies it.
    #[test]
    fn sync_measures_an_auto_straighten_on_each_photo() -> Result<()> {
        let Fixture {
            _dir,
            catalog: mut c,
            photos,
        } = catalog()?;
        // Stripes falling 3° to the right, which Auto levels at about −3°.
        let folder = photos[0].1.parent().unwrap().to_path_buf();
        let png = folder.join("e.png");
        let (s, cos) = 3f32.to_radians().sin_cos();
        image::RgbImage::from_fn(600, 400, |x, y| {
            // Supersampled, so edges are smooth rather than level pixel steps.
            let mut sum = 0.;
            for j in 0..4 {
                let x = x as f32 + (j % 2) as f32 * 0.5 - 299.75;
                let y = y as f32 + (j / 2) as f32 * 0.5 - 199.75;
                let across = -s * x + cos * y;
                sum += if (across / 70.).rem_euclid(2.) < 1. {
                    200.
                } else {
                    25.
                };
            }
            image::Rgb([(sum / 4.) as u8; 3])
        })
        .save(&png)?;
        c.add_folder(&folder)?;
        let id = c.photos()?.into_iter().find(|p| p.path == png).unwrap().id;
        let metadata =
            crate::photo::open_source(&png, &crate::photo::LensProfiles::none(), Cancel::NEVER)?
                .metadata()
                .clone();
        let mut source = Recipe::with_profiles(&metadata, &[]);
        source.set_auto_straighten(Some(5.));
        let mut crop = GroupSelection::none();
        crop.set(
            settings_groups::SettingGroup::Crop,
            settings_groups::GroupInclusion::Included,
        );
        let result = synchronize(
            &mut c,
            Some(&SyncSource::Open(Box::new(Settings {
                recipe: source,
                metadata,
            }))),
            &BatchChange::Settings(crop),
            &[target(id, &png)],
            &DevelopDefaults::default(),
            &Decoding::default(),
            &BatchProgress::new("Sync", 0),
        );
        assert!(result.failed.is_empty(), "{:?}", result.failed);
        let saved = c.load_edit(id, &png)?.unwrap().recipe;
        assert!((saved.straighten + 3.).abs() < 0.3, "{}", saved.straighten);
        assert_eq!(
            saved.auto_straighten(),
            Some(crate::model::transform::AutoStraighten::Measured(
                saved.straighten
            ))
        );
        Ok(())
    }

    #[test]
    fn sync_saves_every_photo_it_can_with_a_history_step_and_undoes_together() -> Result<()> {
        let Fixture {
            _dir,
            catalog: mut c,
            photos,
        } = catalog()?;
        let metadata =
            crate::photo::open(&photos[0].1, &crate::photo::LensProfiles::none())?.metadata;
        let (profiles, _) = crate::camera_profiles::ProfileLibrary::none().installed(&metadata);
        let mut source = Recipe::with_profiles(&metadata, &profiles);
        source.exposure = 0.5;
        source.effects.clarity = 0.2;
        let source = Settings {
            recipe: source,
            metadata,
        };
        let targets: Vec<_> = photos[1..].iter().map(|(id, p)| target(*id, p)).collect();
        let result = synchronize(
            &mut c,
            Some(&SyncSource::Open(Box::new(source.clone()))),
            &BatchChange::Settings(GroupSelection::default()),
            &targets,
            &DevelopDefaults::default(),
            &Decoding::default(),
            &BatchProgress::new("Sync", 0),
        );
        // The file that isn't a photo is reported; the two charts are saved.
        assert_eq!(result.synced.len(), 2);
        assert_eq!(result.failed.len(), 1, "{:?}", result.failed);
        assert_eq!(result.failed[0].name, "d.dng");
        for (id, path) in &photos[1..3] {
            let saved = c.load_edit(*id, path)?.unwrap().recipe;
            assert_eq!((saved.exposure, saved.effects.clarity), (0.5, 0.2));
            let history = c.load_history(*id).readable().unwrap().unwrap();
            assert_eq!(history.steps.last().unwrap().name, "Synchronize Settings");
        }
        let path = |id: PhotoId| {
            photos
                .iter()
                .find(|(p, _)| *p == id)
                .map(|(_, path)| path.clone())
        };
        // One Undo restores every photo; these had no edit, and have none again.
        let mut session = open_session(&_dir)?;
        restore(&mut session, &result.synced, SyncSide::Before, path, &[])?;
        for (id, path) in &photos[1..3] {
            assert!(c.load_edit(*id, path)?.is_none());
            assert_eq!(c.load_history(*id), crate::catalog::StoredHistory::None);
        }
        // Redo brings the edit back with its History step.
        restore(&mut session, &result.synced, SyncSide::After, path, &[])?;
        let history = c.load_history(photos[1].0).readable().unwrap().unwrap();
        assert_eq!(history.steps.last().unwrap().name, "Synchronize Settings");
        // A photo removed since makes the command unusable rather than wrong.
        assert!(matches!(
            restore(
                &mut session,
                &result.synced,
                SyncSide::Before,
                |_| None,
                &[]
            ),
            Err(SyncRestoreError::PhotoRemoved)
        ));
        assert_eq!(
            c.load_edit(photos[1].0, &photos[1].1)?
                .unwrap()
                .recipe
                .exposure,
            0.5
        );
        // Undo on a photo that had an edit and History brings both back.
        let (id, path0) = (photos[1].0, photos[1].1.clone());
        let mut edited = c.load_edit(id, &path0)?.unwrap().recipe;
        edited.exposure = -0.3;
        let earlier = SavedHistory {
            origin: Recipe::default(),
            steps: vec![crate::catalog::SavedStep {
                name: "Exposure".into(),
                value: "-0.30".into(),
                recipe: edited.clone(),
            }],
            applied: 1,
        };
        c.save_edit(
            id,
            &path0,
            &crate::storage::Identity::read(&path0)?,
            &edited,
            &ExportOptions::default(),
            HistoryUpdate::Replace(&earlier),
        )?;
        let again = synchronize(
            &mut c,
            Some(&SyncSource::Open(Box::new(source.clone()))),
            &BatchChange::Settings(GroupSelection::default()),
            &targets[..1],
            &DevelopDefaults::default(),
            &Decoding::default(),
            &BatchProgress::new("Sync", 0),
        );
        assert_eq!(again.synced.len(), 1);
        restore(&mut session, &again.synced, SyncSide::Before, path, &[])?;
        assert_eq!(c.load_history(id).readable().unwrap(), Some(earlier));
        assert_eq!(c.load_edit(id, &path0)?.unwrap().recipe.exposure, -0.3);
        restore(&mut session, &again.synced, SyncSide::After, path, &[])?;
        // Settings the photos already have change nothing.
        let again = synchronize(
            &mut c,
            Some(&SyncSource::Open(Box::new(source))),
            &BatchChange::Settings(GroupSelection::default()),
            &targets[..2],
            &DevelopDefaults::default(),
            &Decoding::default(),
            &BatchProgress::new("Sync", 0),
        );
        assert!(again.synced.is_empty() && again.failed.is_empty());
        // A file changed while it had no edit is not given the old settings again.
        restore(&mut session, &result.synced, SyncSide::Before, path, &[])?;
        let changed = &photos[1].1;
        let mut bytes = std::fs::read(changed)?;
        bytes.extend_from_slice(b"changed");
        std::fs::write(changed, bytes)?;
        assert!(restore(&mut session, &result.synced, SyncSide::After, path, &[]).is_err());
        assert!(c.load_edit(photos[2].0, &photos[2].1)?.is_none());
        Ok(())
    }

    /// Sync and a preset from the Library read each target's file before they
    /// write: an offline photo with an editable preview is refused like any
    /// other offline photo, and keeps its edit (docs/editable-previews.md).
    #[test]
    fn sync_and_presets_leave_an_offline_photo_with_a_copy_alone() -> Result<()> {
        let Fixture {
            _dir,
            catalog: mut c,
            photos,
        } = catalog()?;
        let metadata =
            crate::photo::open(&photos[0].1, &crate::photo::LensProfiles::none())?.metadata;
        let (profiles, _) = crate::camera_profiles::ProfileLibrary::none().installed(&metadata);
        let mut source = Recipe::with_profiles(&metadata, &profiles);
        source.exposure = 0.5;
        let (id, path) = &photos[1];
        let identity = crate::storage::Identity::read(path)?;
        let mut before = source.clone();
        before.exposure = -0.3;
        c.save_edit(
            *id,
            path,
            &identity,
            &before,
            &ExportOptions::default(),
            HistoryUpdate::Keep,
        )?;
        c.record_editable_preview(*id, &identity)?;
        std::fs::rename(path, path.with_extension("away"))?;
        let preset = crate::xmp::parse(
            Path::new("Bright.xmp"),
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:Name="Bright" crs:Exposure2012="+1.00"/></rdf:RDF></x:xmpmeta>"#,
        )?;
        for change in [
            BatchChange::Settings(GroupSelection::default()),
            BatchChange::Preset(Box::new(BatchPreset {
                preset,
                name: "Bright".into(),
            })),
        ] {
            let result = synchronize(
                &mut c,
                Some(&SyncSource::Open(Box::new(Settings {
                    recipe: source.clone(),
                    metadata: metadata.clone(),
                }))),
                &change,
                &[target(*id, path)],
                &DevelopDefaults::default(),
                &Decoding::default(),
                &BatchProgress::new("Sync", 0),
            );
            assert!(result.synced.is_empty(), "{}", change.name());
            assert_eq!(result.failed.len(), 1, "{}", change.name());
            let saved = c.edit_record(*id)?.saved_for(&identity)?.unwrap();
            assert_eq!(saved.recipe.exposure, -0.3);
        }
        Ok(())
    }

    /// Undo and Redo of a Sync read each photo's file, as the Sync did: over an
    /// offline photo they are refused and leave its edit as it was, whether or not
    /// it had an edit before the Sync (docs/editable-previews.md).
    #[test]
    fn undo_and_redo_of_a_sync_leave_an_offline_photos_edit_alone() -> Result<()> {
        let Fixture {
            _dir,
            catalog: mut c,
            photos,
        } = catalog()?;
        let metadata =
            crate::photo::open(&photos[0].1, &crate::photo::LensProfiles::none())?.metadata;
        let (profiles, _) = crate::camera_profiles::ProfileLibrary::none().installed(&metadata);
        let mut source = Recipe::with_profiles(&metadata, &profiles);
        source.exposure = 0.5;
        let (edited, unedited) = (&photos[1], &photos[2]);
        let mut before = source.clone();
        before.exposure = -0.3;
        c.save_edit(
            edited.0,
            &edited.1,
            &crate::storage::Identity::read(&edited.1)?,
            &before,
            &ExportOptions::default(),
            HistoryUpdate::Keep,
        )?;
        let result = synchronize(
            &mut c,
            Some(&SyncSource::Open(Box::new(Settings {
                recipe: source,
                metadata,
            }))),
            &BatchChange::Settings(GroupSelection::default()),
            &[target(edited.0, &edited.1), target(unedited.0, &unedited.1)],
            &DevelopDefaults::default(),
            &Decoding::default(),
            &BatchProgress::new("Sync", 0),
        );
        assert_eq!(result.synced.len(), 2, "{:?}", result.failed);
        let identities = [
            crate::storage::Identity::read(&edited.1)?,
            crate::storage::Identity::read(&unedited.1)?,
        ];
        let exposure = |c: &crate::catalog::Catalog, id, identity| -> Result<Option<f32>> {
            Ok(c.edit_record(id)?
                .saved_for(identity)?
                .map(|e| e.recipe.exposure))
        };
        let path = |id: PhotoId| {
            photos
                .iter()
                .find(|(p, _)| *p == id)
                .map(|(_, path)| path.clone())
        };
        let mut session = open_session(&_dir)?;
        // Each target offline in turn: the other's file is there.
        for (offline, identity) in [(edited, &identities[0]), (unedited, &identities[1])] {
            let away = offline.1.with_extension("away");
            std::fs::rename(&offline.1, &away)?;
            for side in [SyncSide::Before, SyncSide::After] {
                assert!(matches!(
                    restore(&mut session, &result.synced, side, path, &[]),
                    Err(SyncRestoreError::Write(_))
                ));
                assert_eq!(exposure(&c, offline.0, identity)?, Some(0.5));
            }
            std::fs::rename(&away, &offline.1)?;
        }
        // Online again, Undo goes through: one gets its edit back, the other none.
        restore(&mut session, &result.synced, SyncSide::Before, path, &[])?;
        assert_eq!(exposure(&c, edited.0, &identities[0])?, Some(-0.3));
        assert_eq!(exposure(&c, unedited.0, &identities[1])?, None);
        Ok(())
    }

    /// A gradient scene, brighter with `level` and tinted with `tint`, as a PNG.
    fn scene(path: &Path, level: f32, tint: [f32; 3]) -> Result<()> {
        image::RgbImage::from_fn(96, 64, |x, y| {
            let v = level * (0.05 + 0.95 * (x as f32 / 95.).powi(2)) * (1. - y as f32 / 200.);
            image::Rgb(std::array::from_fn(|c| {
                (255. * (v * tint[c]).clamp(0., 1.)) as u8
            }))
        })
        .save(path)?;
        Ok(())
    }
    /// Photos `names` as varied scenes, added to the fixture's catalog.
    fn scenes(f: &mut Fixture, names: &[&str]) -> Result<Vec<(PhotoId, PathBuf)>> {
        let folder = f.photos[0].1.parent().unwrap().to_path_buf();
        for (i, name) in names.iter().enumerate() {
            let i = i as f32;
            scene(
                &folder.join(name),
                0.25 + 0.3 * i,
                [1., 0.9 - 0.1 * i, 0.8 + 0.1 * i],
            )?;
        }
        f.catalog.add_folder(&folder)?;
        let photos = f.catalog.photos()?;
        Ok(names
            .iter()
            .map(|name| {
                let p = photos.iter().find(|p| p.filename == *name).unwrap();
                (p.id, p.path.clone())
            })
            .collect())
    }
    fn run(
        c: &mut Catalog,
        change: &BatchChange,
        targets: &[SyncTarget],
        progress: &BatchProgress,
    ) -> SyncResult {
        synchronize(
            c,
            None,
            change,
            targets,
            &DevelopDefaults::default(),
            &Decoding::default(),
            progress,
        )
    }

    /// Auto Settings on a selection measures each photo with Develop's Auto, on the
    /// full image Develop measures, so each gets its own values: one History step
    /// each, one Undo for all, and Redo writes back what was measured.
    #[test]
    fn batch_auto_settings_measures_each_photo() -> Result<()> {
        let mut f = catalog()?;
        let png = scenes(&mut f, &["dark.png", "mid.png", "bright.png"])?;
        // The synthetic DNG too, decoded in full as Develop decodes it.
        let all: Vec<_> = png.iter().chain(&f.photos[..1]).cloned().collect();
        let targets: Vec<_> = all.iter().map(|(id, p)| target(*id, p)).collect();
        let result = run(
            &mut f.catalog,
            &BatchChange::AutoSettings,
            &targets,
            &BatchProgress::new("Auto Settings", targets.len()),
        );
        assert!(result.failed.is_empty(), "{:?}", result.failed);
        assert_eq!(result.synced.len(), all.len());
        let defaults = DevelopDefaults::default();
        let mut exposures = Vec::new();
        for (id, path) in &all {
            let opened = crate::photo::open_source(
                path,
                &crate::photo::LensProfiles::none(),
                Cancel::NEVER,
            )?;
            let metadata = opened.metadata().clone();
            let (profiles, _) = crate::camera_profiles::ProfileLibrary::none().installed(&metadata);
            let image = match opened {
                crate::photo::Opened::Raw(raw) => raw.develop(
                    crate::camera_data::Decode::full(Default::default()),
                    Cancel::NEVER,
                )?,
                crate::photo::Opened::Rendered(image) => image,
            };
            let starting = defaults.resolve(&metadata, &profiles).recipe;
            let expected = crate::develop::auto_tone(&image, &starting, Cancel::NEVER)?;
            let saved = f.catalog.load_edit(*id, path)?.unwrap().recipe;
            assert_eq!(saved, expected, "{}", path.display());
            let history = f.catalog.load_history(*id).readable().unwrap().unwrap();
            assert_eq!(history.steps.last().unwrap().name, "Auto Settings");
            exposures.push(saved.exposure);
        }
        // Measured on each: the scenes get different values.
        assert!(
            exposures[0] > exposures[1] && exposures[1] > exposures[2],
            "{exposures:?}"
        );
        // Measured again, nothing changes: no photo gets another step.
        let again = run(
            &mut f.catalog,
            &BatchChange::AutoSettings,
            &targets,
            &BatchProgress::new("Auto Settings", targets.len()),
        );
        assert!(again.synced.is_empty() && again.failed.is_empty());
        assert_eq!(
            f.catalog
                .load_history(all[0].0)
                .readable()
                .unwrap()
                .unwrap()
                .steps
                .len(),
            1
        );
        // One Undo: none of them has an edit again. Redo: what was measured.
        let path = |id: PhotoId| all.iter().find(|(p, _)| *p == id).map(|(_, p)| p.clone());
        let mut session = open_session(&f._dir)?;
        restore(&mut session, &result.synced, SyncSide::Before, path, &[])?;
        for (id, path) in &all {
            assert!(f.catalog.load_edit(*id, path)?.is_none());
        }
        restore(&mut session, &result.synced, SyncSide::After, path, &[])?;
        for synced in &result.synced {
            let saved = f.catalog.load_edit(synced.id, &synced.path)?.unwrap();
            assert_eq!(saved.recipe, synced.after);
        }
        Ok(())
    }

    /// A saved edit whose Upright is still to be analysed is analysed before Auto
    /// measures it, as opening it in Develop does before its Auto can run.
    #[test]
    fn batch_auto_measures_after_a_pending_upright_analysis() -> Result<()> {
        let mut f = catalog()?;
        let folder = f.photos[0].1.parent().unwrap().to_path_buf();
        let png = folder.join("stripes.png");
        let (s, c) = 4f32.to_radians().sin_cos();
        image::RgbImage::from_fn(600, 400, |x, y| {
            let (fx, fy) = (x as f32 - 300., y as f32 - 200.);
            let v = if ((-s * fx + c * fy) / 50.).rem_euclid(2.) < 1. {
                40. + 200. * x as f32 / 600.
            } else {
                20.
            };
            image::Rgb([v as u8; 3])
        })
        .save(&png)?;
        f.catalog.add_folder(&folder)?;
        let id = f
            .catalog
            .photos()?
            .into_iter()
            .find(|p| p.path == png)
            .unwrap()
            .id;
        let opened =
            crate::photo::open_source(&png, &crate::photo::LensProfiles::none(), Cancel::NEVER)?;
        let image = match opened {
            crate::photo::Opened::Rendered(image) => image,
            crate::photo::Opened::Raw(_) => unreachable!(),
        };
        let mut start = Recipe::with_profiles(&image.metadata, &[]);
        start.upright.mode = crate::model::transform::UprightMode::Guided;
        start.upright.guides = vec![
            crate::model::transform::UprightGuide {
                a: [0.15, 0.1],
                b: [0.3, 0.9],
            },
            crate::model::transform::UprightGuide {
                a: [0.85, 0.1],
                b: [0.7, 0.9],
            },
        ];
        assert!(start.upright.needs_analysis());
        f.catalog.save_edit(
            id,
            &png,
            &crate::storage::Identity::read(&png)?,
            &start,
            &ExportOptions::default(),
            HistoryUpdate::Keep,
        )?;
        let result = run(
            &mut f.catalog,
            &BatchChange::AutoSettings,
            &[target(id, &png)],
            &BatchProgress::new("Auto Settings", 1),
        );
        assert!(result.failed.is_empty(), "{:?}", result.failed);
        // Develop: the analysis lands, then Auto measures the photo as levelled.
        let mut analysed = start.clone();
        crate::develop::upright::complete(&mut analysed, &image);
        let expected = crate::develop::auto_tone(&image, &analysed, Cancel::NEVER)?;
        assert_eq!(f.catalog.load_edit(id, &png)?.unwrap().recipe, expected);
        // Undo goes back to the edit as it was saved.
        assert_eq!(
            result.synced[0].before,
            EditBefore::Saved(Box::new(start.clone()))
        );
        // With Transform off and the sliders already Auto's, Develop's Auto changes
        // nothing: the analysis landing is not an edit that turns Transform on.
        use crate::model::panels::{Panel, PanelState};
        let mut settled = start;
        settled.panels.set(Panel::Transform, PanelState::Off);
        let mut analysed = settled.clone();
        crate::develop::upright::complete(&mut analysed, &image);
        let auto = crate::develop::auto_tone(&image, &analysed, Cancel::NEVER)?;
        crate::develop::AutoTone::of(&auto).apply(&mut settled);
        f.catalog.save_edit(
            id,
            &png,
            &crate::storage::Identity::read(&png)?,
            &settled,
            &ExportOptions::default(),
            HistoryUpdate::Keep,
        )?;
        let result = run(
            &mut f.catalog,
            &BatchChange::AutoSettings,
            &[target(id, &png)],
            &BatchProgress::new("Auto Settings", 1),
        );
        assert!(result.failed.is_empty(), "{:?}", result.failed);
        let saved = f.catalog.load_edit(id, &png)?.unwrap().recipe;
        assert_eq!(saved.panels.state(Panel::Transform), PanelState::Off);
        Ok(())
    }

    /// Photos that can't be measured are reported and left as they were; the rest
    /// are saved.
    #[test]
    fn batch_auto_settings_reports_photos_it_cannot_measure() -> Result<()> {
        let mut f = catalog()?;
        let png = scenes(&mut f, &["a.png"])?;
        let missing = f.photos[1].1.clone();
        std::fs::remove_file(&missing)?;
        let targets = [
            target(png[0].0, &png[0].1),
            target(f.photos[1].0, &missing),
            target(f.photos[3].0, &f.photos[3].1),
        ];
        let result = run(
            &mut f.catalog,
            &BatchChange::AutoSettings,
            &targets,
            &BatchProgress::new("Auto Settings", 3),
        );
        assert_eq!(result.synced.len(), 1);
        let failed: Vec<_> = result.failed.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(failed, ["b.dng", "d.dng"]);
        Ok(())
    }

    /// Cancel discards the whole batch, whenever it comes before saving: before the
    /// first photo, between photos, or after the last one is prepared.
    #[test]
    fn a_cancelled_batch_saves_nothing() -> Result<()> {
        let mut f = catalog()?;
        let png = scenes(&mut f, &["a.png", "b.png", "c.png"])?;
        let targets: Vec<_> = png.iter().map(|(id, p)| target(*id, p)).collect();
        let before = BatchProgress::new("Auto Settings", 3);
        assert!(before.cancel());
        for progress in [
            before,
            BatchProgress::new("Auto Settings", 3).cancelling_after(1),
            BatchProgress::new("Auto Settings", 3).cancelling_after(3),
        ] {
            let result = run(
                &mut f.catalog,
                &BatchChange::AutoSettings,
                &targets,
                &progress,
            );
            assert!(result.cancelled);
            assert!(result.synced.is_empty() && result.failed.is_empty());
            for (id, path) in &png {
                assert!(f.catalog.load_edit(*id, path)?.is_none());
            }
        }
        // Once it saves, it is too late to cancel.
        let saving = BatchProgress::new("Auto Settings", 3);
        assert!(saving.begin_saving());
        assert!(!saving.cancel());
        assert_eq!(saving.stage(), BatchStage::Saving);
        Ok(())
    }

    /// Negatives `frames` (name, thin and dense density), added to the fixture's
    /// catalog, those `converted` saved with the conversion synced to the roll, as
    /// targets.
    fn negatives(f: &mut Fixture, frames: &[(&str, f32, f32, bool)]) -> Result<Vec<SyncTarget>> {
        let folder = f.photos[0].1.parent().unwrap().to_path_buf();
        for (name, thin, dense, _) in frames {
            negative_scan_png(&folder.join(name), *thin, *dense)?;
        }
        f.catalog.add_folder(&folder)?;
        let photos = f.catalog.photos()?;
        frames
            .iter()
            .map(|(name, _, _, converted)| {
                let p = photos.iter().find(|p| p.filename == *name).unwrap();
                if *converted {
                    save_conversion(&mut f.catalog, p.id, &p.path, synced_conversion())?;
                }
                Ok(target(p.id, &p.path))
            })
            .collect()
    }
    /// What the Negative panel's Auto, pressed in Develop, makes of `recipe` on the
    /// frame at `path`.
    fn develop_negative_auto(path: &Path, recipe: &Recipe) -> Result<Recipe> {
        let crate::photo::Opened::Rendered(image) =
            crate::photo::open_source(path, &crate::photo::LensProfiles::none(), Cancel::NEVER)?
        else {
            anyhow::bail!("not a rendered file");
        };
        let auto = Recipe {
            negative: Some(
                crate::develop::auto_negative(&image, recipe, Cancel::NEVER)?.conversion,
            ),
            ..recipe.clone()
        };
        let mut levelled = recipe.clone();
        crate::app::develop::auto_kind::apply_negative_levels(&auto, &mut levelled);
        Ok(levelled)
    }

    /// Auto Negative Levels on a roll whose frames share one synced conversion:
    /// each frame gets exactly what the Negative panel's Auto gives it in Develop,
    /// measured on its own frame, keeping the film and the picked base, as one
    /// History step; a photo without a conversion is left as it was, and one Undo
    /// takes the batch back.
    #[test]
    fn negative_levels_gives_each_frame_its_own_auto() -> Result<()> {
        let mut f = catalog()?;
        let targets = negatives(
            &mut f,
            &[
                ("thin.png", 0.1, 0.8, true),
                ("mid.png", 0.3, 1.4, true),
                ("dense.png", 0.5, 2.0, true),
                ("unconverted.png", 0.3, 1.4, false),
            ],
        )?;
        // A photo edited without a conversion.
        let (edited, edited_path) = &f.photos[0];
        let exposure = Recipe {
            exposure: 0.5,
            ..Default::default()
        };
        f.catalog.save_edit(
            *edited,
            edited_path,
            &crate::storage::Identity::read(edited_path)?,
            &exposure,
            &ExportOptions::default(),
            HistoryUpdate::Keep,
        )?;
        let mut all = targets.clone();
        all.push(target(*edited, edited_path));
        let before: Vec<_> = all
            .iter()
            .map(|t| {
                f.catalog
                    .load_edit(t.id, &t.path)
                    .unwrap()
                    .map(|e| e.recipe)
            })
            .collect();
        let result = run(
            &mut f.catalog,
            &BatchChange::NegativeLevels,
            &all,
            &BatchProgress::new("Auto Negative Levels", all.len()),
        );
        assert!(result.failed.is_empty(), "{:?}", result.failed);
        let synced: Vec<_> = result.synced.iter().map(|s| s.id).collect();
        assert_eq!(
            synced,
            targets[..3].iter().map(|t| t.id).collect::<Vec<_>>()
        );
        let shared = synced_conversion();
        let mut levels = Vec::new();
        for (t, before) in targets[..3].iter().zip(&before) {
            let saved = f.catalog.load_edit(t.id, &t.path)?.unwrap().recipe;
            let before = before.clone().unwrap();
            assert_eq!(
                saved,
                develop_negative_auto(&t.path, &before)?,
                "{}",
                t.name
            );
            let n = saved.negative.unwrap();
            assert_eq!((n.film, n.base), (shared.film, shared.base), "{}", t.name);
            assert_ne!((n.dmin, n.dmax), (shared.dmin, shared.dmax), "{}", t.name);
            let history = f.catalog.load_history(t.id).readable()?.unwrap();
            let steps: Vec<_> = history
                .steps
                .iter()
                .map(|s| (s.name.as_str(), s.value.as_str()))
                .collect();
            assert_eq!(steps, [("Negative", "Auto")], "{}", t.name);
            levels.push((n.dmin, n.dmax));
        }
        assert!(
            levels[0] != levels[1] && levels[1] != levels[2] && levels[0] != levels[2],
            "{levels:?}"
        );
        // Without a conversion: as they were, with no History step.
        for (t, before) in all[3..].iter().zip(&before[3..]) {
            let after = f.catalog.load_edit(t.id, &t.path)?.map(|e| e.recipe);
            assert_eq!(&after, before, "{}", t.name);
            assert!(
                f.catalog.load_history(t.id).readable()?.is_none(),
                "{}",
                t.name
            );
        }
        // One Undo: every frame has the synced conversion again.
        let path = |id: PhotoId| all.iter().find(|t| t.id == id).map(|t| t.path.clone());
        let mut session = open_session(&f._dir)?;
        restore(&mut session, &result.synced, SyncSide::Before, path, &[])?;
        for (t, before) in targets[..3].iter().zip(&before) {
            let after = f.catalog.load_edit(t.id, &t.path)?.map(|e| e.recipe);
            assert_eq!(&after, before, "{}", t.name);
        }
        Ok(())
    }

    /// A frame the Negative panel's Auto can't level (flat), or that can't be read,
    /// is reported and left as it was, with no History step; the others are saved.
    #[test]
    fn negative_levels_reports_a_frame_it_cannot_level() -> Result<()> {
        let mut f = catalog()?;
        let mut targets = negatives(
            &mut f,
            &[("good.png", 0.2, 1.2, true), ("flat.png", 0.6, 0.6, true)],
        )?;
        // Not a photo at all, with a conversion saved for it.
        let (broken, broken_path) = &f.photos[3];
        let recipe = Recipe {
            negative: Some(synced_conversion()),
            ..Default::default()
        };
        f.catalog.save_edit(
            *broken,
            broken_path,
            &crate::storage::Identity::read(broken_path)?,
            &recipe,
            &ExportOptions::default(),
            HistoryUpdate::Keep,
        )?;
        targets.push(target(*broken, broken_path));
        let before: Vec<_> = targets
            .iter()
            .map(|t| {
                f.catalog
                    .load_edit(t.id, &t.path)
                    .unwrap()
                    .map(|e| e.recipe)
            })
            .collect();
        let result = run(
            &mut f.catalog,
            &BatchChange::NegativeLevels,
            &targets,
            &BatchProgress::new("Auto Negative Levels", targets.len()),
        );
        let synced: Vec<_> = result.synced.iter().map(|s| s.id).collect();
        assert_eq!(synced, [targets[0].id]);
        let failed: Vec<_> = result.failed.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(failed, ["flat.png", "d.dng"]);
        assert!(
            result.failed[0].reason.contains("too flat"),
            "{:?}",
            result.failed[0]
        );
        for (t, before) in targets[1..].iter().zip(&before[1..]) {
            let after = f.catalog.load_edit(t.id, &t.path)?.map(|e| e.recipe);
            assert_eq!(&after, before, "{}", t.name);
            assert!(
                f.catalog.load_history(t.id).readable()?.is_none(),
                "{}",
                t.name
            );
        }
        Ok(())
    }

    /// A source's new negative that another window edits while it is converted
    /// keeps that edit and is reported, as is one it removes; one whose metadata alone changed, as the
    /// Library reads a new photo's, is converted.
    #[test]
    fn a_negative_edited_during_its_conversion_keeps_the_edit() -> Result<()> {
        let mut f = catalog()?;
        let folder = f.photos[0].1.parent().unwrap().to_path_buf();
        let paths = ["edited.png", "rated.png"].map(|name| folder.join(name));
        for path in &paths {
            negative_scan_png(path, 0.2, 1.4)?;
        }
        f.catalog.add_folder(&folder)?;
        let photos = f.catalog.photos()?;
        let [edited, rated] = paths
            .each_ref()
            .map(|path| target(photos.iter().find(|p| p.path == *path).unwrap().id, path));
        // The third is a virtual copy, which a catalog can remove by itself.
        let mut removed = target(f.catalog.create_virtual_copy(rated.id)?, &rated.path);
        removed.name = "removed".into();
        let change = BatchChange::ConvertNegative(None);
        let mut read = std::collections::HashMap::new();
        let mut prepared = Vec::new();
        for t in [&edited, &rated, &removed] {
            read.insert(t.id, f.catalog.edit_record(t.id)?);
            let made = prepare(
                &f.catalog,
                None,
                &change,
                t,
                &DevelopDefaults::default(),
                &Decoding::default(),
                Cancel::NEVER,
            )?;
            prepared.extend(made.edit);
        }
        assert_eq!(prepared.len(), 3);

        // The other window's: an edit of one photo, a rating of another, and the third
        // removed.
        let mut other = f.catalog.opener().open(f.catalog.location().clone())?;
        let mut theirs = prepared[0].synced.before.recipe().clone();
        theirs.exposure = 0.5;
        other.save_edit(
            edited.id,
            &edited.path,
            &prepared[0].synced.identity,
            &theirs,
            &ExportOptions::default(),
            HistoryUpdate::Keep,
        )?;
        let print = f.catalog.photo_fingerprint(rated.id)?;
        other.set_metadata(rated.id, 3, 0, "")?;
        assert_ne!(f.catalog.photo_fingerprint(rated.id)?, print);

        other.remove_virtual_copy(removed.id)?;

        let mut result = SyncResult {
            change,
            catalog: f.catalog.location().clone(),
            synced: Vec::new(),
            failed: Vec::new(),
            notes: Vec::new(),
            masks: Default::default(),
            cancelled: false,
        };
        save_unedited(&mut f.catalog, prepared, &read, &mut result);
        let synced: Vec<_> = result.synced.iter().map(|s| s.id).collect();
        assert_eq!(synced, [rated.id]);
        let failed: Vec<_> = result.failed.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(failed, ["edited.png", "removed"]);
        for f in &result.failed {
            assert!(f.reason.contains("edited or removed"), "{}", f.reason);
        }
        let saved = |t: &SyncTarget| -> Result<Recipe> {
            Ok(f.catalog.load_edit(t.id, &t.path)?.unwrap().recipe)
        };
        assert_eq!(saved(&edited)?.exposure, 0.5);
        assert!(saved(&edited)?.negative.is_none());
        assert!(saved(&rated)?.negative.is_some());
        Ok(())
    }

    /// The photos of an extension's proposal setting Exposure to `exposure`.
    fn proposed(c: &Catalog, photos: &[(PhotoId, PathBuf)], exposure: f32) -> Vec<ProposedPhoto> {
        photos
            .iter()
            .map(|(id, path)| ProposedPhoto {
                target: target(*id, path),
                expected: c.photo_fingerprint(*id).unwrap().unwrap(),
                identity: crate::storage::Identity::read(path).unwrap(),
                change: BatchChange::Proposed(Box::new(ProposedSettings {
                    name: "Brighten".into(),
                    settings: vec![("exposure".into(), exposure)],
                })),
            })
            .collect()
    }

    fn propose(
        c: &mut Catalog,
        photos: &[ProposedPhoto],
        progress: &BatchProgress,
        deadline: Option<std::time::Instant>,
    ) -> ProposalOutcome {
        apply_proposal(
            c,
            photos,
            &DevelopDefaults::default(),
            &Decoding::default(),
            progress,
            deadline,
        )
    }

    #[test]
    fn a_mixed_proposal_turns_on_each_switched_off_panel_it_edits() -> Result<()> {
        use crate::model::panels::{Panel, PanelState};

        let Fixture {
            _dir,
            catalog: mut c,
            photos,
        } = catalog()?;
        let (id, path) = photos[0].clone();
        let metadata = crate::photo::open(&path, &crate::photo::LensProfiles::none())?.metadata;
        let (profiles, _) = crate::camera_profiles::ProfileLibrary::none().installed(&metadata);
        let mut before = Recipe::with_profiles(&metadata, &profiles);
        before.panels.set(Panel::Detail, PanelState::Off);
        before.panels.set(Panel::ColorMixer, PanelState::Off);
        let identity = crate::storage::Identity::read(&path)?;
        c.save_edit(
            id,
            &path,
            &identity,
            &before,
            &ExportOptions::default(),
            HistoryUpdate::Keep,
        )?;
        let expected = c.photo_fingerprint(id)?.unwrap();
        let proposed = [ProposedPhoto {
            target: target(id, &path),
            expected,
            identity,
            change: BatchChange::Proposed(Box::new(ProposedSettings {
                name: "Mixed".into(),
                settings: vec![("exposure".into(), 0.5), ("sharpening_amount".into(), 90.0)],
            })),
        }];
        let outcome = propose(&mut c, &proposed, &BatchProgress::new("Mixed", 1), None);
        assert!(outcome.admitted, "{outcome:?}");
        let saved = c.load_edit(id, &path)?.unwrap().recipe;
        assert!((saved.exposure - 0.5).abs() < 1e-6);
        assert!((saved.sharpening - 0.6).abs() < 1e-6);
        assert_eq!(saved.panels.state(Panel::Detail), PanelState::On);
        assert_eq!(saved.panels.state(Panel::ColorMixer), PanelState::Off);
        Ok(())
    }

    /// A proposal stopped between photos or before it writes, or no longer
    /// admitted when it comes to write, changes no photo; otherwise the
    /// photos still as read are written together and the rest left alone.
    #[test]
    fn a_proposal_writes_the_photos_still_as_read_and_nothing_once_stopped() -> Result<()> {
        let mut f = catalog()?;
        let raws = f.photos[..3].to_vec();
        let photos = proposed(&f.catalog, &raws, 0.5);
        let cancelled = BatchProgress::new("Brighten", 3);
        assert!(cancelled.cancel());
        for (progress, deadline) in [
            (cancelled, None),
            (BatchProgress::new("Brighten", 3).cancelling_after(1), None),
            (BatchProgress::new("Brighten", 3).cancelling_after(3), None),
            (
                BatchProgress::new("Brighten", 3),
                Some(std::time::Instant::now()),
            ),
        ] {
            let outcome = propose(&mut f.catalog, &photos, &progress, deadline);
            assert!(
                !outcome.admitted && outcome.photos.is_empty(),
                "{outcome:?}"
            );
            for (id, path) in &raws {
                assert!(f.catalog.load_edit(*id, path)?.is_none());
            }
        }
        // b is edited after it was read.
        let (b, b_path) = &raws[1];
        f.catalog.save_edit(
            *b,
            b_path,
            &crate::storage::Identity::read(b_path)?,
            &Recipe {
                exposure: 2.,
                ..Default::default()
            },
            &Default::default(),
            HistoryUpdate::Keep,
        )?;
        let outcome = propose(
            &mut f.catalog,
            &photos,
            &BatchProgress::new("Brighten", 3),
            None,
        );
        assert!(outcome.admitted);
        let kinds: Vec<_> = outcome
            .photos
            .iter()
            .map(|(i, o)| (*i, matches!(o, ProposedOutcome::Applied(Some(_)))))
            .collect();
        assert_eq!(kinds, vec![(0, true), (1, false), (2, true)]);
        assert!(matches!(outcome.photos[1].1, ProposedOutcome::Moved));
        let exposure = |c: &Catalog, (id, path): &(PhotoId, PathBuf)| {
            c.load_edit(*id, path).unwrap().map(|e| e.recipe.exposure)
        };
        assert_eq!(exposure(&f.catalog, &raws[0]), Some(0.5));
        assert_eq!(exposure(&f.catalog, &raws[1]), Some(2.));
        assert_eq!(exposure(&f.catalog, &raws[2]), Some(0.5));
        let history = f
            .catalog
            .load_history(raws[0].0)
            .readable()
            .unwrap()
            .unwrap();
        assert_eq!(history.steps.len(), 1);
        assert_eq!(history.steps[0].name, "Brighten");
        Ok(())
    }

    /// A batch that panics or can't open the catalog still reports back, so the
    /// window stops waiting for it; nothing changed.
    #[test]
    fn a_batch_that_panics_still_finishes() {
        let catalog = CatalogLocation::from(Path::new("/nowhere/c.rawmakase"));
        let panicked = std::panic::catch_unwind(|| -> Result<SyncResult> {
            panic!("in Upright's analysis");
        });
        let result = finished(panicked, &BatchChange::AutoSettings, &catalog);
        assert!(result.synced.is_empty() && !result.cancelled);
        assert_eq!(result.failed[0].reason, "the Sync failed unexpectedly");
        let failed = finished(
            Ok(Err(anyhow::anyhow!("locked"))),
            &BatchChange::AutoSettings,
            &catalog,
        );
        assert_eq!(failed.failed[0].reason, "locked");
    }

    /// A change that takes settings from a source photo changes nothing without one.
    #[test]
    fn a_sync_without_its_source_changes_nothing() -> Result<()> {
        let mut f = catalog()?;
        let targets = [target(f.photos[1].0, &f.photos[1].1)];
        let result = run(
            &mut f.catalog,
            &BatchChange::Settings(GroupSelection::default()),
            &targets,
            &BatchProgress::new("Sync", 1),
        );
        assert!(result.synced.is_empty());
        assert_eq!(result.failed.len(), 1);
        Ok(())
    }

    /// A Sync that only edits a switched-off panel turns it on, as the same change
    /// made in Develop does: the photo shows what was synchronized.
    #[test]
    fn sync_turns_on_a_switched_off_panel_it_edits_as_develop_does() -> Result<()> {
        use crate::model::panels::{Panel, PanelState};
        let Fixture {
            _dir,
            catalog: mut c,
            photos,
        } = catalog()?;
        let metadata =
            crate::photo::open(&photos[0].1, &crate::photo::LensProfiles::none())?.metadata;
        let (profiles, _) = crate::camera_profiles::ProfileLibrary::none().installed(&metadata);
        let mut source = Recipe::with_profiles(&metadata, &profiles);
        source.sharpening = 0.9;
        source.panels.set(Panel::Detail, PanelState::Off);
        let (id, path) = photos[1].clone();
        let mut before = Recipe::with_profiles(&metadata, &profiles);
        before.panels.set(Panel::Detail, PanelState::Off);
        c.save_edit(
            id,
            &path,
            &crate::storage::Identity::read(&path)?,
            &before,
            &ExportOptions::default(),
            HistoryUpdate::Keep,
        )?;
        let mut sharpening = GroupSelection::none();
        sharpening.set(
            settings_groups::SettingGroup::Sharpening,
            settings_groups::GroupInclusion::Included,
        );
        let source = Settings {
            recipe: source,
            metadata: metadata.clone(),
        };
        let result = synchronize(
            &mut c,
            Some(&SyncSource::Open(Box::new(source.clone()))),
            &BatchChange::Settings(sharpening.clone()),
            &[target(id, &path)],
            &DevelopDefaults::default(),
            &Decoding::default(),
            &BatchProgress::new("Sync", 0),
        );
        assert!(result.failed.is_empty(), "{:?}", result.failed);
        let saved = c.load_edit(id, &path)?.unwrap().recipe;
        // What Develop makes of the same change.
        let transferred = settings_groups::transfer(
            Source {
                recipe: &source.recipe,
                metadata: &metadata,
            },
            &before,
            &sharpening,
            Target {
                metadata: &metadata,
                profiles: &profiles,
            },
            &crate::lens::lensfun::installed::Handle::none(),
        )
        .recipe;
        let mut develop = crate::edit_session::EditSession::default();
        *develop.setup_mut() = before;
        develop.change(None, |r| *r = transferred);
        assert_eq!(saved.panels.state(Panel::Detail), PanelState::On);
        assert_eq!(saved, *develop.recipe());
        Ok(())
    }

    #[test]
    fn match_total_exposures_evens_out_aperture_shutter_and_iso() -> Result<()> {
        let camera = |aperture: f32, shutter: f32, iso: f32| crate::camera_data::Metadata {
            aperture,
            shutter,
            iso,
            ..Default::default()
        };
        let source = Settings {
            recipe: Recipe {
                exposure: 0.5,
                ..Default::default()
            },
            metadata: camera(4., 1. / 125., 100.),
        };
        // A stop more light (1/60 s): a stop less Exposure. Twice the ISO and a stop
        // smaller aperture cancel out.
        assert!(
            (matched_exposure(&source, &camera(4., 1. / 62.5, 100.)).unwrap() + 0.5).abs() < 1e-4
        );
        assert!(
            (matched_exposure(&source, &camera(5.6568, 1. / 125., 200.)).unwrap() - 0.5).abs()
                < 1e-3
        );
        assert_eq!(
            matched_exposure(&source, &camera(0., 1. / 125., 100.)),
            None
        );
        // On photos without those settings it says so and leaves them alone.
        let Fixture {
            _dir,
            catalog: mut c,
            photos,
        } = catalog()?;
        let result = synchronize(
            &mut c,
            Some(&SyncSource::Open(Box::new(source))),
            &BatchChange::MatchTotalExposures,
            &[target(photos[1].0, &photos[1].1)],
            &DevelopDefaults::default(),
            &Decoding::default(),
            &BatchProgress::new("Sync", 0),
        );
        assert!(result.synced.is_empty());
        assert!(
            result.failed[0].reason.contains("aperture"),
            "{:?}",
            result.failed
        );
        Ok(())
    }

    /// From the Library the source is a photo not open: its saved edit is what the
    /// others take, read with them.
    #[test]
    fn sync_from_a_photo_not_open_takes_its_saved_edit() -> Result<()> {
        let Fixture {
            _dir,
            catalog: mut c,
            photos,
        } = catalog()?;
        let (source_id, source_path) = photos[0].clone();
        let metadata =
            crate::photo::open(&source_path, &crate::photo::LensProfiles::none())?.metadata;
        let (profiles, _) = crate::camera_profiles::ProfileLibrary::none().installed(&metadata);
        let mut edit = Recipe::with_profiles(&metadata, &profiles);
        edit.exposure = 0.7;
        c.save_edit(
            source_id,
            &source_path,
            &crate::storage::Identity::read(&source_path)?,
            &edit,
            &ExportOptions::default(),
            HistoryUpdate::Keep,
        )?;
        let result = synchronize(
            &mut c,
            Some(&SyncSource::Photo(target(source_id, &source_path))),
            &BatchChange::Settings(GroupSelection::default()),
            &[target(photos[1].0, &photos[1].1)],
            &DevelopDefaults::default(),
            &Decoding::default(),
            &BatchProgress::new("Sync", 0),
        );
        assert!(result.failed.is_empty(), "{:?}", result.failed);
        assert_eq!(result.synced.len(), 1);
        let saved = c.load_edit(photos[1].0, &photos[1].1)?.unwrap().recipe;
        assert_eq!(saved.exposure, 0.7);
        Ok(())
    }

    /// A source whose edit is protected (its file changed since) gives nothing: the
    /// camera defaults are not its settings.
    #[test]
    fn sync_from_a_protected_photo_changes_nothing() -> Result<()> {
        let Fixture {
            _dir,
            catalog: mut c,
            photos,
        } = catalog()?;
        let (source_id, source_path) = photos[0].clone();
        let edit = Recipe {
            exposure: 0.7,
            ..Default::default()
        };
        c.save_edit(
            source_id,
            &source_path,
            &crate::storage::Identity::read(&source_path)?,
            &edit,
            &ExportOptions::default(),
            HistoryUpdate::Keep,
        )?;
        {
            use std::io::Write;
            std::fs::OpenOptions::new()
                .append(true)
                .open(&source_path)?
                .write_all(b"\0")?;
        }
        let result = synchronize(
            &mut c,
            Some(&SyncSource::Photo(target(source_id, &source_path))),
            &BatchChange::Settings(GroupSelection::default()),
            &[target(photos[1].0, &photos[1].1)],
            &DevelopDefaults::default(),
            &Decoding::default(),
            &BatchProgress::new("Sync", 0),
        );
        assert!(result.synced.is_empty());
        assert_eq!(result.failed.len(), 1, "{:?}", result.failed);
        assert_eq!(result.failed[0].name, "a.dng");
        assert!(
            result.failed[0].reason.contains("protected"),
            "{:?}",
            result.failed
        );
        assert!(c.load_edit(photos[1].0, &photos[1].1)?.is_none());
        Ok(())
    }

    #[test]
    fn a_history_this_release_cant_read_is_not_replaced() -> Result<()> {
        // What a newer release might store: a format this one can't read.
        let newer = {
            use std::io::Write;
            let mut z = flate2::write::ZlibEncoder::new(Vec::new(), Default::default());
            z.write_all(br#"{"version": 99}"#)?;
            z.finish()?
        };
        for (stored, why) in [
            (newer, "from a newer release"),
            (b"not zlib".to_vec(), "can't be read"),
        ] {
            let Fixture {
                _dir,
                catalog: mut c,
                photos,
            } = catalog()?;
            let metadata =
                crate::photo::open(&photos[0].1, &crate::photo::LensProfiles::none())?.metadata;
            let source = Settings {
                recipe: Recipe {
                    exposure: 0.3,
                    ..Default::default()
                },
                metadata,
            };
            let (id, path) = (photos[1].0, photos[1].1.clone());
            c.save_edit(
                id,
                &path,
                &crate::storage::Identity::read(&path)?,
                &Recipe::default(),
                &ExportOptions::default(),
                HistoryUpdate::Keep,
            )?;
            c.db_for_tests().execute(
                "INSERT INTO develop_history(photo, data) VALUES (?, ?)",
                rusqlite::params![id.0, stored],
            )?;
            let result = synchronize(
                &mut c,
                Some(&SyncSource::Open(Box::new(source))),
                &BatchChange::Settings(GroupSelection::default()),
                &[target(id, &path)],
                &DevelopDefaults::default(),
                &Decoding::default(),
                &BatchProgress::new("Sync", 0),
            );
            assert_eq!(result.failed.len(), 1, "{:?}", result.failed);
            let failed = format!("{:?}", result.failed);
            assert!(failed.contains(why), "{failed}");
            assert_eq!(c.load_edit(id, &path)?.unwrap().recipe.exposure, 0.);
            let kept: Vec<u8> = c.db_for_tests().query_row(
                "SELECT data FROM develop_history WHERE photo=?",
                [id.0],
                |r| r.get(0),
            )?;
            assert_eq!(kept, stored);
        }
        Ok(())
    }

    #[test]
    fn a_lightroom_edit_that_cant_be_read_fails_its_photo_and_notes_are_reported() -> Result<()> {
        let Fixture {
            _dir,
            catalog: mut c,
            photos,
        } = catalog()?;
        let metadata =
            crate::photo::open(&photos[0].1, &crate::photo::LensProfiles::none())?.metadata;
        let mut recipe = Recipe::default();
        recipe.upright.mode = crate::model::transform::UprightMode::Guided;
        recipe.exposure = 0.3;
        let source = Settings { recipe, metadata };
        // Settings cut off mid-value.
        c.db_for_tests().execute(
            "UPDATE photos SET lightroom_develop='s = { Exposure2012 = ' WHERE id=?",
            [photos[1].0.0],
        )?;
        let targets = [
            target(photos[1].0, &photos[1].1),
            target(photos[2].0, &photos[2].1),
        ];
        let result = synchronize(
            &mut c,
            Some(&SyncSource::Open(Box::new(source))),
            &BatchChange::Settings(GroupSelection::default()),
            &targets,
            &DevelopDefaults::default(),
            &Decoding::default(),
            &BatchProgress::new("Sync", 0),
        );
        assert_eq!(result.failed.len(), 1, "{:?}", result.failed);
        assert!(result.failed[0].reason.contains("Lightroom edit"));
        assert!(c.load_edit(photos[1].0, &photos[1].1)?.is_none());
        // Guided Upright can't move without this photo's guides: said, not hidden.
        assert_eq!(result.synced.len(), 1);
        assert!(
            result.notes.iter().any(|n| n.note.contains("Guided")),
            "{:?}",
            result.notes
        );
        Ok(())
    }

    #[test]
    fn photos_without_an_edit_start_from_the_raw_defaults_and_lightroom_edits_from_adobe_default()
    -> Result<()> {
        let Fixture {
            _dir,
            catalog: mut c,
            photos,
        } = catalog()?;
        let lightroom_text = "s = { Exposure2012 = 0.25 }";
        c.db_for_tests().execute(
            "UPDATE photos SET lightroom_develop=? WHERE id=?",
            rusqlite::params![lightroom_text, photos[1].0.0],
        )?;
        let metadata =
            crate::photo::open(&photos[0].1, &crate::photo::LensProfiles::none())?.metadata;
        let (profiles, _) = crate::camera_profiles::ProfileLibrary::none().installed(&metadata);
        let mut source = Recipe::with_profiles(&metadata, &profiles);
        source.effects.clarity = 0.2;
        let source = Settings {
            recipe: source,
            metadata: metadata.clone(),
        };
        let targets = [
            target(photos[1].0, &photos[1].1),
            target(photos[2].0, &photos[2].1),
        ];
        let mut clarity = GroupSelection::none();
        clarity.set(
            settings_groups::SettingGroup::Clarity,
            settings_groups::GroupInclusion::Included,
        );
        let defaults = crate::raw_defaults::brighter_defaults();
        let result = synchronize(
            &mut c,
            Some(&SyncSource::Open(Box::new(source.clone()))),
            &BatchChange::Settings(clarity),
            &targets,
            &defaults,
            &Decoding::default(),
            &BatchProgress::new("Sync", 0),
        );
        assert!(result.failed.is_empty(), "{:?}", result.failed);
        let starting =
            |id: PhotoId| match &result.synced.iter().find(|s| s.id == id).unwrap().before {
                EditBefore::None { starting } => (**starting).clone(),
                EditBefore::Saved(_) => panic!("photo {id} had no edit"),
            };
        // The Lightroom edit is relative to Adobe Default, whatever the raw defaults.
        let converted =
            crate::lr_develop::convert_develop(lightroom_text, &metadata, &profiles, None)?.0;
        assert_eq!(starting(photos[1].0), converted);
        assert_eq!(converted.exposure, 0.25);
        // The photo without one starts from the raw defaults.
        let start = starting(photos[2].0);
        assert_eq!(start, defaults.resolve(&metadata, &profiles).recipe);
        assert_eq!(start.exposure, 0.7);
        let saved = c.load_edit(photos[2].0, &photos[2].1)?.unwrap().recipe;
        assert_eq!((saved.exposure, saved.effects.clarity), (0.7, 0.2));

        // A raw default that can't be used is reported as such, not as a Lightroom edit.
        let missing = DevelopDefaults::with_presets(
            crate::raw_defaults::RawDefaults {
                master: crate::raw_defaults::DefaultChoice::Preset {
                    id: "gone".into(),
                    name: "Gone".into(),
                },
                ..Default::default()
            },
            |_| None,
        );
        let result = synchronize(
            &mut c,
            Some(&SyncSource::Open(Box::new(source))),
            &BatchChange::Settings(GroupSelection::default()),
            &[target(photos[0].0, &photos[0].1)],
            &missing,
            &Decoding::default(),
            &BatchProgress::new("Sync", 0),
        );
        let notes: Vec<_> = result.notes.iter().map(|n| n.note.as_str()).collect();
        assert!(
            notes.iter().any(|n| n.contains("‘Gone’ is missing")),
            "{notes:?}"
        );
        assert!(!notes.iter().any(|n| n.contains("Lightroom")), "{notes:?}");
        Ok(())
    }

    /// Parallel non-measuring sync preserves target order for both synced and
    /// failed photos, and stops immediately without saving when cancelled.
    #[test]
    fn parallel_sync_preserves_order_and_honours_cancel() -> Result<()> {
        let mut f = catalog()?;
        let png = scenes(&mut f, &["p1.png", "p2.png", "p3.png", "p4.png"])?;
        std::fs::remove_file(&png[1].1)?;
        std::fs::remove_file(&png[3].1)?;
        let targets: Vec<_> = png.iter().map(|(id, p)| target(*id, p)).collect();
        let source = Settings {
            recipe: Recipe {
                exposure: 0.75,
                ..Default::default()
            },
            metadata: Default::default(),
        };
        let mut exposure = GroupSelection::none();
        exposure.set(
            settings_groups::SettingGroup::Exposure,
            settings_groups::GroupInclusion::Included,
        );
        let change = BatchChange::Settings(exposure);
        let cancelled = BatchProgress::new("Sync", targets.len());
        assert!(cancelled.cancel());
        let aborted = synchronize(
            &mut f.catalog,
            Some(&SyncSource::Open(Box::new(source.clone()))),
            &change,
            &targets,
            &DevelopDefaults::default(),
            &Decoding::default(),
            &cancelled,
        );
        assert!(aborted.cancelled);
        assert!(aborted.synced.is_empty() && aborted.failed.is_empty());
        assert!(f.catalog.load_edit(png[0].0, &png[0].1)?.is_none());

        let result = synchronize(
            &mut f.catalog,
            Some(&SyncSource::Open(Box::new(source))),
            &change,
            &targets,
            &DevelopDefaults::default(),
            &Decoding::default(),
            &BatchProgress::new("Sync", targets.len()),
        );
        assert!(!result.cancelled);
        let synced_ids: Vec<_> = result.synced.iter().map(|s| s.id).collect();
        let failed_names: Vec<_> = result.failed.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(synced_ids, [png[0].0, png[2].0]);
        assert_eq!(failed_names, ["p2.png", "p4.png"]);
        for (id, path) in [&png[0], &png[2]] {
            assert_eq!(
                f.catalog.load_edit(*id, path)?.unwrap().recipe.exposure,
                0.75
            );
        }
        Ok(())
    }

    /// Syncing a Background mask generates a Subject raster for unmasked
    /// targets, persists it in the catalog's bitmap store, reuses a target's
    /// existing Subject raster without calling the generator, and reports
    /// `NothingFound` when the model finds no subject.
    #[test]
    fn sync_generates_ai_masks_persists_bitmaps_and_reuses_existing() -> Result<()> {
        use crate::model::masks::{
            BITMAP_SAMPLING, BitmapMask, BitmapSource, FEATURE_SUBJECT, LocalAdjust, MaskComponent,
            MaskGroup, MaskShape,
        };
        use crate::model::settings_groups::{
            GeneratedRaster, GroupInclusion, LeftOff, MaskOutcome, SettingGroup,
        };
        use crate::storage::bitmaps::Bitmap;
        use crate::storage::mask_assets;
        use std::sync::atomic::AtomicUsize;

        let mut f = catalog()?;
        let png = scenes(&mut f, &["p1.png", "p2.png", "p3.png"])?;

        // Give p2 an existing Subject mask so syncing Background reuses its
        // raster without invoking the generator.
        let existing_id = mask_assets::register(Bitmap {
            width: 4,
            height: 4,
            channels: 1,
            depth: 1,
            data: vec![200u8; 16],
        })?;
        let existing_bitmap = BitmapMask {
            id: existing_id,
            width: 4,
            height: 4,
            sampling: BITMAP_SAMPLING,
            source: Some(BitmapSource {
                feature: FEATURE_SUBJECT.into(),
                model: "existing".into(),
                input: "0123456789abcdef".into(),
            }),
        };
        let p2_before = Recipe {
            masks: vec![MaskGroup {
                name: "Subject".into(),
                components: vec![MaskComponent::new(MaskShape::Bitmap(
                    existing_bitmap.clone(),
                ))],
                ..Default::default()
            }],
            ..Default::default()
        };
        let p2_id_file = crate::storage::Identity::read(&png[1].1)?;
        f.catalog.save_edits(&[EditToSave {
            id: png[1].0,
            original: (&png[1].1).into(),
            source: &p2_id_file,
            recipe: &p2_before,
            export: &ExportOptions::default(),
            history: HistoryUpdate::Keep,
        }])?;

        // Source photo has a Background mask (inverted Subject) with cooler WB.
        let mut bg_comp = MaskComponent::new(MaskShape::Bitmap(BitmapMask {
            id: format!("sha256:{}", "a".repeat(64)),
            width: 4,
            height: 4,
            sampling: BITMAP_SAMPLING,
            source: Some(BitmapSource {
                feature: FEATURE_SUBJECT.into(),
                model: "src".into(),
                input: "fedcba9876543210".into(),
            }),
        }));
        bg_comp.invert = true;
        let source = Settings {
            recipe: Recipe {
                masks: vec![MaskGroup {
                    name: "Background".into(),
                    components: vec![bg_comp],
                    adjust: LocalAdjust {
                        temperature: -0.25,
                        ..Default::default()
                    },
                    ..Default::default()
                }],
                ..Default::default()
            },
            metadata: Default::default(),
        };
        let mut masking = GroupSelection::none();
        masking.set(SettingGroup::Masking, GroupInclusion::Included);

        let calls = Arc::new(AtomicUsize::new(0));
        let calls_for_fake = calls.clone();
        let generated_id = Arc::new(Mutex::new(String::new()));
        let generated_id_for_fake = generated_id.clone();
        let client = BatchMaskClient::fake(move |feature, _img, _recipe, _cancel| {
            assert_eq!(feature, FEATURE_SUBJECT);
            let n = calls_for_fake.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                let prepared = mask_assets::prepare(Bitmap {
                    width: 4,
                    height: 4,
                    channels: 1,
                    depth: 1,
                    data: vec![128u8; 16],
                })?;
                let id = prepared.id().to_string();
                *generated_id_for_fake.lock().unwrap() = id.clone();
                Ok(sync_masks::GeneratedMask {
                    raster: GeneratedRaster::Ready(BitmapMask {
                        id,
                        width: 4,
                        height: 4,
                        sampling: BITMAP_SAMPLING,
                        source: Some(BitmapSource {
                            feature: FEATURE_SUBJECT.into(),
                            model: "fake-subject".into(),
                            input: "1111222233334444".into(),
                        }),
                    }),
                    asset: Some(prepared),
                    note: None,
                })
            } else {
                Ok(sync_masks::GeneratedMask {
                    raster: GeneratedRaster::Empty,
                    asset: None,
                    note: None,
                })
            }
        });

        let targets: Vec<_> = png.iter().map(|(id, p)| target(*id, p)).collect();
        let progress = BatchProgress::new("Sync Settings", targets.len());
        let result = synchronize_with(
            &mut f.catalog,
            Some(&SyncSource::Open(Box::new(source))),
            &BatchChange::Settings(masking),
            &targets,
            &DevelopDefaults::default(),
            &Decoding::default(),
            &progress,
            Some(&client),
        );
        assert!(
            !result.cancelled && result.failed.is_empty(),
            "{:?}",
            result.failed
        );
        // Generator ran for p1 and p3 only; p2 reused its own Subject raster.
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(result.synced.len(), 2);

        // Exactly one of p1/p3 got the generated raster and the other got Empty.
        let gen_id = generated_id.lock().unwrap().clone();
        let p1_edit = f.catalog.load_edit(png[0].0, &png[0].1)?;
        let p3_edit = f.catalog.load_edit(png[2].0, &png[2].1)?;
        let got_edit = match (p1_edit, p3_edit) {
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (a, b) => panic!("expected exactly one of p1/p3 to get Background, got ({a:?}, {b:?})"),
        };
        assert_eq!(got_edit.recipe.masks.len(), 1);
        let got_bg = &got_edit.recipe.masks[0];
        assert_eq!(got_bg.name, "Background");
        assert!(got_bg.components[0].invert);
        assert_eq!(got_bg.adjust.temperature, -0.25);
        match &got_bg.components[0].shape {
            MaskShape::Bitmap(b) => assert_eq!(b.id, gen_id),
            other => panic!("expected bitmap mask, got {other:?}"),
        }
        assert!(mask_assets::resolve(&gen_id).is_ok());

        // p2 kept Subject and gained Background reusing its existing Subject raster.
        let p2_edit = f.catalog.load_edit(png[1].0, &png[1].1)?.expect("p2 saved");
        assert_eq!(p2_edit.recipe.masks.len(), 2);
        assert_eq!(p2_edit.recipe.masks[1].name, "Background");
        assert!(p2_edit.recipe.masks[1].components[0].invert);
        assert_eq!(p2_edit.recipe.masks[1].adjust.temperature, -0.25);
        assert_eq!(
            p2_edit.recipe.masks[1].components[0].shape,
            MaskShape::Bitmap(existing_bitmap)
        );

        let sentences = result.masks.sentences(true);
        assert!(
            sentences
                .iter()
                .any(|s| s == "Background added to 2 photos"),
            "{sentences:?}"
        );
        assert!(
            sentences
                .iter()
                .any(|s| s == "Background left off 1 photo (no Subject found)"),
            "{sentences:?}"
        );
        let _ = (MaskOutcome::Added, LeftOff::NothingFound("Subject"));
        Ok(())
    }

    /// Cancelling while AI mask generation is running aborts the batch without
    /// writing any edits to the catalog.
    #[test]
    fn sync_ai_mask_cancel_stops_and_saves_nothing() -> Result<()> {
        use crate::model::masks::{
            BITMAP_SAMPLING, BitmapMask, BitmapSource, FEATURE_SUBJECT, MaskComponent, MaskGroup,
            MaskShape,
        };
        use crate::model::settings_groups::{GroupInclusion, SettingGroup};

        let mut f = catalog()?;
        let png = scenes(&mut f, &["p1.png", "p2.png"])?;
        let mut bg = MaskComponent::new(MaskShape::Bitmap(BitmapMask {
            id: format!("sha256:{}", "b".repeat(64)),
            width: 4,
            height: 4,
            sampling: BITMAP_SAMPLING,
            source: Some(BitmapSource {
                feature: FEATURE_SUBJECT.into(),
                model: "src".into(),
                input: "1111111111111111".into(),
            }),
        }));
        bg.invert = true;
        let source = Settings {
            recipe: Recipe {
                masks: vec![MaskGroup {
                    name: "Background".into(),
                    components: vec![bg],
                    ..Default::default()
                }],
                ..Default::default()
            },
            metadata: Default::default(),
        };
        let mut masking = GroupSelection::none();
        masking.set(SettingGroup::Masking, GroupInclusion::Included);
        let targets: Vec<_> = png.iter().map(|(id, p)| target(*id, p)).collect();
        let progress = Arc::new(BatchProgress::new("Sync Settings", targets.len()));
        let progress_cancel = progress.clone();
        let client = BatchMaskClient::fake(move |_feature, _img, _recipe, cancel| {
            progress_cancel.cancel();
            cancel.check("Batch cancelled")?;
            unreachable!("cancelled")
        });
        let result = synchronize_with(
            &mut f.catalog,
            Some(&SyncSource::Open(Box::new(source))),
            &BatchChange::Settings(masking),
            &targets,
            &DevelopDefaults::default(),
            &Decoding::default(),
            &progress,
            Some(&client),
        );
        assert!(result.cancelled);
        assert!(result.synced.is_empty());
        assert!(f.catalog.load_edit(png[0].0, &png[0].1)?.is_none());
        assert!(f.catalog.load_edit(png[1].0, &png[1].1)?.is_none());
        Ok(())
    }

    /// A generated raster whose compound mask is rejected (e.g. Subject ready
    /// but Sky empty) is kept local and never published into the global
    /// `mask_assets` store.
    #[test]
    fn sync_ai_mask_drops_unused_generated_assets() -> Result<()> {
        use crate::model::masks::{
            BITMAP_SAMPLING, BitmapMask, BitmapSource, FEATURE_SKY, FEATURE_SUBJECT, MaskComponent,
            MaskGroup, MaskShape,
        };
        use crate::model::settings_groups::{GeneratedRaster, GroupInclusion, SettingGroup};
        use crate::storage::bitmaps::Bitmap;
        use crate::storage::mask_assets;

        let mut f = catalog()?;
        let png = scenes(&mut f, &["p1.png"])?;
        let source = Settings {
            recipe: Recipe {
                masks: vec![MaskGroup {
                    name: "Subject and Sky".into(),
                    components: vec![
                        MaskComponent::new(MaskShape::Bitmap(BitmapMask {
                            id: format!("sha256:{}", "d".repeat(64)),
                            width: 4,
                            height: 4,
                            sampling: BITMAP_SAMPLING,
                            source: Some(BitmapSource {
                                feature: FEATURE_SUBJECT.into(),
                                model: "src".into(),
                                input: "1".into(),
                            }),
                        })),
                        MaskComponent::new(MaskShape::Bitmap(BitmapMask {
                            id: format!("sha256:{}", "e".repeat(64)),
                            width: 4,
                            height: 4,
                            sampling: BITMAP_SAMPLING,
                            source: Some(BitmapSource {
                                feature: FEATURE_SKY.into(),
                                model: "src".into(),
                                input: "2".into(),
                            }),
                        })),
                    ],
                    ..Default::default()
                }],
                ..Default::default()
            },
            metadata: Default::default(),
        };
        let mut masking = GroupSelection::none();
        masking.set(SettingGroup::Masking, GroupInclusion::Included);
        let unused_id = Arc::new(Mutex::new(String::new()));
        let unused_id_for_fake = unused_id.clone();
        let client = BatchMaskClient::fake(move |feature, _img, _recipe, _cancel| {
            if feature == FEATURE_SUBJECT {
                // Unique pixel pattern so no other parallel test shares this ID.
                let prepared = mask_assets::prepare(Bitmap {
                    width: 4,
                    height: 4,
                    channels: 1,
                    depth: 1,
                    data: vec![
                        73, 19, 241, 88, 12, 204, 55, 160, 7, 99, 181, 42, 211, 64, 130, 5,
                    ],
                })?;
                let id = prepared.id().to_string();
                *unused_id_for_fake.lock().unwrap() = id.clone();
                Ok(sync_masks::GeneratedMask {
                    raster: GeneratedRaster::Ready(BitmapMask {
                        id,
                        width: 4,
                        height: 4,
                        sampling: BITMAP_SAMPLING,
                        source: Some(BitmapSource {
                            feature: FEATURE_SUBJECT.into(),
                            model: "fake".into(),
                            input: "sub".into(),
                        }),
                    }),
                    asset: Some(prepared),
                    note: None,
                })
            } else {
                Ok(sync_masks::GeneratedMask {
                    raster: GeneratedRaster::Empty,
                    asset: None,
                    note: None,
                })
            }
        });
        let targets = vec![target(png[0].0, &png[0].1)];
        let result = synchronize_with(
            &mut f.catalog,
            Some(&SyncSource::Open(Box::new(source))),
            &BatchChange::Settings(masking),
            &targets,
            &DevelopDefaults::default(),
            &Decoding::default(),
            &BatchProgress::new("Sync Settings", targets.len()),
            Some(&client),
        );
        assert!(result.synced.is_empty());
        let id = unused_id.lock().unwrap().clone();
        assert!(!id.is_empty());
        assert!(
            !mask_assets::is_held(&id),
            "rejected compound mask's raster must not enter global mask_assets"
        );
        Ok(())
    }

    /// Two targets that generate the same raster publish it once, so when the
    /// catalog refuses the batch's save, the raster is discarded rather than
    /// kept unsaved in the global `mask_assets` store.
    #[test]
    fn sync_ai_mask_failed_save_discards_a_raster_two_targets_share() -> Result<()> {
        use crate::model::masks::{
            BITMAP_SAMPLING, BitmapMask, BitmapSource, FEATURE_SUBJECT, MaskComponent, MaskGroup,
            MaskShape,
        };
        use crate::model::settings_groups::{GeneratedRaster, GroupInclusion, SettingGroup};
        use crate::storage::bitmaps::Bitmap;
        use crate::storage::mask_assets;

        let mut f = catalog()?;
        let png = scenes(&mut f, &["p1.png", "p2.png"])?;
        let source = Settings {
            recipe: Recipe {
                masks: vec![MaskGroup {
                    name: "Subject".into(),
                    components: vec![MaskComponent::new(MaskShape::Bitmap(BitmapMask {
                        id: format!("sha256:{}", "f".repeat(64)),
                        width: 4,
                        height: 4,
                        sampling: BITMAP_SAMPLING,
                        source: Some(BitmapSource {
                            feature: FEATURE_SUBJECT.into(),
                            model: "src".into(),
                            input: "1".into(),
                        }),
                    }))],
                    ..Default::default()
                }],
                ..Default::default()
            },
            metadata: Default::default(),
        };
        let mut masking = GroupSelection::none();
        masking.set(SettingGroup::Masking, GroupInclusion::Included);
        let shared_id = Arc::new(Mutex::new(String::new()));
        let shared_id_for_fake = shared_id.clone();
        let client = BatchMaskClient::fake(move |feature, _img, _recipe, _cancel| {
            assert_eq!(feature, FEATURE_SUBJECT);
            // Unique pixel pattern so no other parallel test shares this ID;
            // every target gets the same bytes.
            let prepared = mask_assets::prepare(Bitmap {
                width: 4,
                height: 4,
                channels: 1,
                depth: 1,
                data: vec![
                    31, 167, 2, 249, 118, 53, 190, 77, 9, 222, 140, 61, 199, 14, 103, 236,
                ],
            })?;
            let id = prepared.id().to_string();
            *shared_id_for_fake.lock().unwrap() = id.clone();
            Ok(sync_masks::GeneratedMask {
                raster: GeneratedRaster::Ready(BitmapMask {
                    id,
                    width: 4,
                    height: 4,
                    sampling: BITMAP_SAMPLING,
                    source: Some(BitmapSource {
                        feature: FEATURE_SUBJECT.into(),
                        model: "fake".into(),
                        input: "sub".into(),
                    }),
                }),
                asset: Some(prepared),
                note: None,
            })
        });
        f.catalog.db_for_tests().execute_batch(
            "CREATE TEMP TRIGGER refuse BEFORE UPDATE OF recipe ON photos
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )?;
        let targets: Vec<_> = png.iter().map(|(id, path)| target(*id, path)).collect();
        let result = synchronize_with(
            &mut f.catalog,
            Some(&SyncSource::Open(Box::new(source))),
            &BatchChange::Settings(masking),
            &targets,
            &DevelopDefaults::default(),
            &Decoding::default(),
            &BatchProgress::new("Sync Settings", targets.len()),
            Some(&client),
        );
        assert!(result.synced.is_empty());
        assert_eq!(result.failed.len(), 2, "{:?}", result.failed);
        let id = shared_id.lock().unwrap().clone();
        assert!(!id.is_empty());
        assert!(
            !mask_assets::is_held(&id),
            "a raster published for a save that failed must be discarded"
        );
        Ok(())
    }

    fn write_sony_jpeg_with_marker(path: &Path, marker: [(u32, u32); 2]) -> Result<()> {
        let mut raw_jpg = Vec::new();
        image::RgbImage::from_pixel(96, 64, image::Rgb([120, 140, 160])).write_to(
            &mut std::io::Cursor::new(&mut raw_jpg),
            image::ImageFormat::Jpeg,
        )?;
        // Build a minimal little-endian TIFF with Make="SONY", ExifIFD -> MakerNote -> 0x2049.
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II*\0");
        tiff.extend_from_slice(&8u32.to_le_bytes()); // IFD0 at 8
        let ifd0_entries = 2u16;
        let ifd0_size = 2 + 12 * usize::from(ifd0_entries) + 4;
        let make_bytes = b"SONY\0";
        let make_off = (8 + ifd0_size) as u32;
        let exif_off = make_off + make_bytes.len() as u32;
        let exif_size = 2 + 12 + 4;
        let mn_off = exif_off + exif_size as u32;
        let mn_header = b"SONY DSC \0\0\0";
        let mn_dir_off = mn_off + mn_header.len() as u32;
        let mn_dir_size = 2 + 12 + 4;
        let rat_off = mn_dir_off + mn_dir_size as u32;
        let rat_bytes: Vec<u8> = marker
            .iter()
            .flat_map(|&(n, d)| n.to_le_bytes().into_iter().chain(d.to_le_bytes()))
            .collect();
        let mn_len = (mn_header.len() + mn_dir_size + rat_bytes.len()) as u32;

        // IFD0: Make (0x010f) and ExifIFD (0x8769)
        tiff.extend_from_slice(&ifd0_entries.to_le_bytes());
        tiff.extend_from_slice(&0x010fu16.to_le_bytes());
        tiff.extend_from_slice(&2u16.to_le_bytes()); // ASCII
        tiff.extend_from_slice(&(make_bytes.len() as u32).to_le_bytes());
        tiff.extend_from_slice(&make_off.to_le_bytes());
        tiff.extend_from_slice(&0x8769u16.to_le_bytes());
        tiff.extend_from_slice(&4u16.to_le_bytes()); // LONG
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&exif_off.to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes());
        tiff.extend_from_slice(make_bytes);
        // ExifIFD: MakerNote (0x927c)
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend_from_slice(&0x927cu16.to_le_bytes());
        tiff.extend_from_slice(&7u16.to_le_bytes()); // UNDEFINED
        tiff.extend_from_slice(&mn_len.to_le_bytes());
        tiff.extend_from_slice(&mn_off.to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes());
        // MakerNote: header + IFD with 0x2049 (2 RATIONALs)
        tiff.extend_from_slice(mn_header);
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend_from_slice(&0x2049u16.to_le_bytes());
        tiff.extend_from_slice(&5u16.to_le_bytes()); // RATIONAL
        tiff.extend_from_slice(&2u32.to_le_bytes());
        tiff.extend_from_slice(&rat_off.to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes());
        tiff.extend_from_slice(&rat_bytes);

        // Insert APP1 Exif right after SOI (0xFF 0xD8).
        let mut out = Vec::with_capacity(raw_jpg.len() + tiff.len() + 10);
        out.extend_from_slice(&raw_jpg[..2]);
        out.extend_from_slice(&[0xff, 0xe1]);
        let seg_len = (2 + 6 + tiff.len()) as u16;
        out.extend_from_slice(&seg_len.to_be_bytes());
        out.extend_from_slice(b"Exif\0\0");
        out.extend_from_slice(&tiff);
        out.extend_from_slice(&raw_jpg[2..]);
        std::fs::write(path, out)?;
        Ok(())
    }

    #[test]
    fn batch_apply_aspect_marker_crops_marked_photos_and_preserves_edits_and_existing_crops()
    -> Result<()> {
        let mut f = catalog()?;
        let folder = f.photos[0].1.parent().unwrap().to_path_buf();
        let p_marked = folder.join("marked.jpg");
        let p_edited = folder.join("edited.jpg");
        let p_rotated = folder.join("rotated.jpg");
        let p_cropped = folder.join("cropped.jpg");
        let p_small_trim = folder.join("small_trim.jpg");
        let p_unmarked = folder.join("unmarked.jpg");
        write_sony_jpeg_with_marker(&p_marked, [(235, 100), (1, 1)])?;
        write_sony_jpeg_with_marker(&p_edited, [(235, 100), (1, 1)])?;
        write_sony_jpeg_with_marker(&p_rotated, [(235, 100), (1, 1)])?;
        write_sony_jpeg_with_marker(&p_cropped, [(235, 100), (1, 1)])?;
        write_sony_jpeg_with_marker(&p_small_trim, [(235, 100), (1, 1)])?;
        write_sony_jpeg_with_marker(&p_unmarked, [(0, 0), (0, 0)])?;
        f.catalog.add_folder(&folder)?;
        let all = f.catalog.photos()?;
        let by_name = |name: &str| {
            let p = all.iter().find(|p| p.filename == name).unwrap();
            (p.id, p.path.clone())
        };
        let (id_marked, _) = by_name("marked.jpg");
        let (id_edited, _) = by_name("edited.jpg");
        let (id_rotated, _) = by_name("rotated.jpg");
        let (id_cropped, _) = by_name("cropped.jpg");
        let (id_small_trim, _) = by_name("small_trim.jpg");
        let (id_unmarked, _) = by_name("unmarked.jpg");

        // Give `edited.jpg` an exposure adjustment, `rotated.jpg` a 90° user rotation,
        // and `cropped.jpg` an existing manual crop.
        let save_recipe =
            |cat: &mut Catalog, id: PhotoId, path: &Path, recipe: Recipe| -> Result<()> {
                let id_file = crate::storage::Identity::read(path)?;
                let edit = EditToSave {
                    id,
                    original: path.into(),
                    source: &id_file,
                    recipe: &recipe,
                    export: &ExportOptions::default(),
                    history: HistoryUpdate::Keep,
                };
                cat.save_edits(&[edit])?;
                Ok(())
            };
        save_recipe(
            &mut f.catalog,
            id_edited,
            &p_edited,
            Recipe {
                exposure: 1.25,
                ..Default::default()
            },
        )?;
        save_recipe(
            &mut f.catalog,
            id_rotated,
            &p_rotated,
            Recipe {
                rotation: 1,
                ..Default::default()
            },
        )?;
        save_recipe(
            &mut f.catalog,
            id_cropped,
            &p_cropped,
            Recipe {
                crop: [0.1, 0.1, 0.9, 0.9],
                ..Default::default()
            },
        )?;
        save_recipe(
            &mut f.catalog,
            id_small_trim,
            &p_small_trim,
            Recipe {
                crop: [0.0005, 0., 1., 1.],
                ..Default::default()
            },
        )?;

        let targets = vec![
            target(id_marked, &p_marked),
            target(id_edited, &p_edited),
            target(id_rotated, &p_rotated),
            target(id_cropped, &p_cropped),
            target(id_small_trim, &p_small_trim),
            target(id_unmarked, &p_unmarked),
        ];
        let result = run(
            &mut f.catalog,
            &BatchChange::ApplyAspectMarker,
            &targets,
            &BatchProgress::new("Apply Camera Aspect Marker", targets.len()),
        );
        assert!(result.failed.is_empty(), "{:?}", result.failed);
        // Only `marked.jpg`, `edited.jpg`, and `rotated.jpg` should be changed.
        assert_eq!(result.synced.len(), 3);
        let ids: Vec<PhotoId> = result.synced.iter().map(|s| s.id).collect();
        assert!(ids.contains(&id_marked));
        assert!(ids.contains(&id_edited));
        assert!(ids.contains(&id_rotated));

        let m = ((1.0 - 1.5 / 2.35) / 2.0) as f32;
        let check_235 = |crop: [f32; 4]| {
            assert!((crop[0] - 0.0).abs() < 1e-5, "{crop:?}");
            assert!((crop[1] - m).abs() < 1e-5, "{crop:?}");
            assert!((crop[2] - 1.0).abs() < 1e-5, "{crop:?}");
            assert!((crop[3] - (1.0 - m)).abs() < 1e-5, "{crop:?}");
        };
        let rec_marked = f
            .catalog
            .edit_record(id_marked)?
            .saved_for(&crate::storage::Identity::read(&p_marked)?)?
            .unwrap();
        check_235(rec_marked.recipe.crop);

        let rec_edited = f
            .catalog
            .edit_record(id_edited)?
            .saved_for(&crate::storage::Identity::read(&p_edited)?)?
            .unwrap();
        check_235(rec_edited.recipe.crop);
        assert!((rec_edited.recipe.exposure - 1.25).abs() < 1e-6);

        // User-rotated (90° CW) photo gets the rotated vertical 1:2.35 crop.
        let rec_rotated = f
            .catalog
            .edit_record(id_rotated)?
            .saved_for(&crate::storage::Identity::read(&p_rotated)?)?
            .unwrap();
        assert!((rec_rotated.recipe.crop[0] - m).abs() < 1e-5);
        assert!((rec_rotated.recipe.crop[1] - 0.0).abs() < 1e-5);
        assert!((rec_rotated.recipe.crop[2] - (1.0 - m)).abs() < 1e-5);
        assert!((rec_rotated.recipe.crop[3] - 1.0).abs() < 1e-5);

        let rec_cropped = f
            .catalog
            .edit_record(id_cropped)?
            .saved_for(&crate::storage::Identity::read(&p_cropped)?)?
            .unwrap();
        assert_eq!(rec_cropped.recipe.crop, [0.1, 0.1, 0.9, 0.9]);

        let rec_small_trim = f
            .catalog
            .edit_record(id_small_trim)?
            .saved_for(&crate::storage::Identity::read(&p_small_trim)?)?
            .unwrap();
        assert_eq!(rec_small_trim.recipe.crop, [0.0005, 0., 1., 1.]);

        assert!(
            f.catalog
                .edit_record(id_unmarked)?
                .saved_for(&crate::storage::Identity::read(&p_unmarked)?)?
                .is_none(),
            "unmarked photo must remain unedited"
        );
        Ok(())
    }
}
