//! The desktop session as the editor keeps it while running: [`SessionState`]
//! and [`LaunchGuard`]. The persisted schema and read-only session helpers
//! live in [`crate::session`] so command-line subcommands read Preferences
//! without depending on `app`.
use crate::model::settings_groups::MaskChoice;
pub use crate::session::{
    CropGuideLayout, DECODED_CACHE_SIZE_RANGE, LibraryLayout, Session, THUMBNAIL_CACHE_SIZES,
    Unknown, VectorscopeLayout, load_session,
};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};

/// How long deferred session saves wait to coalesce rapid UI updates (such as
/// stepping through photos or settling layout changes) before writing to disk.
const SESSION_DEBOUNCE: Duration = Duration::from_millis(400);

type WriteFn = Arc<dyn Fn(&Path, &Session) -> anyhow::Result<()> + Send + Sync>;

struct PendingWrite {
    file: PathBuf,
    session: Box<Session>,
    due: Instant,
}

struct SyncWrite {
    file: PathBuf,
    session: Box<Session>,
    reply: mpsc::Sender<anyhow::Result<()>>,
}

#[derive(Default)]
struct WriterShared {
    /// Latest debounced snapshot waiting to be written; newer snapshots replace
    /// older ones.
    pending: Option<PendingWrite>,
    /// Immediate synchronous writes that must run ahead of debouncing and
    /// return their result to the caller.
    immediate: VecDeque<SyncWrite>,
    /// Flush any pending debounced snapshot immediately (ignoring its debounce
    /// deadline) for deterministic tests.
    flush_now: bool,
    /// True while the background thread is inside `write_fn`.
    writing: bool,
    /// Set by [`SessionState::close`]: flush any pending debounced snapshot
    /// immediately and then exit.
    closing: bool,
    /// Set by [`Drop`]: exit without writing unstarted debounced snapshots.
    dropped: bool,
    /// Set once the worker thread exits.
    exited: bool,
}

enum WriterTask {
    Debounced(PendingWrite),
    Sync(SyncWrite),
}

struct SessionWriter {
    shared: Arc<(Mutex<WriterShared>, Condvar)>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl SessionWriter {
    fn spawn(write_fn: WriteFn) -> std::io::Result<Self> {
        let shared = Arc::new((Mutex::new(WriterShared::default()), Condvar::new()));
        let worker_shared = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("session-save".into())
            .spawn(move || run_writer(worker_shared, write_fn))?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    fn is_exited(&self) -> bool {
        self.shared
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .exited
    }
}

impl Drop for SessionWriter {
    fn drop(&mut self) {
        // Never join in Drop (docs/shutdown.md): signal exit and let the
        // thread finish any write already in flight. When `close()` already
        // set `closing`, leave `dropped` false so the final pending write still
        // flushes.
        let (lock, cv) = &*self.shared;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        if !state.closing {
            state.dropped = true;
            cv.notify_all();
        }
    }
}

struct WriterSlot {
    worker: Option<SessionWriter>,
    /// Latest deferred snapshot retained when spawning the background writer
    /// thread fails, retried on a later spawn or during [`SessionState::close`].
    unspooled: Option<(PathBuf, Box<Session>)>,
    closed: bool,
    debounce: Duration,
    write_fn: WriteFn,
    #[cfg(test)]
    fail_spawn: bool,
}

impl WriterSlot {
    fn new() -> Self {
        Self {
            worker: None,
            unspooled: None,
            closed: false,
            debounce: SESSION_DEBOUNCE,
            write_fn: Arc::new(crate::storage::atomic_json),
            #[cfg(test)]
            fail_spawn: false,
        }
    }

    fn spawn_worker(&self) -> std::io::Result<SessionWriter> {
        #[cfg(test)]
        if self.fail_spawn {
            return Err(std::io::Error::other("simulated thread spawn failure"));
        }
        SessionWriter::spawn(Arc::clone(&self.write_fn))
    }
}

fn run_writer(shared: Arc<(Mutex<WriterShared>, Condvar)>, write_fn: WriteFn) {
    struct ExitMark(Arc<(Mutex<WriterShared>, Condvar)>);
    impl Drop for ExitMark {
        fn drop(&mut self) {
            let (lock, cv) = &*self.0;
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            state.writing = false;
            state.exited = true;
            // Any queued synchronous callers wake with RecvError when their
            // senders drop here.
            state.immediate.clear();
            cv.notify_all();
        }
    }
    let _mark = ExitMark(Arc::clone(&shared));
    let (lock, cv) = &*shared;
    loop {
        let task = {
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(sync) = state.immediate.pop_front() {
                    state.writing = true;
                    break WriterTask::Sync(sync);
                }
                if state.dropped {
                    return;
                }
                if let Some(pending) = &state.pending {
                    let now = Instant::now();
                    if state.closing || state.flush_now || now >= pending.due {
                        let pending = state.pending.take().unwrap();
                        state.writing = true;
                        break WriterTask::Debounced(pending);
                    }
                    let wait = pending.due.saturating_duration_since(now);
                    let (guard, _) = cv
                        .wait_timeout(state, wait)
                        .unwrap_or_else(|e| e.into_inner());
                    state = guard;
                    continue;
                }
                if state.flush_now {
                    state.flush_now = false;
                    cv.notify_all();
                }
                if state.closing {
                    return;
                }
                state = cv.wait(state).unwrap_or_else(|e| e.into_inner());
            }
        };
        match task {
            WriterTask::Debounced(pending) => {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let _ = write_fn(&pending.file, &pending.session);
                }));
            }
            WriterTask::Sync(sync) => {
                let result = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    write_fn(&sync.file, &sync.session)
                })) {
                    Ok(res) => res,
                    Err(panic) => Err(anyhow::anyhow!(
                        "session writer panicked: {}",
                        crate::app::worker::latest::panic_message(&*panic)
                    )),
                };
                let _ = sync.reply.send(result);
            }
        }
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        state.writing = false;
        if state.pending.is_none() && state.immediate.is_empty() {
            state.flush_now = false;
            cv.notify_all();
        }
    }
}

/// Written to the lock file while an instance owns the session guard; cleared
/// to empty only on a clean shutdown.
const ACTIVE_MARKER: &[u8] = b"running\n";

/// Detects when the previous desktop launch did not exit cleanly, using an OS
/// advisory lock beside `session.json` (`session.lock`).
///
/// The lock file is never deleted: its contents say whether the last lock
/// holder exited cleanly (empty) or died mid-session (`running\n`). The OS
/// releases the lock automatically if the process crashes, leaving the marker
/// behind for the next launch. A second concurrent instance gets `WouldBlock`
/// and fails open without mistaking the running instance for a crash.
pub struct LaunchGuard {
    file: std::fs::File,
}

impl LaunchGuard {
    /// The lock file beside `session_file`.
    pub fn path_for(session_file: &std::path::Path) -> PathBuf {
        session_file.with_extension("lock")
    }
    /// Acquires the launch guard beside `session_file`. Returns the held guard
    /// (marked clean only by [`Self::mark_clean`]) and whether the previous
    /// owner did not exit cleanly.
    ///
    /// Fails open when the lock file cannot be opened or locked, or when
    /// another live instance already holds it.
    pub fn enter(session_file: &std::path::Path) -> (Option<Self>, bool) {
        use std::io::{Read, Seek, SeekFrom, Write};
        let path = Self::path_for(session_file);
        if std::fs::create_dir_all(crate::storage::parent_dir(&path)).is_err() {
            return (None, false);
        }
        let Ok(mut file) = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
        else {
            return (None, false);
        };
        match file.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock | std::fs::TryLockError::Error(_)) => {
                return (None, false);
            }
        }
        let mut buf = Vec::new();
        let _ = (&mut file).take(64).read_to_end(&mut buf);
        let previous_unclean = buf.iter().any(|b| !b.is_ascii_whitespace());
        // Leave an existing dirty marker in place so a crash during recovery
        // startup cannot briefly leave the file empty before rewriting it.
        if !previous_unclean {
            let _ = file
                .seek(SeekFrom::Start(0))
                .and_then(|_| file.set_len(0))
                .and_then(|_| file.write_all(ACTIVE_MARKER))
                .and_then(|_| crate::storage::sync_file(&file));
        }
        (Some(Self { file }), previous_unclean)
    }
    /// Clears the active marker and releases the lock on a clean shutdown.
    pub fn mark_clean(self) {
        let _ = self
            .file
            .set_len(0)
            .and_then(|_| crate::storage::sync_file(&self.file));
    }
}

impl Drop for LaunchGuard {
    fn drop(&mut self) {
        // Explicitly unlock before closing so a forked child that briefly
        // inherited this open file description before `exec` (e.g. an extension
        // launched via `pre_exec`) cannot keep the `flock` held after we drop.
        let _ = self.file.unlock();
    }
}

/// The session as the editor keeps it while it runs: the preferences it holds, the
/// place and layout it last remembered, and how to write it all to `session.json`.
///
/// It is the only writer of the file: [`SessionState::write`] takes what other owners
/// keep (the monitor, updates, themes, caches…) as a [`Session`] and adds its own
/// fields and the ones a newer release wrote ([`Unknown`]), which every write carries.
/// Without a file (tests, isolated UI checks) nothing is written.
/// What converting to black & white does to a mix that was never set: Lightroom's
/// "Apply auto mix when first converting to black and white" preference, on by
/// default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FirstConversion {
    #[default]
    AutoMix,
    KeepMix,
}

/// Where the Library was: its folder or collection, the photo selected (or open
/// in Develop) and the module shown. Saved in the session and restored on launch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogPlace {
    pub source: String,
    pub photo: Option<crate::catalog::PhotoId>,
    pub module: crate::session::Module,
}
impl Default for CatalogPlace {
    fn default() -> Self {
        Self {
            source: String::new(),
            photo: None,
            module: crate::session::Module::Library,
        }
    }
}
impl CatalogPlace {
    pub fn of(session: &Session) -> Self {
        Self {
            source: session.library_source.clone(),
            photo: session.selected_photo,
            module: if session.develop {
                crate::session::Module::Develop
            } else {
                crate::session::Module::Library
            },
        }
    }
}

pub struct SessionState {
    /// Where the session is written; none writes nothing.
    file: Option<PathBuf>,
    /// Held while running when this instance owns `session.lock`; cleared only
    /// on a clean exit.
    guard: Option<LaunchGuard>,
    /// Fields a newer release wrote, carried to every write.
    unknown: Unknown,
    /// The path the session opened with, saved while no catalog or photo is open.
    fallback_path: Option<PathBuf>,
    /// The catalogs opened last, for Open Recent.
    pub recent_catalogs: super::recent_catalogs::RecentCatalogs,
    /// The Library's place and layout, as last remembered.
    place: CatalogPlace,
    layout: LibraryLayout,
    /// Whether the window is maximized, as last saved.
    pub maximized: bool,
    /// The preferred Masks list layout, regardless of available space.
    pub masks_floating: bool,
    /// The panel sections folded, default-collapsed sections expanded, and the sides in
    /// solo mode.
    pub collapsed: std::collections::BTreeSet<String>,
    pub expanded: std::collections::BTreeSet<String>,
    pub solo: std::collections::BTreeSet<String>,
    pub onboarding_done: bool,
    /// Preferences > Performance's demosaic, for every full-size decode.
    pub demosaic: crate::camera_data::Demosaic,
    /// Preferences > General > Develop: how HDR edits render SDR outputs and previews.
    pub sdr_rendition: crate::model::hdr::SdrRenditionMode,
    pub auto_advance: bool,
    /// Preferences > General > Develop: a reduced preview before a slow render.
    pub draft_previews: bool,
    pub checksums_paused: bool,
    /// The groups Copy Settings and Synchronize start from.
    pub copy_groups: crate::model::settings_groups::GroupSelection,
    /// The sync scope, its masks left out with it; None until it has been
    /// changed.
    pub sync_groups: Option<crate::model::settings_groups::GroupSelection>,
    pub auto_sync: bool,
    pub first_conversion: FirstConversion,
    /// The zoom level, as last saved; see [`Session::zoom_level`].
    pub zoom_level: Option<f32>,
    /// Lazy single-thread writer that serializes and debounces `session.json`
    /// writes off the UI thread.
    writer: Mutex<WriterSlot>,
}

impl SessionState {
    /// The state `session` was loaded as, written to `file`, with the editor's own
    /// starting values for the ones it works out at launch. When `recovered` is
    /// true, the remembered Library view resets to Grid and a non-catalog
    /// `last_path` is not carried forward.
    pub fn new(
        session: &Session,
        file: Option<PathBuf>,
        guard: Option<LaunchGuard>,
        place: CatalogPlace,
        onboarding_done: bool,
        copy_groups: crate::model::settings_groups::GroupSelection,
        recovered: bool,
    ) -> Self {
        let mut layout = session.library_layout.clone();
        if recovered {
            layout.view = "grid".into();
        }
        let fallback_path = session
            .last_path
            .clone()
            .filter(|p| !recovered || p.extension().is_some_and(|e| e == "rawmakase"));
        Self {
            file,
            guard,
            unknown: session.unknown.clone(),
            fallback_path,
            recent_catalogs: super::recent_catalogs::RecentCatalogs::from_session(
                &session.recent_catalogs,
            ),
            place,
            layout,
            maximized: session.maximized,
            masks_floating: session.masks_floating,
            collapsed: session.collapsed.clone(),
            expanded: session.expanded.clone(),
            solo: session.solo.clone(),
            onboarding_done,
            demosaic: session.demosaic,
            sdr_rendition: session.sdr_rendition,
            auto_advance: session.auto_advance,
            draft_previews: session.draft_previews,
            checksums_paused: session.pause_checksums,
            // A session from before Sync had a scope of its own synced Copy's
            // groups: with Auto Sync on, it keeps doing so until the user
            // chooses, rather than writing what Copy left out.
            sync_groups: match session.sync_groups.clone() {
                Some(mut groups) => {
                    *groups.masks_mut() =
                        MaskChoice::with_left_out(session.sync_masks_left_out.iter().cloned());
                    Some(groups)
                }
                None if session.auto_sync => Some(copy_groups.clone()),
                None => None,
            },
            copy_groups,
            auto_sync: session.auto_sync,
            first_conversion: if session.no_auto_black_white_mix {
                FirstConversion::KeepMix
            } else {
                FirstConversion::AutoMix
            },
            zoom_level: session.zoom_level,
            writer: Mutex::new(WriterSlot::new()),
        }
    }
    /// Records that this launch exited cleanly and releases the launch guard.
    pub fn mark_clean_exit(&mut self) {
        if let Some(guard) = self.guard.take() {
            guard.mark_clean();
        }
    }
    /// Where the session is written, if anywhere.
    pub fn file(&self) -> Option<&std::path::Path> {
        self.file.as_deref()
    }
    /// The Library layout last remembered.
    pub fn layout(&self) -> &LibraryLayout {
        &self.layout
    }
    /// Remembers the Library's `place` and, when it is `shown`, its layout: a new place
    /// at once, with the layout shown then even while it is still `changing`; a layout
    /// alone once it has settled. Whether anything changed, for the caller to write.
    pub fn remember_place(
        &mut self,
        place: CatalogPlace,
        shown: Option<LibraryLayout>,
        changing: bool,
    ) -> bool {
        let layout_changed = !changing && shown.as_ref().is_some_and(|l| *l != self.layout);
        if shown.is_none() || (place == self.place && !layout_changed) {
            return false;
        }
        self.place = place;
        if let Some(shown) = shown {
            self.layout = shown;
        }
        true
    }
    fn assemble(&self, owned: Session, path: Option<PathBuf>) -> Session {
        Session {
            last_path: path.or_else(|| self.fallback_path.clone()),
            recent_catalogs: self.recent_catalogs.to_session(),
            maximized: self.maximized,
            masks_floating: self.masks_floating,
            collapsed: self.collapsed.clone(),
            expanded: self.expanded.clone(),
            solo: self.solo.clone(),
            onboarding_done: self.onboarding_done,
            library_source: self.place.source.clone(),
            selected_photo: self.place.photo,
            develop: self.place.module == crate::session::Module::Develop,
            demosaic: self.demosaic,
            sdr_rendition: self.sdr_rendition,
            auto_advance: self.auto_advance,
            draft_previews: self.draft_previews,
            no_auto_black_white_mix: self.first_conversion == FirstConversion::KeepMix,
            pause_checksums: self.checksums_paused,
            library_layout: self.layout.clone(),
            copy_groups: Some(self.copy_groups.clone()),
            sync_groups: self.sync_groups.clone(),
            sync_masks_left_out: self
                .sync_groups
                .iter()
                .flat_map(|g| g.masks().left_out().map(str::to_string))
                .collect(),
            auto_sync: self.auto_sync,
            copy_ai_denoise: Some(
                self.copy_groups
                    .contains(crate::model::settings_groups::SettingGroup::AiDenoise),
            ),
            copy_ai_upscale: Some(
                self.copy_groups
                    .contains(crate::model::settings_groups::SettingGroup::AiUpscale),
            ),
            copy_hdr: Some(
                self.copy_groups
                    .contains(crate::model::settings_groups::SettingGroup::HighDynamicRange),
            ),
            copy_negative: Some(
                self.copy_groups
                    .contains(crate::model::settings_groups::SettingGroup::NegativeConversion),
            ),
            copy_infrared_dust: Some(
                self.copy_groups
                    .contains(crate::model::settings_groups::SettingGroup::InfraredDustRemoval),
            ),
            copy_extension_filters: Some(
                self.copy_groups
                    .contains(crate::model::settings_groups::SettingGroup::ExtensionFilters),
            ),
            zoom_level: self.zoom_level,
            unknown: self.unknown.clone(),
            ..owned
        }
    }
    /// Schedules a debounced background write of the session, keeping only the
    /// latest snapshot so rapid UI updates never block drawing on file I/O or
    /// fsync. Nothing without a file.
    pub fn schedule_write(&self, owned: Session, path: Option<PathBuf>) {
        let Some(file) = &self.file else {
            return;
        };
        let session = self.assemble(owned, path);
        let mut slot = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        if slot.closed {
            return;
        }
        if slot.worker.as_ref().is_none_or(SessionWriter::is_exited) {
            let Ok(worker) = slot.spawn_worker() else {
                slot.unspooled = Some((file.clone(), Box::new(session)));
                return;
            };
            slot.worker = Some(worker);
        }
        slot.unspooled = None;
        let due = Instant::now() + slot.debounce;
        if let Some(worker) = &slot.worker {
            let (lock, cv) = &*worker.shared;
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            if !state.closing && !state.dropped {
                state.pending = Some(PendingWrite {
                    file: file.clone(),
                    session: Box::new(session),
                    due,
                });
                cv.notify_all();
            }
        }
    }
    /// Writes the session synchronously: `owned`, what the other owners keep,
    /// with this state's fields, the unknown ones, and `path` (the catalog or
    /// photo open) or else the path the session opened with. Supersedes any
    /// pending debounced write and serializes behind any background write in
    /// flight so older snapshots cannot overwrite newer state. Nothing without
    /// a file.
    pub fn write(&self, owned: Session, path: Option<PathBuf>) -> anyhow::Result<()> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        let session = self.assemble(owned, path);
        let (active, write_fn) = {
            let mut slot = self.writer.lock().unwrap_or_else(|e| e.into_inner());
            if slot.closed {
                return Err(anyhow::anyhow!("session writer is closed"));
            }
            slot.unspooled = None;
            let active = slot
                .worker
                .as_ref()
                .filter(|w| !w.is_exited())
                .map(|w| Arc::clone(&w.shared));
            (active, Arc::clone(&slot.write_fn))
        };
        let Some(shared) = active else {
            return write_fn(file, &session);
        };
        let (reply_tx, reply_rx) = mpsc::channel();
        {
            let (lock, cv) = &*shared;
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            if state.exited || state.dropped {
                drop(state);
                return write_fn(file, &session);
            }
            // Supersede any queued debounced snapshot so it cannot overwrite
            // this newer synchronous write.
            state.pending = None;
            state.immediate.push_back(SyncWrite {
                file: file.clone(),
                session: Box::new(session),
                reply: reply_tx,
            });
            cv.notify_all();
        }
        match reply_rx.recv() {
            Ok(result) => result,
            Err(_) => Err(anyhow::anyhow!("session writer thread stopped")),
        }
    }
    /// Flushes any pending debounced session write immediately and stops the
    /// background writer, returning a handle for the exit sequence to join
    /// under its shared deadline.
    pub fn close(&mut self) -> crate::app::task::lifecycle::Stopping {
        let mut slot = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        slot.closed = true;
        let unspooled = slot.unspooled.take();
        let Some(mut worker) = slot.worker.take() else {
            let Some((file, session)) = unspooled else {
                return crate::app::task::lifecycle::Stopping::new(None);
            };
            let write_fn = Arc::clone(&slot.write_fn);
            drop(slot);
            if let Ok(thread) = std::thread::Builder::new()
                .name("session-save".into())
                .spawn(move || {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let _ = write_fn(&file, &session);
                    }));
                })
            {
                return crate::app::task::lifecycle::Stopping::new(Some(thread));
            }
            return crate::app::task::lifecycle::Stopping::new(None);
        };
        let (lock, cv) = &*worker.shared;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        state.closing = true;
        cv.notify_all();
        drop(state);
        let thread = worker.thread.take();
        crate::app::task::lifecycle::Stopping::new(thread)
    }
    /// Waits for any pending or in-flight deferred session write to finish,
    /// skipping its debounce delay.
    #[cfg(any(test, feature = "test-support"))]
    pub fn flush(&self) {
        let shared = {
            let slot = self.writer.lock().unwrap_or_else(|e| e.into_inner());
            slot.worker.as_ref().map(|w| Arc::clone(&w.shared))
        };
        let Some(shared) = shared else {
            return;
        };
        let (lock, cv) = &*shared;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        if state.pending.is_none() && !state.writing && state.immediate.is_empty() {
            return;
        }
        state.flush_now = true;
        cv.notify_all();
        while !state.exited
            && !state.dropped
            && (state.writing || state.pending.is_some() || !state.immediate.is_empty())
        {
            state = cv.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_file(&mut self, file: Option<PathBuf>) {
        self.file = file;
        let mut slot = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        slot.unspooled = None;
        if let Some(worker) = &slot.worker {
            let (lock, _) = &*worker.shared;
            lock.lock().unwrap_or_else(|e| e.into_inner()).pending = None;
        }
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_fallback_path(&mut self, path: Option<PathBuf>) {
        self.fallback_path = path;
    }
    /// Only the symlink test (Unix) changes the remembered layout directly.
    #[cfg(all(any(test, feature = "test-support"), unix))]
    pub fn layout_mut(&mut self) -> &mut LibraryLayout {
        &mut self.layout
    }
}

#[cfg(test)]
mod launch_guard_tests {
    use super::LaunchGuard;

    #[test]
    fn fresh_launch_and_clean_exit_report_clean() {
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join("session.json");
        let lock = LaunchGuard::path_for(&session);

        let (guard, unclean) = LaunchGuard::enter(&session);
        assert!(!unclean);
        // Check size via metadata while held: Windows LockFileEx blocks reads
        // through a second handle until the lock is released.
        assert!(std::fs::metadata(&lock).unwrap().len() > 0);
        guard.unwrap().mark_clean();
        assert!(std::fs::read(&lock).unwrap().is_empty());

        let (guard2, unclean2) = LaunchGuard::enter(&session);
        assert!(!unclean2);
        guard2.unwrap().mark_clean();
    }

    #[test]
    fn unclean_exit_is_detected_and_stays_dirty_until_a_clean_shutdown() {
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join("session.json");
        let lock = LaunchGuard::path_for(&session);

        let (guard1, unclean1) = LaunchGuard::enter(&session);
        assert!(!unclean1);
        drop(guard1);
        assert!(!std::fs::read(&lock).unwrap().is_empty());

        let (guard2, unclean2) = LaunchGuard::enter(&session);
        assert!(unclean2, "dropped without mark_clean must be detected");
        // A second crash before clean shutdown keeps the dirty marker.
        drop(guard2);

        let (guard3, unclean3) = LaunchGuard::enter(&session);
        assert!(unclean3);
        guard3.unwrap().mark_clean();

        let (guard4, unclean4) = LaunchGuard::enter(&session);
        assert!(!unclean4);
        guard4.unwrap().mark_clean();
    }

    #[test]
    fn a_concurrent_instance_fails_open_without_clearing_the_owners_guard() {
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join("session.json");

        let (owner, unclean1) = LaunchGuard::enter(&session);
        assert!(!unclean1);
        assert!(owner.is_some());

        let (second, unclean2) = LaunchGuard::enter(&session);
        assert!(!unclean2, "a live owner is not a crash");
        assert!(second.is_none(), "second instance does not take ownership");
        drop(second);

        // If the owner later crashes, the next launch still detects it.
        drop(owner);
        let (third, unclean3) = LaunchGuard::enter(&session);
        assert!(unclean3);
        third.unwrap().mark_clean();
    }

    #[test]
    fn an_unwritable_path_fails_open_and_whitespace_counts_as_clean() {
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("file");
        std::fs::write(&blocker, b"").unwrap();
        let (guard, unclean) = LaunchGuard::enter(&blocker.join("session.json"));
        assert!(guard.is_none() && !unclean);

        let session = dir.path().join("session.json");
        std::fs::write(LaunchGuard::path_for(&session), b"   \n").unwrap();
        let (guard, unclean) = LaunchGuard::enter(&session);
        assert!(!unclean);
        guard.unwrap().mark_clean();
    }

    /// A duplicate descriptor sharing the same open file description (as a
    /// `fork()` before `exec()` creates on Unix) must not keep the `flock`
    /// alive after the guard drops.
    #[cfg(unix)]
    #[test]
    fn dropping_the_guard_unlocks_even_with_a_duplicated_descriptor() {
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join("session.json");

        let (guard1, unclean1) = LaunchGuard::enter(&session);
        assert!(!unclean1);
        let guard1 = guard1.unwrap();
        let inherited = guard1.file.try_clone().unwrap();
        drop(guard1);

        let (guard2, unclean2) = LaunchGuard::enter(&session);
        assert!(unclean2, "duplicated fd must not block the next launch");
        guard2.unwrap().mark_clean();
        drop(inherited);
    }
}

#[cfg(test)]
mod writer_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn test_state(
        file: PathBuf,
        debounce: Duration,
        write_fn: impl Fn(&Path, &Session) -> anyhow::Result<()> + Send + Sync + 'static,
    ) -> SessionState {
        let state = SessionState::new(
            &Session::default(),
            Some(file),
            None,
            CatalogPlace::default(),
            true,
            Default::default(),
            false,
        );
        {
            let mut slot = state.writer.lock().unwrap();
            slot.debounce = debounce;
            slot.write_fn = Arc::new(write_fn);
        }
        state
    }

    #[test]
    fn rapid_deferred_writes_coalesce_to_latest_snapshot() {
        let written = Arc::new(Mutex::new(Vec::<Option<i64>>::new()));
        let seen = Arc::clone(&written);
        let (done_tx, done_rx) = mpsc::channel();
        let mut state = test_state(
            PathBuf::from("session.json"),
            Duration::from_millis(80),
            move |_path, session| {
                seen.lock()
                    .unwrap()
                    .push(session.selected_photo.map(|id| id.0));
                let _ = done_tx.send(());
                Ok(())
            },
        );

        for id in 1..=5 {
            state.place.photo = Some(crate::catalog::PhotoId(id));
            state.schedule_write(Session::default(), None);
        }
        assert!(
            written.lock().unwrap().is_empty(),
            "debounced writes must not run synchronously on the caller's thread"
        );
        done_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("coalesced write completes after debounce");
        assert_eq!(*written.lock().unwrap(), vec![Some(5)]);

        let stopping = state.close();
        let waited = crate::app::task::lifecycle::wait_for(vec![stopping], Duration::from_secs(2));
        assert_eq!(waited.detached, 0);
    }

    #[test]
    fn deferred_write_returns_immediately_while_a_slow_write_is_in_flight() {
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Mutex::new(release_rx);
        let calls = Arc::new(AtomicUsize::new(0));
        let seen_calls = Arc::clone(&calls);
        let written = Arc::new(Mutex::new(Vec::<Option<i64>>::new()));
        let seen = Arc::clone(&written);

        let mut state = test_state(
            PathBuf::from("session.json"),
            Duration::from_millis(10),
            move |_path, session| {
                let n = seen_calls.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    let _ = entered_tx.send(());
                    let _ = release_rx.lock().unwrap().recv();
                }
                seen.lock()
                    .unwrap()
                    .push(session.selected_photo.map(|id| id.0));
                Ok(())
            },
        );

        state.place.photo = Some(crate::catalog::PhotoId(1));
        state.schedule_write(Session::default(), None);
        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("first write entered");

        // Rapid updates while the first write is stalled must never block the caller.
        let started = Instant::now();
        for id in 2..=4 {
            state.place.photo = Some(crate::catalog::PhotoId(id));
            state.schedule_write(Session::default(), None);
        }
        assert!(
            started.elapsed() < Duration::from_millis(200),
            "schedule_write blocked while background write was in flight"
        );

        drop(release_tx);
        state.flush();
        assert_eq!(*written.lock().unwrap(), vec![Some(1), Some(4)]);
        let stopping = state.close();
        let waited = crate::app::task::lifecycle::wait_for(vec![stopping], Duration::from_secs(2));
        assert_eq!(waited.detached, 0);
    }

    #[test]
    fn sync_write_supersedes_pending_debounced_snapshot_and_runs_after_in_flight() {
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Mutex::new(release_rx);
        let calls = Arc::new(AtomicUsize::new(0));
        let seen_calls = Arc::clone(&calls);
        let written = Arc::new(Mutex::new(Vec::<Option<i64>>::new()));
        let seen = Arc::clone(&written);

        let mut state = test_state(
            PathBuf::from("session.json"),
            Duration::from_secs(60),
            move |_path, session| {
                let n = seen_calls.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    let _ = entered_tx.send(());
                    let _ = release_rx.lock().unwrap().recv();
                }
                seen.lock()
                    .unwrap()
                    .push(session.selected_photo.map(|id| id.0));
                Ok(())
            },
        );

        // Kick off one in-flight background write (photo 1).
        state.place.photo = Some(crate::catalog::PhotoId(1));
        state.schedule_write(Session::default(), None);
        // Trigger immediate flush of photo 1 without blocking on it yet by using
        // a helper thread that unblocks once photo 1 starts.
        {
            let slot = state.writer.lock().unwrap();
            let (lock, cv) = &*slot.worker.as_ref().unwrap().shared;
            lock.lock().unwrap().flush_now = true;
            cv.notify_all();
        }
        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("in-flight write entered");

        // Queue a debounced write (photo 2), then call synchronous write (photo 3).
        state.place.photo = Some(crate::catalog::PhotoId(2));
        state.schedule_write(Session::default(), None);
        state.place.photo = Some(crate::catalog::PhotoId(3));

        // Release photo 1 from another thread so sync write (photo 3) finishes strictly after it.
        let unblocker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            drop(release_tx);
        });
        state.write(Session::default(), None).unwrap();
        unblocker.join().unwrap();

        // Photo 2 was superseded; photo 3 ran strictly after photo 1.
        assert_eq!(*written.lock().unwrap(), vec![Some(1), Some(3)]);
        let stopping = state.close();
        let waited = crate::app::task::lifecycle::wait_for(vec![stopping], Duration::from_secs(2));
        assert_eq!(waited.detached, 0);
    }

    #[test]
    fn close_flushes_pending_write_without_waiting_for_debounce_and_ignores_later_writes() {
        let written = Arc::new(Mutex::new(Vec::<Option<i64>>::new()));
        let seen = Arc::clone(&written);
        let mut state = test_state(
            PathBuf::from("session.json"),
            Duration::from_secs(60),
            move |_path, session| {
                seen.lock()
                    .unwrap()
                    .push(session.selected_photo.map(|id| id.0));
                Ok(())
            },
        );

        state.place.photo = Some(crate::catalog::PhotoId(42));
        state.schedule_write(Session::default(), None);
        assert!(written.lock().unwrap().is_empty());

        let started = Instant::now();
        let stopping = state.close();
        let waited = crate::app::task::lifecycle::wait_for(vec![stopping], Duration::from_secs(2));
        assert_eq!(waited.detached, 0);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "close must skip the 60s debounce"
        );
        assert_eq!(*written.lock().unwrap(), vec![Some(42)]);

        // Post-close deferred writes do not respawn a worker, and post-close
        // synchronous writes return an error instead of racing a closing worker.
        state.place.photo = Some(crate::catalog::PhotoId(99));
        state.schedule_write(Session::default(), None);
        assert!(state.write(Session::default(), None).is_err());
        assert_eq!(*written.lock().unwrap(), vec![Some(42)]);
    }

    #[test]
    fn drop_does_not_block_while_a_write_is_stalled() {
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Mutex::new(release_rx);
        let mut state = test_state(
            PathBuf::from("session.json"),
            Duration::from_millis(1),
            move |_path, _session| {
                let _ = entered_tx.send(());
                let _ = release_rx.lock().unwrap().recv();
                Ok(())
            },
        );
        state.place.photo = Some(crate::catalog::PhotoId(1));
        state.schedule_write(Session::default(), None);
        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("stalled write entered");

        let started = Instant::now();
        drop(state);
        assert!(
            started.elapsed() < Duration::from_millis(200),
            "Drop must never join the session writer thread"
        );
        drop(release_tx);
    }

    #[test]
    fn a_panic_in_write_fn_does_not_kill_the_worker() {
        let calls = Arc::new(AtomicUsize::new(0));
        let seen_calls = Arc::clone(&calls);
        let mut state = test_state(
            PathBuf::from("session.json"),
            Duration::from_millis(1),
            move |_path, session| {
                let n = seen_calls.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    panic!("simulated writer panic");
                }
                assert_eq!(session.selected_photo, Some(crate::catalog::PhotoId(2)));
                Ok(())
            },
        );
        // Spawn worker with a deferred write that panics, then verify sync write recovers.
        state.place.photo = Some(crate::catalog::PhotoId(1));
        state.schedule_write(Session::default(), None);
        state.flush();

        state.place.photo = Some(crate::catalog::PhotoId(2));
        state.write(Session::default(), None).unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        let stopping = state.close();
        let waited = crate::app::task::lifecycle::wait_for(vec![stopping], Duration::from_secs(2));
        assert_eq!(waited.detached, 0);
    }

    #[test]
    fn spawn_failure_retains_latest_snapshot_for_close() {
        let written = Arc::new(Mutex::new(Vec::<Option<i64>>::new()));
        let seen = Arc::clone(&written);
        let mut state = test_state(
            PathBuf::from("session.json"),
            Duration::from_secs(60),
            move |_path, session| {
                seen.lock()
                    .unwrap()
                    .push(session.selected_photo.map(|id| id.0));
                Ok(())
            },
        );
        state.writer.lock().unwrap().fail_spawn = true;

        state.place.photo = Some(crate::catalog::PhotoId(1));
        state.schedule_write(Session::default(), None);
        state.place.photo = Some(crate::catalog::PhotoId(2));
        state.schedule_write(Session::default(), None);
        assert!(
            written.lock().unwrap().is_empty(),
            "spawn failure must never fall back to synchronous I/O on the draw path"
        );

        let stopping = state.close();
        let waited = crate::app::task::lifecycle::wait_for(vec![stopping], Duration::from_secs(2));
        assert_eq!(waited.detached, 0);
        assert_eq!(*written.lock().unwrap(), vec![Some(2)]);
    }
}
