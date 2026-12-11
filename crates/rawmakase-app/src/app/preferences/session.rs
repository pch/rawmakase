//! The desktop session as the editor keeps it while running: [`SessionState`]
//! and [`LaunchGuard`]. The persisted schema and read-only session helpers
//! live in [`crate::session`] so command-line subcommands read Preferences
//! without depending on `app`.
pub use crate::session::{
    CropGuideLayout, DECODED_CACHE_SIZE_RANGE, LibraryLayout, Session, THUMBNAIL_CACHE_SIZES,
    Unknown, VectorscopeLayout, load_session,
};
use std::path::PathBuf;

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
                .and_then(|_| file.sync_data());
        }
        (Some(Self { file }), previous_unclean)
    }
    /// Clears the active marker and releases the lock on a clean shutdown.
    pub fn mark_clean(self) {
        let _ = self.file.set_len(0).and_then(|_| self.file.sync_data());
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
    pub auto_advance: bool,
    pub checksums_paused: bool,
    /// The groups Copy Settings and Synchronize start from.
    pub copy_groups: crate::model::settings_groups::GroupSelection,
    /// The groups Synchronize applied last time, for Auto Sync and the next
    /// Synchronize; None until it has been used.
    pub sync_groups: Option<crate::model::settings_groups::GroupSelection>,
    pub auto_sync: bool,
    pub first_conversion: FirstConversion,
    /// The zoom level, as last saved; see [`Session::zoom_level`].
    pub zoom_level: Option<f32>,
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
            place,
            layout,
            maximized: session.maximized,
            masks_floating: session.masks_floating,
            collapsed: session.collapsed.clone(),
            expanded: session.expanded.clone(),
            solo: session.solo.clone(),
            onboarding_done,
            demosaic: session.demosaic,
            auto_advance: session.auto_advance,
            checksums_paused: session.pause_checksums,
            copy_groups,
            sync_groups: session.sync_groups.clone(),
            auto_sync: session.auto_sync,
            first_conversion: if session.no_auto_black_white_mix {
                FirstConversion::KeepMix
            } else {
                FirstConversion::AutoMix
            },
            zoom_level: session.zoom_level,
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
    /// Writes the session: `owned`, what the other owners keep, with this state's
    /// fields, the unknown ones, and `path` (the catalog or photo open) or else the path
    /// the session opened with. Nothing without a file.
    pub fn write(&self, owned: Session, path: Option<PathBuf>) -> anyhow::Result<()> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        crate::storage::atomic_json(
            file,
            &Session {
                last_path: path.or_else(|| self.fallback_path.clone()),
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
                auto_advance: self.auto_advance,
                no_auto_black_white_mix: self.first_conversion == FirstConversion::KeepMix,
                pause_checksums: self.checksums_paused,
                library_layout: self.layout.clone(),
                copy_groups: Some(self.copy_groups.clone()),
                sync_groups: self.sync_groups.clone(),
                auto_sync: self.auto_sync,
                copy_ai_denoise: Some(
                    self.copy_groups
                        .contains(crate::model::settings_groups::SettingGroup::AiDenoise),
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
            },
        )
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_file(&mut self, file: Option<PathBuf>) {
        self.file = file;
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
