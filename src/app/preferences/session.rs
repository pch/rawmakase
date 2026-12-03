//! The desktop session as the editor keeps it while running: [`SessionState`]
//! and [`LaunchGuard`]. The persisted schema and read-only session helpers
//! live in [`crate::session`] so command-line subcommands read Preferences
//! without depending on `app`.
pub(crate) use crate::session::{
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
pub(in crate::app) struct LaunchGuard {
    file: std::fs::File,
}

impl LaunchGuard {
    /// The lock file beside `session_file`.
    pub(in crate::app) fn path_for(session_file: &std::path::Path) -> PathBuf {
        session_file.with_extension("lock")
    }
    /// Acquires the launch guard beside `session_file`. Returns the held guard
    /// (marked clean only by [`Self::mark_clean`]) and whether the previous
    /// owner did not exit cleanly.
    ///
    /// Fails open when the lock file cannot be opened or locked, or when
    /// another live instance already holds it.
    pub(in crate::app) fn enter(session_file: &std::path::Path) -> (Option<Self>, bool) {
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
    pub(in crate::app) fn mark_clean(self) {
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
pub(in crate::app) struct SessionState {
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
    place: crate::app::CatalogPlace,
    layout: LibraryLayout,
    /// Whether the window is maximized, as last saved.
    pub(in crate::app) maximized: bool,
    /// The panel sections folded, default-collapsed sections expanded, and the sides in
    /// solo mode.
    pub(in crate::app) collapsed: std::collections::BTreeSet<String>,
    pub(in crate::app) expanded: std::collections::BTreeSet<String>,
    pub(in crate::app) solo: std::collections::BTreeSet<String>,
    pub(in crate::app) onboarding_done: bool,
    /// Preferences > Performance's demosaic, for every full-size decode.
    pub(in crate::app) demosaic: crate::camera_data::Demosaic,
    pub(in crate::app) auto_advance: bool,
    pub(in crate::app) checksums_paused: bool,
    /// The groups Copy Settings and Synchronize start from.
    pub(in crate::app) copy_groups: crate::model::settings_groups::GroupSelection,
    /// The groups Synchronize applied last time, for Auto Sync and the next
    /// Synchronize; None until it has been used.
    pub(in crate::app) sync_groups: Option<crate::model::settings_groups::GroupSelection>,
    pub(in crate::app) auto_sync: bool,
    pub(in crate::app) first_conversion: crate::app::develop::treatment::FirstConversion,
    /// The zoom level, as last saved; see [`Session::zoom_level`].
    pub(in crate::app) zoom_level: Option<f32>,
}

impl SessionState {
    /// The state `session` was loaded as, written to `file`, with the editor's own
    /// starting values for the ones it works out at launch. When `recovered` is
    /// true, the remembered Library view resets to Grid and a non-catalog
    /// `last_path` is not carried forward.
    pub(in crate::app) fn new(
        session: &Session,
        file: Option<PathBuf>,
        guard: Option<LaunchGuard>,
        place: crate::app::CatalogPlace,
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
                crate::app::develop::treatment::FirstConversion::KeepMix
            } else {
                crate::app::develop::treatment::FirstConversion::AutoMix
            },
            zoom_level: session.zoom_level,
        }
    }
    /// Records that this launch exited cleanly and releases the launch guard.
    pub(in crate::app) fn mark_clean_exit(&mut self) {
        if let Some(guard) = self.guard.take() {
            guard.mark_clean();
        }
    }
    /// Where the session is written, if anywhere.
    pub(in crate::app) fn file(&self) -> Option<&std::path::Path> {
        self.file.as_deref()
    }
    /// The Library layout last remembered.
    pub(in crate::app) fn layout(&self) -> &LibraryLayout {
        &self.layout
    }
    /// Remembers the Library's `place` and, when it is `shown`, its layout: a new place
    /// at once, with the layout shown then even while it is still `changing`; a layout
    /// alone once it has settled. Whether anything changed, for the caller to write.
    pub(in crate::app) fn remember_place(
        &mut self,
        place: crate::app::CatalogPlace,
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
    pub(in crate::app) fn write(
        &self,
        owned: Session,
        path: Option<PathBuf>,
    ) -> anyhow::Result<()> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        crate::storage::atomic_json(
            file,
            &Session {
                last_path: path.or_else(|| self.fallback_path.clone()),
                maximized: self.maximized,
                collapsed: self.collapsed.clone(),
                expanded: self.expanded.clone(),
                solo: self.solo.clone(),
                onboarding_done: self.onboarding_done,
                library_source: self.place.source.clone(),
                selected_photo: self.place.photo,
                develop: self.place.module == crate::app::Module::Develop,
                demosaic: self.demosaic,
                auto_advance: self.auto_advance,
                no_auto_black_white_mix: self.first_conversion
                    == crate::app::develop::treatment::FirstConversion::KeepMix,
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
                zoom_level: self.zoom_level,
                unknown: self.unknown.clone(),
                ..owned
            },
        )
    }
    #[cfg(test)]
    pub(in crate::app) fn set_file(&mut self, file: Option<PathBuf>) {
        self.file = file;
    }
    #[cfg(test)]
    pub(in crate::app) fn set_fallback_path(&mut self, path: Option<PathBuf>) {
        self.fallback_path = path;
    }
    /// Only the symlink test (Unix) changes the remembered layout directly.
    #[cfg(all(test, unix))]
    pub(in crate::app) fn layout_mut(&mut self) -> &mut LibraryLayout {
        &mut self.layout
    }
}

#[cfg(test)]
mod compatibility_tests {
    use super::Session;
    use crate::app::Editor;
    use crate::model::settings_groups::{GroupInclusion, SettingGroup};
    use serde::Deserialize;
    use serde_json::json;

    /// `Session` as v0.4.10, the last release before AI Denoise, read it: strictly,
    /// so a value it cannot read drops the whole session and resets every
    /// preference. The panels and raw defaults it read leniently are left out.
    #[derive(Deserialize)]
    #[allow(dead_code)]
    struct SessionV0_4_10 {
        last_path: Option<std::path::PathBuf>,
        monitor: Option<std::path::PathBuf>,
        #[serde(default)]
        monitor_srgb: bool,
        #[serde(default)]
        maximized: bool,
        #[serde(default)]
        collapsed: std::collections::BTreeSet<String>,
        #[serde(default)]
        solo: std::collections::BTreeSet<String>,
        #[serde(default)]
        onboarding_done: bool,
        #[serde(default)]
        library_source: String,
        #[serde(default)]
        selected_photo: Option<i64>,
        #[serde(default)]
        develop: bool,
        #[serde(default)]
        demosaic: DemosaicV0_4_10,
        #[serde(default)]
        no_update_checks: bool,
        #[serde(default)]
        skipped_version: Option<String>,
        #[serde(default)]
        theme: Option<String>,
        #[serde(default)]
        theme_chosen: bool,
        #[serde(default)]
        auto_advance: bool,
        #[serde(default)]
        no_auto_black_white_mix: bool,
        #[serde(default)]
        no_lensfun_suggestions: bool,
        #[serde(default)]
        pause_checksums: bool,
        #[serde(default)]
        library_layout: LibraryLayoutV0_4_10,
        #[serde(default)]
        copy_groups: Option<Vec<GroupV0_4_10>>,
        #[serde(default)]
        crop_guides: CropGuideLayoutV0_4_10,
        #[serde(default)]
        crop_aspect: String,
        #[serde(default)]
        standard_preview_size: Option<u32>,
        #[serde(default)]
        decoded_cache_size_gib: Option<u32>,
        #[serde(default)]
        decoded_cache_folder: Option<std::path::PathBuf>,
        #[serde(default)]
        one_to_one_discard_days: Option<u32>,
    }
    #[derive(Default, Deserialize)]
    enum DemosaicV0_4_10 {
        #[default]
        #[serde(alias = "Libraw")]
        Rawmakase,
    }
    #[derive(Default, Deserialize)]
    #[serde(default)]
    #[allow(dead_code)]
    struct LibraryLayoutV0_4_10 {
        view: String,
        sort: String,
        reverse: bool,
        cell_style: String,
        thumb_size: Option<f32>,
        query: String,
        flags: Vec<i32>,
        rating: Option<i32>,
        rating_op: String,
        labels: Vec<String>,
        kind: String,
        filters_off: bool,
        subfolders_hidden: bool,
    }
    #[derive(Default, Deserialize)]
    #[serde(default)]
    #[allow(dead_code)]
    struct CropGuideLayoutV0_4_10 {
        guide: String,
        orientation: u32,
        show: String,
    }
    /// The one field v0.3.0 to v0.4.7 read that later releases retired, as they
    /// read it.
    #[derive(Deserialize)]
    #[allow(dead_code)]
    struct PinnedV0_4_7 {
        #[serde(default)]
        pinned: std::collections::BTreeSet<String>,
    }
    /// v0.4.10's setting groups; any other name fails its whole session.
    #[derive(Deserialize)]
    #[serde(rename_all = "snake_case")]
    #[allow(dead_code)]
    enum GroupV0_4_10 {
        WhiteBalance,
        Exposure,
        Contrast,
        Highlights,
        Shadows,
        Whites,
        Blacks,
        Texture,
        Clarity,
        Dehaze,
        Vibrance,
        Saturation,
        TreatmentAndProfile,
        ToneCurve,
        ColorAdjustments,
        BlackWhiteMix,
        ColorGrading,
        Sharpening,
        LuminanceNoiseReduction,
        ColorNoiseReduction,
        LensProfileCorrections,
        ChromaticAberration,
        LensVignetting,
        UprightMode,
        UprightTransforms,
        TransformAdjustments,
        PostCropVignetting,
        Grain,
        ProcessVersion,
        Calibration,
        SpotRemoval,
        Crop,
        Masking,
    }

    /// A session as a later release might write it: fields this release does not
    /// know, beside ones it does.
    fn later_release_session() -> serde_json::Value {
        json!({
            "last_path": null,
            "monitor": null,
            "onboarding_done": true,
            "auto_advance": true,
            "theme": "nord.toml",
            "copy_groups": ["exposure", "some_later_group"],
            "copy_ai_denoise": true,
            "decoded_cache_size_gib": 16,
            "a_later_preference": {"nested": [1, 2, 3], "on": true},
            "another_later_flag": "kept as written",
        })
    }

    /// Loads `session` into an editor, saves it again, and returns what was saved.
    fn saved_through_the_editor(session: serde_json::Value) -> serde_json::Value {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        std::fs::write(&path, serde_json::to_vec(&session).unwrap()).unwrap();
        let session: Session = crate::storage::read_json_or_default(&path);
        let mut e = Editor::with_context(&eframe::egui::Context::default(), None, session, None);
        e.session.set_file(Some(path.clone()));
        e.save_session().unwrap();
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap()
    }

    /// Fields a later release wrote survive this one loading and saving the session,
    /// so going back to that release keeps its preferences.
    #[test]
    fn fields_this_release_does_not_know_survive_a_save() {
        let saved = saved_through_the_editor(later_release_session());
        assert_eq!(
            saved["a_later_preference"],
            json!({"nested": [1, 2, 3], "on": true})
        );
        assert_eq!(saved["another_later_flag"], "kept as written");
        // Known fields are still this release's.
        assert_eq!(saved["onboarding_done"], true);
        assert_eq!(saved["theme"], "nord.toml");
        assert_eq!(saved["decoded_cache_size_gib"], 16);
    }

    /// A field that does not read as this release expects resets alone: the rest of
    /// the session, and the fields it does not know, are kept.
    #[test]
    fn a_malformed_field_resets_only_itself() {
        let mut session = later_release_session();
        let fields = session.as_object_mut().unwrap();
        fields.insert("maximized".into(), json!("yes"));
        fields.insert("collapsed".into(), json!(7));
        fields.insert("library_layout".into(), json!([1, 2]));
        fields.insert("library_source".into(), json!({"folder": 1}));
        fields.insert("selected_photo".into(), json!("photo"));
        fields.insert("demosaic".into(), json!("Amaze"));
        fields.insert("copy_groups".into(), json!(3));
        fields.insert("copy_ai_denoise".into(), json!("no"));
        fields.insert("crop_guides".into(), json!(false));
        fields.insert("standard_preview_size".into(), json!(-1));
        fields.insert("decoded_cache_folder".into(), json!(42));
        fields.insert("last_path".into(), json!(["not", "a", "path"]));
        let read: Session = serde_json::from_value(session.clone()).unwrap();
        assert!(read.onboarding_done && read.auto_advance);
        assert_eq!(read.theme.as_deref(), Some("nord.toml"));
        assert_eq!(read.decoded_cache_size_gib(), 16);
        assert!(!read.maximized && read.collapsed.is_empty());
        assert_eq!(read.library_layout, Default::default());
        assert_eq!(read.copy_groups(), None);
        assert_eq!(read.last_path, None);
        assert_eq!(read.decoded_cache_folder, None);

        let saved = saved_through_the_editor(session);
        assert_eq!(saved["onboarding_done"], true);
        assert_eq!(saved["another_later_flag"], "kept as written");
        serde_json::from_value::<SessionV0_4_10>(saved).unwrap();
    }

    /// What this release saves stays readable by v0.4.10, which drops a whole session
    /// it cannot read: AI Denoise's group stays out of `copy_groups`, and fields from
    /// a later release are ones it skips.
    #[test]
    fn a_saved_session_stays_readable_by_the_release_before_ai_denoise() {
        for ai_denoise in [GroupInclusion::Included, GroupInclusion::Excluded] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("session.json");
            std::fs::write(&path, serde_json::to_vec(&later_release_session()).unwrap()).unwrap();
            let session: Session = crate::storage::read_json_or_default(&path);
            let mut e =
                Editor::with_context(&eframe::egui::Context::default(), None, session, None);
            e.session.set_file(Some(path.clone()));
            e.session
                .copy_groups
                .set(SettingGroup::AiDenoise, ai_denoise);
            e.session
                .copy_groups
                .set(SettingGroup::ColorNoiseReduction, GroupInclusion::Included);
            e.session.maximized = true;
            e.session.auto_advance = true;
            e.save_session().unwrap();
            let bytes = std::fs::read(&path).unwrap();
            let old: SessionV0_4_10 = serde_json::from_slice(&bytes).unwrap();
            assert!(old.maximized && old.auto_advance && old.onboarding_done);
            assert!(old.copy_groups.is_some_and(|g| !g.is_empty()));
            // And this release reads it back as it was.
            let back: Session = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(back.copy_groups(), Some(e.session.copy_groups.clone()));
        }
    }

    /// The Negative Conversion group, which no release before this one knows, never
    /// enters `copy_groups`: v0.4.10 reads the session strictly and would reset every
    /// preference over it, and the lenient releases after it would skip it anyway. It
    /// is saved apart, in `copy_negative`, a field older releases skip (and since
    /// v0.5.0 keep), so they lose at most that one checkbox. Synchronize's groups are
    /// written whole: every release that reads `sync_groups` skips names it doesn't
    /// know.
    #[test]
    fn a_saved_session_with_negative_conversion_stays_readable_by_older_releases() {
        for negative in [GroupInclusion::Included, GroupInclusion::Excluded] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("session.json");
            std::fs::write(&path, serde_json::to_vec(&later_release_session()).unwrap()).unwrap();
            let session: Session = crate::storage::read_json_or_default(&path);
            let mut e =
                Editor::with_context(&eframe::egui::Context::default(), None, session, None);
            e.session.set_file(Some(path.clone()));
            e.session
                .copy_groups
                .set(SettingGroup::NegativeConversion, negative);
            e.session
                .copy_groups
                .set(SettingGroup::Exposure, GroupInclusion::Included);
            let mut sync = crate::model::settings_groups::GroupSelection::none();
            sync.set(SettingGroup::NegativeConversion, GroupInclusion::Included);
            sync.set(SettingGroup::Exposure, GroupInclusion::Included);
            e.session.sync_groups = Some(sync.clone());
            if negative == GroupInclusion::Included {
                e.session.expanded.insert("Negative".into());
            }
            e.session.maximized = true;
            e.save_session().unwrap();
            let bytes = std::fs::read(&path).unwrap();
            let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert!(
                !json["copy_groups"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|g| g == "negative_conversion"),
                "{json}"
            );
            assert_eq!(json["copy_negative"], negative == GroupInclusion::Included);
            assert_eq!(
                json.get("expanded").is_some(),
                negative == GroupInclusion::Included
            );
            let old: SessionV0_4_10 = serde_json::from_slice(&bytes).unwrap();
            assert!(old.maximized && old.onboarding_done);
            assert!(
                old.copy_groups
                    .is_some_and(|g| g.iter().any(|g| matches!(g, GroupV0_4_10::Exposure)))
            );
            // This release reads it back as it was, Synchronize's groups and expanded too.
            let back: Session = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(back.copy_groups(), Some(e.session.copy_groups.clone()));
            assert_eq!(back.sync_groups, Some(sync));
            assert_eq!(back.expanded, e.session.expanded);
        }
    }

    /// Pinned panels, retired in v0.4.8, are still read strictly by v0.3.0 to v0.4.7:
    /// kept when they read as those releases expect, dropped when they do not.
    #[test]
    fn a_retired_field_is_kept_only_as_older_releases_read_it() {
        let mut session = later_release_session();
        session["pinned"] = json!(["Histogram", "Navigator"]);
        let saved = saved_through_the_editor(session.clone());
        assert_eq!(saved["pinned"], json!(["Histogram", "Navigator"]));
        serde_json::from_value::<PinnedV0_4_7>(saved).unwrap();
        for malformed in [json!(7), json!([1, 2]), json!(null), json!({"a": "b"})] {
            session["pinned"] = malformed;
            let saved = saved_through_the_editor(session.clone());
            assert!(saved.get("pinned").is_none(), "{saved}");
            assert_eq!(saved["another_later_flag"], "kept as written");
            serde_json::from_value::<PinnedV0_4_7>(saved).unwrap();
        }
    }
}

#[cfg(test)]
#[path = "session_editor_tests.rs"]
mod editor_tests;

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
