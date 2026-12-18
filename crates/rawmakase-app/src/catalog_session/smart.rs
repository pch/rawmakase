//! Smart collections' members. Working them out at 100,000 photos runs on a
//! background thread with a cancellable read-only catalog connection of its
//! own, never on the UI thread.
//!
//! A job is started for one query revision and one local day, with the rules
//! as the session lists them; the worker reads everything else the rules see
//! from the catalog: the photos, their folders' paths, the static
//! collections they are in, their keywords with ancestors and synonyms, their
//! title, caption, copyright, creators and note, photo info, and (only when a
//! rule asks) when each edit was saved and what it does. Each photo or virtual
//! copy is one [`Entry`].
//!
//! Rating, flag and label edits ([`CatalogSession::set_ratings`]) cancel and
//! interrupt any in-flight evaluation before acquiring SQLite's write lock,
//! and once a baseline for the current day is ready they re-evaluate only the
//! changed photos via indexed lookups instead of rescanning the entire
//! catalog. Every other catalog mutation cancels and interrupts any running
//! job and falls back to a full re-evaluation. A result for an older revision
//! or another day is dropped, and a new job starts; a failed read keeps no
//! members and shows its error until the revision or the day changes.
use super::CatalogSession;
use crate::catalog::{
    Catalog, CatalogLocation, CollectionId, CollectionKind, FolderId, KeywordNode, PhotoId,
    ReadInterrupt, RulePhoto,
};
use crate::collection_rules::{Clock, Date, EditFacts, Entry, Group, Matcher, Unsupported};
use anyhow::Result;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc::{Receiver, TryRecvError, channel},
};

/// Maximum number of rating-changed photos evaluated incrementally before
/// falling back to a parallel full-catalog scan.
const INCREMENTAL_LIMIT: usize = 256;

/// Each smart collection's photos, or the rule that keeps it from listing
/// any.
pub type Members = HashMap<CollectionId, Result<HashSet<PhotoId>, Unsupported>>;

/// A keyword's synonyms, by keyword id.
pub type Synonyms = HashMap<i64, Vec<String>>;

/// What the session knows of smart collections' members now.
#[derive(Debug, PartialEq)]
pub enum SmartStatus<'a> {
    /// No smart collection, nothing to work out.
    None,
    /// Being worked out for the current revision and day.
    Pending,
    Ready(&'a Members),
    /// The catalog could not be read; no members are known.
    Failed(&'a str),
}

/// The members known, and the job working them out.
#[derive(Default)]
pub(super) struct Smart {
    /// The revision and clock (day and week start) of `result`.
    at: Option<(u64, Clock)>,
    result: Option<Result<Members, String>>,
    /// Photos whose rating/flag/label changed since `at` while `result` holds
    /// a valid `Ok(Members)` baseline for the same clock. `None` means a full
    /// catalog evaluation is required.
    incremental: Option<HashSet<PhotoId>>,
    job: Option<Job>,
    /// No full evaluation starts ([`CatalogSession::hold_smart`]).
    held: bool,
    #[cfg(test)]
    last_job_was_incremental: Option<bool>,
}

impl Smart {
    /// Whether an active (uncancelled) background smart-collection evaluation
    /// is currently running.
    pub(super) fn is_running(&self) -> bool {
        self.job
            .as_ref()
            .is_some_and(|job| !job.signal.is_cancelled())
    }

    /// Cancels and interrupts any background smart-collection read currently
    /// running so a foreground catalog write does not wait on its SQLite
    /// shared lock.
    pub(super) fn cancel_running(&self) {
        if let Some(job) = &self.job {
            job.signal.cancel();
        }
    }

    /// Invalidates any incremental baseline and cancels any running job.
    pub(super) fn invalidate_full(&mut self) {
        self.cancel_running();
        self.incremental = None;
    }

    /// Cancels any running job before a rating/flag/label write, or photos
    /// added, and records `ids` for incremental re-evaluation when a baseline
    /// is already ready.
    pub(super) fn note_ratings_changed(&mut self, ids: impl IntoIterator<Item = PhotoId>) {
        self.cancel_running();
        let Some(dirty) = &mut self.incremental else {
            return;
        };
        for id in ids {
            dirty.insert(id);
            if dirty.len() > INCREMENTAL_LIMIT {
                self.incremental = None;
                return;
            }
        }
    }

    /// Cancels any running job and forgets cached state when no smart
    /// collections exist. Keeps tracking a still-running cancelled job until
    /// its worker finishes so a quick restore cannot start a second worker
    /// beside it; [`Self::is_running`] already excludes cancelled jobs.
    pub(super) fn clear(&mut self) {
        self.cancel_running();
        self.at = None;
        self.result = None;
        self.incremental = None;
        if self
            .job
            .as_ref()
            .is_some_and(|job| !matches!(job.rx.try_recv(), Err(TryRecvError::Empty)))
        {
            self.job = None;
        }
    }
}

/// Shared cancellation flag and SQLite interrupt handle for one background
/// smart-collection evaluation job.
struct CancelSignal {
    cancelled: Arc<AtomicBool>,
    interrupt: Mutex<Option<ReadInterrupt>>,
}

impl CancelSignal {
    fn new() -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
            interrupt: Mutex::new(None),
        }
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        if let Some(interrupt) = self
            .interrupt
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            interrupt.cancel();
        }
    }

    /// Attaches the connection's interrupt handle. Returns `false` if the job
    /// was already cancelled before attachment.
    fn attach(&self, interrupt: ReadInterrupt) -> bool {
        let mut slot = self.interrupt.lock().unwrap_or_else(|e| e.into_inner());
        if self.cancelled.load(Ordering::Acquire) {
            interrupt.cancel();
            return false;
        }
        *slot = Some(interrupt);
        true
    }
}

/// Result produced by one background smart-collection job.
enum Outcome {
    Full(Members),
    Incremental(Delta),
}

/// Re-evaluated memberships for a small set of photos whose ratings changed.
struct Delta {
    evaluated: Vec<PhotoId>,
    matches: HashMap<CollectionId, Result<HashSet<PhotoId>, Unsupported>>,
}

struct Job {
    at: (u64, Clock),
    rx: Receiver<Result<Outcome, String>>,
    signal: Arc<CancelSignal>,
    /// Alias of `signal.cancelled` for tests inspecting job cancellation.
    #[cfg(test)]
    cancel: Arc<AtomicBool>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.signal.cancel();
    }
}

/// Applies `delta` to `baseline` in place. Returns `false` if a collection is
/// missing from `baseline` (caller falls back to a full re-evaluation).
fn apply_delta(baseline: &mut Members, delta: Delta) -> bool {
    for (id, entry) in delta.matches {
        match entry {
            Ok(matched) => {
                let Some(Ok(set)) = baseline.get_mut(&id) else {
                    return false;
                };
                for &photo in &delta.evaluated {
                    if matched.contains(&photo) {
                        set.insert(photo);
                    } else {
                        set.remove(&photo);
                    }
                }
            }
            Err(why) => {
                baseline.insert(id, Err(why));
            }
        }
    }
    true
}

impl CatalogSession {
    /// Whether an active (uncancelled) background smart-collection evaluation
    /// is currently running.
    pub(crate) fn smart_running(&self) -> bool {
        self.smart.is_running()
    }
    /// Cancels any smart-collection job, clears cached state, and reaps the
    /// job slot once the worker has finished when the catalog has no smart
    /// collections.
    pub(crate) fn clear_smart(&mut self) {
        self.smart.clear();
    }
    /// Holds off working smart collections out over the whole catalog, while
    /// a file operation writes it on a connection of its own: that read would
    /// hold up its writes, which can't stop it. Photos added meanwhile are
    /// matched on their own ([`Self::add_photos`]).
    pub(crate) fn hold_smart(&mut self, held: bool) {
        self.smart.held = held;
        if held {
            self.smart.cancel_running();
        }
    }
    /// The members of the catalog's smart collections at this revision on
    /// `clock`'s day: ready, or pending while a job works them out (started
    /// here when none runs for them). Called again once the session's wake
    /// is called.
    pub fn smart_status(&mut self, clock: &Clock) -> SmartStatus<'_> {
        let smart = self.smart_rules_listed();
        let lightroom = self.smart_rules_from_lightroom();
        if smart.is_empty() {
            self.smart.clear();
            return SmartStatus::None;
        }
        // Relative date rules depend on both the local calendar day and
        // week_start (e.g. `thisWeek`): a clock change invalidates any
        // incremental baseline computed under the old clock.
        if self.smart.at.is_some_and(|(_, c)| c != *clock) {
            self.smart.at = None;
            self.smart.result = None;
            self.smart.incremental = None;
        }
        let at = (self.query_revision, *clock);
        if let Some(job) = &self.smart.job {
            match job.rx.try_recv() {
                Ok(result) => {
                    let job_at = job.at;
                    self.smart.job = None;
                    if job_at == at {
                        match result {
                            Ok(Outcome::Full(members)) => {
                                self.smart.at = Some(at);
                                self.smart.result = Some(Ok(members));
                                self.smart.incremental = Some(HashSet::new());
                            }
                            Ok(Outcome::Incremental(delta)) => {
                                let applied = match &mut self.smart.result {
                                    Some(Ok(baseline)) => apply_delta(baseline, delta),
                                    _ => false,
                                };
                                if applied {
                                    self.smart.at = Some(at);
                                    self.smart.incremental = Some(HashSet::new());
                                } else {
                                    self.smart.at = None;
                                    self.smart.result = None;
                                    self.smart.incremental = None;
                                }
                            }
                            Err(error) => {
                                self.smart.at = Some(at);
                                self.smart.result = Some(Err(error));
                                self.smart.incremental = None;
                            }
                        }
                    }
                }
                Err(TryRecvError::Disconnected) => {
                    // Ended without a result: cancelled, or gone.
                    let (job_at, cancelled) = (job.at, job.signal.is_cancelled());
                    self.smart.job = None;
                    if job_at == at && !cancelled {
                        self.smart.at = Some(at);
                        self.smart.result =
                            Some(Err("Smart collections stopped unexpectedly".into()));
                        self.smart.incremental = None;
                    }
                }
                // Working out what no longer applies: it stops at its next
                // check, and the one for now starts once it has.
                Err(TryRecvError::Empty) if job.at != at => {
                    job.signal.cancel();
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if self.smart.at != Some(at) {
            let can_incremental = matches!(self.smart.result, Some(Ok(_)))
                && self.smart.at.is_some_and(|(_, c)| c == *clock)
                && self.smart.incremental.is_some();
            if !can_incremental {
                self.smart.result = None;
                self.smart.incremental = None;
            }
            // One worker at a time: a superseded one is waited for, never
            // left running beside its replacement.
            if self.smart.job.is_none() && (can_incremental || !self.smart.held) {
                let mode = if can_incremental {
                    let ids: Vec<PhotoId> = self
                        .smart
                        .incremental
                        .as_ref()
                        .map(|dirty| dirty.iter().copied().collect())
                        .unwrap_or_default();
                    #[cfg(test)]
                    {
                        self.smart.last_job_was_incremental = Some(true);
                    }
                    Mode::Incremental(ids)
                } else {
                    #[cfg(test)]
                    {
                        self.smart.last_job_was_incremental = Some(false);
                    }
                    Mode::Full
                };
                self.smart.job = Some(start(
                    self.catalog.location().clone(),
                    smart,
                    lightroom,
                    *clock,
                    at,
                    mode,
                    self.wake.clone(),
                ));
            }
            return SmartStatus::Pending;
        }
        match &self.smart.result {
            Some(Ok(members)) => SmartStatus::Ready(members),
            Some(Err(error)) => SmartStatus::Failed(error),
            None => SmartStatus::Pending,
        }
    }
}

impl CatalogSession {
    /// Each smart collection listed, with its rules or why they can't be
    /// read.
    pub fn smart_rules_listed(&self) -> Vec<(CollectionId, Result<Group, Unsupported>)> {
        self.collections
            .iter()
            .filter(|c| c.kind == CollectionKind::Smart)
            .map(|c| {
                let rules = match self.smart_rules.get(&c.id) {
                    Some(rules) => rules.rules().map_err(|e| Unsupported {
                        criteria: String::new(),
                        operation: String::new(),
                        why: format!("Its rules can't be read: {e}"),
                    }),
                    None => Err(Unsupported {
                        criteria: String::new(),
                        operation: String::new(),
                        why: "It has no rules".into(),
                    }),
                };
                (c.id, rules)
            })
            .collect()
    }
    /// The smart collections whose rules were imported from Lightroom: their
    /// Any Searchable Text and Metadata keep Lightroom's meaning, which never
    /// took in a note.
    pub fn smart_rules_from_lightroom(&self) -> HashSet<CollectionId> {
        self.smart_rules
            .iter()
            .filter(|(_, rules)| rules.lightroom().is_some())
            .map(|(id, _)| *id)
            .collect()
    }
}

enum Mode {
    Full,
    Incremental(Vec<PhotoId>),
}

/// Starts working out `smart`'s members on a thread of its own, reading through
/// a cancellable read-only catalog connection.
fn start(
    location: CatalogLocation,
    smart: Vec<(CollectionId, Result<Group, Unsupported>)>,
    lightroom: HashSet<CollectionId>,
    clock: Clock,
    at: (u64, Clock),
    mode: Mode,
    wake: super::Wake,
) -> Job {
    let (tx, rx) = channel();
    let signal = Arc::new(CancelSignal::new());
    #[cfg(test)]
    let cancel = Arc::clone(&signal.cancelled);
    let worker_signal = Arc::clone(&signal);
    crate::raw::spawn_background(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
            || -> Result<Option<Outcome>> {
                if worker_signal.is_cancelled() {
                    return Ok(None);
                }
                let (catalog, interrupt) = crate::catalog_environment::catalogs()
                    .open_read_only(location, Arc::clone(&worker_signal.cancelled))?;
                if !worker_signal.attach(interrupt) {
                    return Ok(None);
                }
                let outcome = match mode {
                    Mode::Full => {
                        let synonyms = catalog.keyword_synonyms()?;
                        let members = evaluate(
                            &catalog,
                            &smart,
                            &lightroom,
                            &clock,
                            &synonyms,
                            &worker_signal.cancelled,
                        )?;
                        Outcome::Full(members)
                    }
                    Mode::Incremental(ids) => {
                        let delta = evaluate_incremental(
                            &catalog,
                            &ids,
                            &smart,
                            &lightroom,
                            &clock,
                            &worker_signal.cancelled,
                        )?;
                        Outcome::Incremental(delta)
                    }
                };
                Ok(Some(outcome))
            },
        ));
        let result = match result {
            Ok(Ok(Some(outcome))) => Some(Ok(outcome)),
            Ok(Ok(None)) => None,
            Ok(Err(e))
                if e.chain()
                    .any(|cause| cause.is::<rawmakase_cancel::Cancelled>())
                    || worker_signal.is_cancelled() =>
            {
                None
            }
            Ok(Err(e)) => Some(Err(format!("Smart collections could not be read: {e}"))),
            Err(_) => Some(Err("Smart collections stopped unexpectedly".into())),
        };
        if let Some(result) = result
            && !worker_signal.is_cancelled()
        {
            let _ = tx.send(result);
        }
        // Also when cancelled: the job for now waits for this one to end.
        drop(tx);
        wake();
    });
    Job {
        at,
        rx,
        signal,
        #[cfg(test)]
        cancel,
    }
}

/// Evaluates `smart` collections for `ids` alone via per-photo indexed catalog
/// lookups, avoiding a full-catalog scan after rating/flag/label changes.
fn evaluate_incremental(
    catalog: &Catalog,
    ids: &[PhotoId],
    smart: &[(CollectionId, Result<Group, Unsupported>)],
    lightroom: &HashSet<CollectionId>,
    clock: &Clock,
    cancel: &AtomicBool,
) -> Result<Delta> {
    let mut matches: HashMap<CollectionId, Result<HashSet<PhotoId>, Unsupported>> = HashMap::new();
    let mut matchers: Vec<(CollectionId, Matcher)> = Vec::new();
    for (id, group) in smart {
        match group
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|g| g.compile(clock))
        {
            Ok(matcher) => {
                matches.insert(*id, Ok(HashSet::new()));
                matchers.push((*id, matcher));
            }
            Err(why) => {
                matches.insert(*id, Err(why));
            }
        }
    }
    if matchers.is_empty() || ids.is_empty() {
        return Ok(Delta {
            evaluated: ids.to_vec(),
            matches,
        });
    }
    let edit_facts = smart
        .iter()
        .any(|(_, g)| g.as_ref().is_ok_and(Group::needs_edit_facts));
    let mut folders: HashMap<FolderId, String> = HashMap::new();
    let mut kw_nodes: HashMap<i64, Option<KeywordNode>> = HashMap::new();
    let mut kw_synonyms: HashMap<i64, Vec<String>> = HashMap::new();
    for &id in ids {
        if cancel.load(Ordering::Relaxed) {
            return Ok(Delta {
                evaluated: Vec::new(),
                matches: HashMap::new(),
            });
        }
        let Some(photo) = catalog.rule_photo(id)? else {
            continue;
        };
        if crate::storage::is_hidden(Path::new(&photo.filename)) {
            continue;
        }
        let folder = match folders.get(&photo.folder) {
            Some(path) => path.clone(),
            None => {
                let path = catalog
                    .folder_path(photo.folder)?
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default();
                folders.insert(photo.folder, path.clone());
                path
            }
        };
        let collections = catalog.static_collection_names_of(id)?.join("\n");
        let kw_ids = catalog.keyword_ids_of(id)?;
        let keyword_terms = if kw_ids.is_empty() {
            String::new()
        } else {
            let mut terms: Vec<String> = Vec::new();
            for kw in kw_ids {
                let mut at = Some(kw);
                let mut visited = HashSet::new();
                while let Some(k) = at {
                    if !visited.insert(k) {
                        break;
                    }
                    let node = match kw_nodes.get(&k) {
                        Some(cached) => cached.clone(),
                        None => {
                            let fetched = catalog.keyword_node(k)?;
                            kw_nodes.insert(k, fetched.clone());
                            fetched
                        }
                    };
                    let Some(node) = node else {
                        break;
                    };
                    if !node.name.trim().is_empty() {
                        terms.push(node.name.clone());
                    }
                    let synonyms = match kw_synonyms.get(&node.id) {
                        Some(cached) => cached.as_slice(),
                        None => {
                            let fetched = catalog.keyword_synonyms_of(node.id)?;
                            kw_synonyms.entry(node.id).or_insert(fetched).as_slice()
                        }
                    };
                    terms.extend(synonyms.iter().cloned());
                    at = node.parent;
                }
            }
            terms.sort_unstable();
            terms.dedup();
            terms.join("\n")
        };
        let text = catalog.rule_texts_of(id)?;
        let creators = text
            .as_ref()
            .map(|t| t.creators.join("\n"))
            .unwrap_or_default();
        let info = catalog.photo_info(id)?;
        let (edited, edit) = if edit_facts {
            let edited = catalog
                .edit_time_of(id)?
                .and_then(|utc| local_date_of(&utc));
            let edit = catalog.edit_facts_of(id)?.unwrap_or_default();
            (edited, edit)
        } else {
            (None, EditFacts::default())
        };
        let entry = Entry {
            id: photo.id,
            is_copy: photo.master.is_some(),
            flag: photo.flag,
            rating: photo.rating,
            label: &photo.label,
            filename: &photo.filename,
            copy_name: &photo.copy_name,
            captured: &photo.captured,
            keywords: &[],
            facets: None,
            folder: &folder,
            collections: &collections,
            keyword_terms: &keyword_terms,
            title: text.as_ref().map_or("", |t| t.title.as_str()),
            caption: text.as_ref().map_or("", |t| t.caption.as_str()),
            note: text.as_ref().map_or("", |t| t.note.as_str()),
            copyright: text.as_ref().map_or("", |t| t.copyright.as_str()),
            creator: &creators,
            info: info.as_ref(),
            gps: text.as_ref().and_then(|t| t.gps),
            edited,
            edit,
        };
        let without_note = Entry { note: "", ..entry };
        for (coll_id, matcher) in &matchers {
            if matcher.matches(if lightroom.contains(coll_id) {
                &without_note
            } else {
                &entry
            }) && let Some(Ok(set)) = matches.get_mut(coll_id)
            {
                set.insert(id);
            }
        }
    }
    Ok(Delta {
        evaluated: ids.to_vec(),
        matches,
    })
}

/// The members of `smart` collections in `catalog` as it is now, relative
/// dates taken from `clock`; those in `lightroom` don't search notes. Stops
/// early, with an empty result, once `cancel` is set.
pub fn evaluate(
    catalog: &Catalog,
    smart: &[(CollectionId, Result<Group, Unsupported>)],
    lightroom: &HashSet<CollectionId>,
    clock: &Clock,
    synonyms: &Synonyms,
    cancel: &AtomicBool,
) -> Result<Members> {
    let mut members = Members::new();
    let mut matchers: Vec<(CollectionId, Matcher)> = Vec::new();
    for (id, group) in smart {
        match group
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|g| g.compile(clock))
        {
            Ok(matcher) => matchers.push((*id, matcher)),
            Err(why) => {
                members.insert(*id, Err(why));
            }
        }
    }
    if matchers.is_empty() {
        return Ok(members);
    }
    let edit_facts = smart
        .iter()
        .any(|(_, g)| g.as_ref().is_ok_and(Group::needs_edit_facts));
    let Some(inputs) = Inputs::read(catalog, edit_facts, synonyms, cancel)? else {
        return Ok(Members::new());
    };
    // Each photo's collections, in the order of `matchers`.
    let hits: Vec<(PhotoId, Vec<usize>)> = inputs
        .photos
        .par_iter()
        .filter_map(|photo| {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            let entry = inputs.entry(photo);
            let without_note = Entry { note: "", ..entry };
            let hits: Vec<usize> = matchers
                .iter()
                .enumerate()
                .filter(|(_, (id, m))| {
                    m.matches(if lightroom.contains(id) {
                        &without_note
                    } else {
                        &entry
                    })
                })
                .map(|(at, _)| at)
                .collect();
            (!hits.is_empty()).then_some((photo.id, hits))
        })
        .collect();
    if cancel.load(Ordering::Relaxed) {
        return Ok(Members::new());
    }
    let mut found: Vec<HashSet<PhotoId>> = vec![HashSet::new(); matchers.len()];
    for (photo, at) in hits {
        for at in at {
            found[at].insert(photo);
        }
    }
    for ((id, _), photos) in matchers.into_iter().zip(found) {
        members.insert(id, Ok(photos));
    }
    Ok(members)
}

/// What the rules read, gathered once.
struct Inputs {
    photos: Vec<RulePhoto>,
    folders: HashMap<FolderId, String>,
    collections: HashMap<PhotoId, String>,
    keywords: HashMap<PhotoId, String>,
    texts: HashMap<PhotoId, (crate::catalog::RuleTexts, String)>,
    infos: HashMap<PhotoId, crate::metadata::PhotoInfo>,
    edited: HashMap<PhotoId, Date>,
    edits: HashMap<PhotoId, EditFacts>,
}
impl Inputs {
    /// None once `cancel` is set, checked between the reads.
    fn read(
        catalog: &Catalog,
        edit_facts: bool,
        synonyms: &Synonyms,
        cancel: &AtomicBool,
    ) -> Result<Option<Self>> {
        let stop = || cancel.load(Ordering::Relaxed);
        let mut photos = catalog.rule_photos()?;
        if stop() {
            return Ok(None);
        }
        // As the session lists them.
        photos.retain(|p| !crate::storage::is_hidden(Path::new(&p.filename)));
        let folders = catalog
            .folder_paths()?
            .into_iter()
            .map(|(id, path)| (id, path.to_string_lossy().into_owned()))
            .collect();
        // Static collections' names, never smart ones', as Lightroom matches.
        let names: HashMap<CollectionId, String> = catalog
            .collections()?
            .into_iter()
            .filter(|c| c.kind == CollectionKind::Collection)
            .map(|c| (c.id, c.name))
            .collect();
        let mut collections: HashMap<PhotoId, String> = HashMap::new();
        for (collection, members) in catalog.collection_photos()? {
            let Some(name) = names.get(&collection) else {
                continue;
            };
            for photo in members {
                let text = collections.entry(photo).or_default();
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(name);
            }
        }
        if stop() {
            return Ok(None);
        }
        let keywords = keyword_terms(
            &catalog.keyword_tree()?,
            &catalog.photo_keyword_ids()?,
            synonyms,
        );
        if stop() {
            return Ok(None);
        }
        let texts = catalog
            .rule_texts()?
            .into_iter()
            .map(|(id, t)| {
                let creators = t.creators.join("\n");
                (id, (t, creators))
            })
            .collect();
        if stop() {
            return Ok(None);
        }
        let infos = catalog.photo_infos()?;
        if stop() {
            return Ok(None);
        }
        let (edited, edits) = if edit_facts {
            let edited = catalog
                .edit_times()?
                .into_iter()
                .filter_map(|(id, utc)| Some((id, local_date_of(&utc)?)))
                .collect();
            (edited, catalog.edit_facts()?)
        } else {
            Default::default()
        };
        Ok(Some(Self {
            photos,
            folders,
            collections,
            keywords,
            texts,
            infos,
            edited,
            edits,
        }))
    }
    fn entry<'a>(&'a self, p: &'a RulePhoto) -> Entry<'a> {
        let text = self.texts.get(&p.id);
        Entry {
            id: p.id,
            is_copy: p.master.is_some(),
            flag: p.flag,
            rating: p.rating,
            label: &p.label,
            filename: &p.filename,
            copy_name: &p.copy_name,
            captured: &p.captured,
            keywords: &[],
            facets: None,
            folder: self.folders.get(&p.folder).map_or("", String::as_str),
            collections: self.collections.get(&p.id).map_or("", String::as_str),
            keyword_terms: self.keywords.get(&p.id).map_or("", String::as_str),
            title: text.map_or("", |(t, _)| t.title.as_str()),
            caption: text.map_or("", |(t, _)| t.caption.as_str()),
            note: text.map_or("", |(t, _)| t.note.as_str()),
            copyright: text.map_or("", |(t, _)| t.copyright.as_str()),
            creator: text.map_or("", |(_, creators)| creators.as_str()),
            info: self.infos.get(&p.id),
            gps: text.and_then(|(t, _)| t.gps),
            edited: self.edited.get(&p.id).copied(),
            edit: self.edits.get(&p.id).copied().unwrap_or_default(),
        }
    }
}

/// Each photo's keywords with their ancestors and synonyms, one per line:
/// Lightroom's Keywords rules match all of them, keywords left out of export
/// included.
fn keyword_terms(
    tree: &[crate::catalog::KeywordNode],
    tags: &[(PhotoId, i64)],
    synonyms: &Synonyms,
) -> HashMap<PhotoId, String> {
    let nodes: HashMap<i64, &crate::catalog::KeywordNode> =
        tree.iter().map(|k| (k.id, k)).collect();
    // Each keyword's terms, worked out once however many photos have it.
    let mut terms_of: HashMap<i64, Vec<&str>> = HashMap::new();
    let mut out: HashMap<PhotoId, Vec<&str>> = HashMap::new();
    for (photo, keyword) in tags {
        let terms = terms_of.entry(*keyword).or_insert_with(|| {
            let mut terms = Vec::new();
            let mut at = Some(*keyword);
            // Bounded by the tree's size, against a cycle in a damaged catalog.
            for _ in 0..=nodes.len() {
                let Some(node) = at.and_then(|id| nodes.get(&id)) else {
                    break;
                };
                if !node.name.trim().is_empty() {
                    terms.push(node.name.as_str());
                }
                terms.extend(
                    synonyms
                        .get(&node.id)
                        .into_iter()
                        .flatten()
                        .map(String::as_str),
                );
                at = node.parent;
            }
            terms
        });
        out.entry(*photo).or_default().extend(terms.iter().copied());
    }
    out.into_iter()
        .map(|(photo, mut terms)| {
            terms.sort_unstable();
            terms.dedup();
            (photo, terms.join("\n"))
        })
        .collect()
}

/// The local date of a time the catalog keeps in UTC, "YYYY-MM-DD HH:MM:SS".
fn local_date_of(utc: &str) -> Option<Date> {
    let date = Date::parse(utc)?;
    let time = utc.get(11..19)?;
    let mut parts = time.split(':').map(|p| p.parse::<i64>().ok());
    let (h, m, s) = (parts.next()??, parts.next()??, parts.next()??);
    let seconds = date.0 * 86_400 + h * 3600 + m * 60 + s;
    crate::platform::clock::local_date(seconds).or(Some(date))
}

#[cfg(test)]
#[path = "smart_tests.rs"]
mod tests;
