//! Headless two-tier [`AppCore::tick`] orchestration (`HostState -> TickOutcome`)
//! usable by any desktop frontend (`egui`, native macOS AppKit/SwiftUI, or tests)
//! with zero GUI crate dependencies.
use crate::app::core::AppCore;
use crate::app::shell::host::{HostState, TickSchedule};
use crate::app::work_core::Flushed;
use crate::app::worker::Event;
use crate::session::Module;
use std::time::{Duration, Instant};

/// Result of one [`AppCore::tick`] call: the next host wake schedule plus any
/// worker [`Event`]s drained from `self.rx` that were not consumed by
/// [`AppCore`] (and must be handled by the driving frontend).
pub struct TickOutcome {
    pub schedule: TickSchedule,
    pub events: Vec<Event>,
}

impl AppCore {
    /// Drives one headless desktop tick against `host`, returning when the host
    /// next needs to wake [`AppCore`] together with any frontend-bound worker
    /// [`Event`]s not consumed directly by [`AppCore`].
    ///
    /// Two-tier scheduling:
    /// - **Ungated tier** runs on every tick (even when the window is occluded
    ///   or minimized): core worker events, gesture lease deadlines, undo sync,
    ///   autosave due check, freed-memory release, editable-build pacing, and
    ///   library sidecar writer polling.
    /// - **Visible tier** runs only when `host.visible` is `true`: preview
    ///   polling, smart-collection and background-reader polling, and import
    ///   burst stacking.
    pub fn tick(&mut self, host: HostState) -> TickOutcome {
        let prev_now = self.begin_tick(host);
        let events = self.tick_ungated_core(host);
        if host.visible {
            self.tick_visible_core(true, false, false);
        }
        let schedule = self.end_tick(prev_now, host.now);
        TickOutcome { schedule, events }
    }

    /// Ungated core tick tier. Returns any frontend-bound worker [`Event`]s
    /// drained from `self.rx` that were not consumed by [`AppCore`].
    pub fn tick_ungated_core(&mut self, host: HostState) -> Vec<Event> {
        let remaining = self.drain_core_events();
        let _ = self.tick_gestures_core(host);
        self.sync_undo_core();
        let _ = self.autosave_core_at(host.now);
        self.tick_ungated_maintenance(host.now, false);
        let heavy_work = self.core_work_pauses_checksums();
        let checksums_user_paused = self.session.checksums_paused;
        if let Some(library) = self.library.as_mut() {
            library.sync_background_pause(heavy_work, checksums_user_paused);
            library.poll_sidecar_writer();
            self.messages.absorb(&mut library.messages);
        }
        remaining
    }

    /// Shared ungated maintenance run by both [`Self::tick_ungated_core`] and
    /// frontend tick loops: releases freed allocator memory once CPU work goes
    /// quiet, updates editable-preview build pacing, and while occluded or
    /// minimized drains completed preview workers so background catalog readers
    /// and remote availability scans do not stay paused until the window shows
    /// again.
    pub fn tick_ungated_maintenance(&mut self, now: Instant, extra_slow_previews: bool) {
        if let Some(after) = self.poll_freed(now) {
            self.schedule_after(after);
        }
        let pace = self.core_preview_pace(extra_slow_previews);
        self.editable_builds.set_pace(pace);
        if !self.host().visible {
            if let Some(library) = self.library.as_mut() {
                library.poll_preview_workers(true);
                self.messages.absorb(&mut library.messages);
            }
            self.sync_stand_in_renewals();
        }
    }

    /// Visible core tick tier: updates checksum pause and preview pace, polls
    /// Library previews/background readers, and runs import burst stacking when
    /// `stack_bursts_allowed` is true and no modal/busy work blocks it.
    pub fn tick_visible_core(
        &mut self,
        stack_bursts_allowed: bool,
        extra_pauses_checksums: bool,
        extra_slow_previews: bool,
    ) {
        let heavy_work = extra_pauses_checksums || self.core_work_pauses_checksums();
        let pace = self.core_preview_pace(extra_slow_previews);
        let stack_bursts = stack_bursts_allowed
            && self.module == Module::Library
            && !self.activity.is_busy()
            && !self.close.is_confirming_work();
        let loading = self.document.loading();
        let mut availability_waiting = false;
        if let Some(library) = self.library.as_mut() {
            library.sync_background_pause(heavy_work, self.session.checksums_paused);
            library.sync_availability_pause(loading);
            library.set_preview_pace(pace);
            library.poll_previews();
            library.sync_availability_pause(loading);
            availability_waiting = library.availability.checking()
                && library.availability.checking_progress().is_none();
            if stack_bursts {
                library.make_import_stacks();
            }
            self.messages.absorb(&mut library.messages);
        }
        self.sync_stand_in_renewals();
        if availability_waiting {
            self.schedule_after(Duration::from_millis(250));
        }
        if !self.activity.is_busy() && self.library.as_mut().is_some_and(|l| l.reread_is_due()) {
            // Flush any dirty Develop edit or wait for any in-flight autosave
            // before committing Read Metadata from Files so Undo snapshots the
            // latest edit and autosave cannot race the catalog write.
            let until = Instant::now() + Duration::from_millis(50);
            let flushed = self.flush_dirty_edit_by(until);
            match flushed {
                Flushed::Saved if !self.autosave.busy() => {
                    if let Some(library) = self.library.as_mut()
                        && let Some(reread) = library.take_ready_reread()
                    {
                        library.finish_ready_reread(reread, None);
                        self.messages.absorb(&mut library.messages);
                    }
                }
                Flushed::Failed => {
                    if let Some(library) = self.library.as_mut()
                        && let Some(reread) = library.take_ready_reread()
                    {
                        library.finish_ready_reread(
                            reread,
                            Some("Metadata not read: unsaved changes could not be saved first."),
                        );
                        self.messages.absorb(&mut library.messages);
                    }
                }
                Flushed::Saved | Flushed::Late => {
                    self.schedule_after(Duration::from_millis(50));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::core::AppCoreInit;
    use crate::app::develop::gestures::HoldKind;
    use crate::app::develop::model_installer::Installer as ModelInstaller;
    use crate::app::develop::profile_download_state::Downloads as ProfileDownloads;
    use crate::app::library::undo_commands::Edit;
    use crate::app::preferences::session::{CatalogPlace, Session, SessionState};
    use crate::app::shell::commands::types::{Command, Operation, Target};
    use crate::app::shell::commands_core::CoreCommandOutcome;
    use crate::app::shell::host::{DialogRunner, HostDialogResult, HostState, Wake};
    use crate::app::shell::undo_core::UndoStepOutcome;
    use crate::app::work_core::Flushed;
    use crate::app::worker::{Loader, RenderBackend, reference_loader, renderer_with_backend};
    use crate::catalog::Catalog;
    use crate::catalog_session::CatalogSession;
    use crate::edit_session::GestureId;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    };
    use std::time::{Duration, Instant};

    fn headless_core(now: Instant) -> (AppCore, Arc<AtomicUsize>) {
        let wakes = Arc::new(AtomicUsize::new(0));
        let w = Arc::clone(&wakes);
        let wake: Wake = Arc::new(move || {
            w.fetch_add(1, Ordering::Relaxed);
        });
        let (tx, rx) = mpsc::channel();
        let libraries = crate::libraries::Libraries::default();
        let decode_cache = libraries.decoded.clone();
        let loader = Loader::new(
            tx.clone(),
            wake.clone(),
            decode_cache.clone(),
            libraries.clone(),
        );
        let renderer = renderer_with_backend(tx.clone(), wake.clone(), RenderBackend::Cpu);
        let reference = reference_loader(tx.clone(), wake.clone(), decode_cache, libraries.clone());
        let ai_loupe = crate::app::worker::Latest::new(
            |_: crate::app::develop::ai_denoise_state::CachedLoad| {},
        );
        let ai_upscale_loupe = crate::app::worker::Latest::new(
            |_: crate::app::develop::ai_upscale_state::CachedLoad| {},
        );
        let export_backend = Arc::new(crate::develop::ExportBackend::cpu_only());
        let session = Session::default();
        let updates = crate::app::shell::updates_state::Updates::new(&session, None);
        let preview_builds = crate::app::library::preview_build_worker::PreviewBuilds::new(
            session.standard_preview_size(),
            session.discard_one_to_one_after(),
            Arc::clone(&export_backend),
        );
        let dialog_runner: DialogRunner = Arc::new(|_, done| done(HostDialogResult::Cancelled));
        let stand_in_tx = tx.clone();
        let stand_ins = crate::app::develop::stand_in::StandIns::new(
            move |stand_in| {
                let _ = stand_in_tx.send(Event::StandIn(Box::new(stand_in)));
            },
            wake.clone(),
            crate::catalog_environment::previews().clone(),
        );
        let session_state = SessionState::new(
            &session,
            None,
            None,
            CatalogPlace::of(&session),
            true,
            Default::default(),
            false,
        );
        let core = AppCore::new(AppCoreInit {
            wake: wake.clone(),
            now,
            dialog_runner,
            confirm_quit: false,
            libraries: libraries.clone(),
            watermarks: Default::default(),
            keyword_sets: Default::default(),
            ai_denoise: crate::ai_denoise::Service::new(
                libraries.ai_denoise.clone(),
                Default::default(),
            ),
            ai_denoise_model: ModelInstaller::new(
                std::env::temp_dir().join("rawmakase-headless-models"),
            ),
            ai_upscale: crate::ai_upscale::Service::new(
                libraries.ai_upscale.clone(),
                Default::default(),
            ),
            ai_upscale_model: ModelInstaller::upscale(
                std::env::temp_dir()
                    .join("rawmakase-headless-models")
                    .join("upscale"),
            ),
            faces_model: ModelInstaller::faces(
                std::env::temp_dir()
                    .join("rawmakase-headless-models")
                    .join("faces"),
            ),
            onnx_runtime: Default::default(),
            ai_loupe,
            ai_upscale_loupe,
            lensfun: crate::app::develop::lensfun::Lensfun::suggesting(
                false,
                libraries.lensfun.clone(),
            ),
            loader,
            renderer,
            reference_loader: reference,
            updates,
            preview_builds,
            export_backend,
            copies: crate::app::worker::editable_preview::decoder(libraries),
            stand_ins,
            raw_defaults: Arc::new(Default::default()),
            profile_library: String::new(),
            preset_list: false,
            look_list: false,
            profile_menu: Default::default(),
            profile_download: ProfileDownloads::default(),
            panels: Default::default(),
            session: session_state,
            tx,
            rx,
        });
        (core, wakes)
    }

    #[test]
    fn headless_app_core_edits_gestures_undo_commands_tick_and_exit() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let photos = dir.path().join("photos");
        std::fs::create_dir(&photos)?;
        std::fs::write(photos.join("a.ARW"), b"synthetic raw a")?;
        std::fs::write(photos.join("b.ARW"), b"synthetic raw b")?;
        let catalog_path = dir.path().join("headless.rawmakase");
        Catalog::create(&catalog_path)?.add_folder(&photos)?;

        let start = Instant::now();
        let (mut core, _wakes) = headless_core(start);

        // 1. Core events are consumed while frontend events (like CatalogReady)
        // are returned intact by tick(), never silently discarded.
        let opened = CatalogSession::open(&catalog_path.clone().into())?;
        let ready = crate::app::catalog::types::ReadyCatalog::new(opened);
        core.tx
            .send(Event::CatalogWorking("Opening catalog…".into()))
            .map_err(|_| anyhow::anyhow!("send failed"))?;
        core.tx
            .send(Event::CatalogReady(Ok(Box::new(ready))))
            .map_err(|_| anyhow::anyhow!("send failed"))?;
        let tick = core.tick(HostState::occluded(start));
        assert_eq!(core.catalog_work(), Some("Opening catalog…"));
        assert_eq!(tick.events.len(), 1);
        match tick.events.into_iter().next().unwrap() {
            Event::CatalogReady(Ok(ready)) => {
                core.set_catalog_work(None);
                let lib = core.install_ready_catalog(*ready);
                core.replace_library_core(lib);
            }
            other => panic!(
                "unexpected event returned from tick: {:?}",
                std::mem::discriminant(&other)
            ),
        }
        let library = core.library.as_ref().expect("catalog installed headlessly");
        assert_eq!(library.session.photos().len(), 2);
        let first = library.session.photos()[0].id;
        let second = library.session.photos()[1].id;
        assert_eq!(library.selected(), Some(first));

        // 2. Headless Library metadata edit + explicit target.photo_id + undo/redo
        let res = core.execute_core_operation(Command {
            operation: Operation::Metadata {
                edit: Edit::Rating(4),
                advance: false,
            },
            target: Target {
                photo_id: Some(second),
                ..Target::default()
            },
        });
        assert!(matches!(res, CoreCommandOutcome::Handled(Ok(_))));
        assert_eq!(
            core.library.as_ref().unwrap().photo(first).unwrap().rating,
            0
        );
        assert_eq!(
            core.library.as_ref().unwrap().photo(second).unwrap().rating,
            4
        );
        assert!(core.can_undo_core());
        assert_eq!(core.step_undo_core(false), UndoStepOutcome::Applied);
        assert_eq!(
            core.library.as_ref().unwrap().photo(second).unwrap().rating,
            0
        );
        assert_eq!(core.step_undo_core(true), UndoStepOutcome::Applied);
        assert_eq!(
            core.library.as_ref().unwrap().photo(second).unwrap().rating,
            4
        );

        // 3. Headless command state inspection & LibraryCore view/target helpers
        let state = core.command_state_core(Default::default());
        assert_eq!(state.mode, "library");
        assert!(core.core_closing_waits_for().is_none());
        assert!(core.core_running_work().is_empty());
        assert_eq!(core.library.as_ref().unwrap().shown_count(), 2);
        core.library.as_mut().unwrap().open_loupe_view();
        assert!(core.library.as_ref().unwrap().loupe_open());
        assert_eq!(
            core.resolve_photo_target(crate::app::shell::commands::types::PhotoTarget::Id(first))
                .unwrap(),
            first
        );
        let fwd = core.execute_core_operation(Command::new(Operation::Action(
            crate::app::shell::commands::types::Action::Reset,
        )));
        assert!(
            matches!(fwd, CoreCommandOutcome::Frontend(cmd) if matches!(cmd.operation, Operation::Action(_)))
        );

        // 4. Headless Develop edit, timed gesture deadline in TickSchedule, stale EditDraft rejection
        let draft = core.begin_draft_core();
        let (changed, _) = core.change_edit_core(None, |r| r.exposure = 1.25);
        assert!(changed);
        assert_eq!(core.document.edit.recipe().exposure, 1.25);
        // Stale draft from before the change must be rejected!
        let (applied, _) =
            core.commit_pointer_draft_core(GestureId::reserved(1), false, false, None, draft);
        assert!(!applied, "stale EditDraft must not overwrite newer edit");
        assert_eq!(core.document.edit.recipe().exposure, 1.25);

        // Replacing the catalog safely closes any open Develop document so
        // stale catalog_photo ids can never target the new catalog.
        core.document.catalog_photo = Some(first);
        let opened2 = CatalogSession::open(&catalog_path.into())?;
        let lib2 =
            core.install_ready_catalog(crate::app::catalog::types::ReadyCatalog::new(opened2));
        core.replace_library_core(lib2);
        assert_eq!(core.document.catalog_photo, None);

        // Timed gesture schedules exact deadline via two-tier tick(HostState)
        let deadline = start + Duration::from_millis(250);
        let (g_changed, _) = core.edit_gesture_core(
            GestureId::reserved(2),
            HoldKind::Timed { deadline },
            None,
            |r| r.contrast = 20.0,
        );
        assert!(g_changed);
        let tick = core.tick(HostState::visible_at(start + Duration::from_millis(50)));
        assert!(
            tick.schedule
                .next_deadline
                .is_some_and(|d| d <= Duration::from_millis(200)),
            "expected timed gesture wake <= 200ms, got {:?}",
            tick.schedule
        );
        // Advance past deadline -> gesture finishes and joins undo log
        let _ = core.tick(HostState::visible_at(deadline + Duration::from_millis(10)));
        assert_eq!(core.document.edit.current_gesture(), None);
        assert_eq!(core.step_undo_core(false), UndoStepOutcome::Applied);
        assert_eq!(core.document.edit.recipe().contrast, 0.0);

        // 5. Clean headless shutdown reporting both waited and flushed state
        let exit = core.exit_by(Instant::now() + crate::app::work_core::DEADLINE);
        assert_eq!(exit.flushed, Flushed::Saved);
        assert_eq!(
            exit.waited.detached, 0,
            "all core workers stopped cleanly: {:?}",
            exit.waited
        );
        Ok(())
    }

    #[test]
    fn headless_undo_of_closed_develop_metadata_returns_handled_open_develop() -> anyhow::Result<()>
    {
        let dir = tempfile::tempdir()?;
        let photos = dir.path().join("photos");
        std::fs::create_dir(&photos)?;
        std::fs::write(photos.join("a.ARW"), b"synthetic raw a")?;
        let catalog_path = dir.path().join("undo-open.rawmakase");
        Catalog::create(&catalog_path)?.add_folder(&photos)?;

        let start = Instant::now();
        let (mut core, _) = headless_core(start);
        let opened = CatalogSession::open(&catalog_path.into())?;
        let lib = core.install_ready_catalog(crate::app::catalog::types::ReadyCatalog::new(opened));
        core.replace_library_core(lib);
        let first = core.library.as_ref().unwrap().session.photos()[0].id;

        // Record a metadata edit while Develop was showing `first`.
        core.module = Module::Develop;
        core.document.catalog_photo = Some(first);
        let res = core.execute_core_operation(Command {
            operation: Operation::Metadata {
                edit: Edit::Rating(5),
                advance: false,
            },
            target: Target::default(),
        });
        assert!(matches!(res, CoreCommandOutcome::Handled(Ok(_))));
        assert_eq!(
            core.library.as_ref().unwrap().photo(first).unwrap().rating,
            5
        );

        // Close the Develop document so `first` is no longer open, then Undo
        // through `execute_core_operation`: must apply once and return
        // `HandledOpenDevelop(first)`, never `Frontend(Undo)`.
        core.close_document_core();
        core.module = Module::Library;
        let undo_res = core.execute_core_operation(Command::new(Operation::Action(
            crate::app::shell::commands::types::Action::Undo,
        )));
        assert!(
            matches!(undo_res, CoreCommandOutcome::HandledOpenDevelop(id) if id == first),
            "expected HandledOpenDevelop({first:?})"
        );
        assert_eq!(
            core.library.as_ref().unwrap().photo(first).unwrap().rating,
            0
        );
        assert!(!core.can_undo_core());
        assert!(core.can_redo_core());

        let _ = core.exit_by(Instant::now() + crate::app::work_core::DEADLINE);
        Ok(())
    }

    /// A catalog of one JPEG with one face found in it and finding people on, opened
    /// headlessly in the Library.
    fn headless_core_with_a_face(
        dir: &std::path::Path,
    ) -> anyhow::Result<(
        AppCore,
        crate::catalog::PhotoId,
        Vec<crate::catalog::FaceId>,
    )> {
        let photos = dir.join("photos");
        std::fs::create_dir(&photos)?;
        image::RgbImage::new(8, 8).save(photos.join("a.jpg"))?;
        let catalog_path = dir.join("people.rawmakase");
        let mut catalog = Catalog::create(&catalog_path)?;
        catalog.add_folder(&photos)?;
        let photo = catalog.photos()?[0].id;
        catalog.set_finds_people(true)?;
        let saved = catalog.save_face_scans(&[crate::catalog::FaceScan {
            photo,
            model: rawmakase_faces::FACES.key(),
            identity: crate::storage::Identity::read(&photos.join("a.jpg"))?,
            size: (8, 8),
            orientation: Some(1),
            faces: vec![crate::catalog::FoundFace {
                bbox: [0.1, 0.1, 0.5, 0.5],
                score: 0.9,
                pixels: 100.,
                landmarks: [[0.2, 0.2]; 5],
                embedding: vec![1., 0.],
            }],
        }])?;
        drop(catalog);
        let (mut core, _) = headless_core(Instant::now());
        let opened = CatalogSession::open(&catalog_path.into())?;
        let lib = core.install_ready_catalog(crate::app::catalog::types::ReadyCatalog::new(opened));
        core.replace_library_core(lib);
        Ok((core, photo, saved.added))
    }

    /// Delete All Face Data leaves no step of people's to undo or redo, logged or not
    /// yet logged, and keeps the others.
    #[test]
    fn deleting_face_data_forgets_peoples_undo_steps() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let (mut core, photo, faces) = headless_core_with_a_face(dir.path())?;
        let res = core.execute_core_operation(Command {
            operation: Operation::Metadata {
                edit: Edit::Rating(2),
                advance: false,
            },
            target: Target {
                photo_id: Some(photo),
                ..Target::default()
            },
        });
        assert!(matches!(res, CoreCommandOutcome::Handled(Ok(_))));
        let library = core.library.as_mut().unwrap();
        library.change_people(
            crate::catalog_session::PeopleEdit::Name(faces.clone(), "Ann".into()),
            "Name Ann",
        );
        core.sync_undo_core();
        assert_eq!(
            core.undo_log.len(),
            (2, 0),
            "the rating and the name, logged"
        );
        // One more, not yet logged.
        core.library.as_mut().unwrap().change_people(
            crate::catalog_session::PeopleEdit::Name(faces, "Bo".into()),
            "Name Bo",
        );
        core.delete_face_data()?;
        assert_eq!(core.undo_log.len(), (1, 0), "only the rating is left");
        core.sync_undo_core();
        assert_eq!(
            core.undo_log.len(),
            (1, 0),
            "nothing of people's was waiting"
        );
        assert!(!core.library.as_mut().unwrap().finds_people());
        let _ = core.exit_by(Instant::now() + crate::app::work_core::DEADLINE);
        Ok(())
    }

    /// A rating naming no photo goes nowhere while the People view hides the photos,
    /// headlessly too; one naming its photo is made.
    #[test]
    fn a_metadata_edit_naming_no_photo_leaves_what_the_people_view_hides() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let (mut core, photo, _) = headless_core_with_a_face(dir.path())?;
        core.library.as_mut().unwrap().select(Some(photo));
        core.library.as_mut().unwrap().view = crate::app::library::core::View::People;
        let rating = |photo_id| Command {
            operation: Operation::Metadata {
                edit: Edit::Rating(3),
                advance: false,
            },
            target: Target {
                photo_id,
                ..Target::default()
            },
        };
        let res = core.execute_core_operation(rating(None));
        assert!(
            matches!(&res, CoreCommandOutcome::Handled(Err(e)) if e.code == "people_view"),
            "refused"
        );
        assert_eq!(
            core.library.as_ref().unwrap().photo(photo).unwrap().rating,
            0
        );
        let res = core.execute_core_operation(rating(Some(photo)));
        assert!(matches!(res, CoreCommandOutcome::Handled(Ok(_))));
        assert_eq!(
            core.library.as_ref().unwrap().photo(photo).unwrap().rating,
            3
        );
        let _ = core.exit_by(Instant::now() + crate::app::work_core::DEADLINE);
        Ok(())
    }

    #[test]
    fn headless_tick_reports_failed_autosave_submit() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let photos = dir.path().join("photos");
        std::fs::create_dir(&photos)?;
        let raw_path = photos.join("a.ARW");
        std::fs::write(&raw_path, b"synthetic raw a")?;
        let catalog_path = dir.path().join("autosave-fail.rawmakase");
        Catalog::create(&catalog_path)?.add_folder(&photos)?;

        let start = Instant::now();
        let (mut core, _) = headless_core(start);
        let opened = CatalogSession::open(&catalog_path.into())?;
        let lib = core.install_ready_catalog(crate::app::catalog::types::ReadyCatalog::new(opened));
        core.replace_library_core(lib);
        let first = core.library.as_ref().unwrap().session.photos()[0].id;

        core.document.path = Some(raw_path.clone());
        core.document.catalog_photo = Some(first);
        core.document.file = Some(crate::storage::Identity::read(&raw_path)?);
        core.autosave = crate::app::develop::autosave::Autosave::gone();
        core.document.edit.save_state_mut().mark_changed_at(start);

        let _ = core.tick(HostState::occluded(start + Duration::from_secs(5)));
        assert!(
            core.messages
                .line()
                .contains("Edits not saved: the autosave thread could not start"),
            "expected save-failure message, got {:?}",
            core.messages.line()
        );

        let _ = core.exit_by(Instant::now() + crate::app::work_core::DEADLINE);
        Ok(())
    }

    /// Read Metadata from Files gives every photo whose file has develop
    /// settings a "From Metadata" step in its History at once, opened or not,
    /// on top of the step it is at, on every read, changed or not, as Lightroom
    /// does. One Undo takes a read back, History included.
    #[test]
    fn every_read_adds_a_from_metadata_step_to_each_photo() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let photos = dir.path().join("photos");
        std::fs::create_dir(&photos)?;
        // As the catalog keeps it: /private/var on macOS, \\?\ on Windows.
        let photos = std::fs::canonicalize(&photos)?;
        let chart =
            std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
                .join("../../tests/corpus/charts/synthetic-d65.dng");
        let sidecar = |exposure: &str| {
            format!(
                r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
                <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
                    <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
                        crs:HasSettings="True" crs:Exposure2012="{exposure}"/>
                </rdf:RDF>
            </x:xmpmeta>"#
            )
        };
        let mut paths = Vec::new();
        for name in ["a", "b"] {
            let path = photos.join(format!("{name}.dng"));
            std::fs::copy(&chart, &path)?;
            std::fs::write(photos.join(format!("{name}.xmp")), sidecar("+0.75"))?;
            paths.push(path);
        }
        let catalog_path = dir.path().join("reread-history.rawmakase");
        Catalog::create(&catalog_path)?.add_folder(&photos)?;
        let start = Instant::now();
        let (mut core, _) = headless_core(start);
        let opened = CatalogSession::open(&catalog_path.into())?;
        let lib = core.install_ready_catalog(crate::app::catalog::types::ReadyCatalog::new(opened));
        core.replace_library_core(lib);
        fn library(core: &AppCore) -> &crate::app::library::core::LibraryCore {
            core.library.as_ref().unwrap()
        }
        let id_of = |core: &AppCore, path: &std::path::Path| {
            library(core)
                .session
                .photos()
                .iter()
                .find(|p| p.path == path)
                .unwrap()
                .id
        };
        let (a, b) = (id_of(&core, &paths[0]), id_of(&core, &paths[1]));
        // Photo a has an edit of its own, with a History step.
        let own = crate::model::recipe::Recipe {
            exposure: -0.5,
            ..Default::default()
        };
        let history = crate::catalog::SavedHistory {
            origin: Default::default(),
            steps: vec![crate::catalog::SavedStep {
                name: "Exposure".into(),
                value: "-0.50".into(),
                recipe: own.clone(),
            }],
            applied: 1,
        };
        core.library
            .as_mut()
            .unwrap()
            .session
            .catalog_mut_for_tests()
            .save_edit(
                a,
                &paths[0],
                &crate::storage::Identity::read(&paths[0])?,
                &own,
                &Default::default(),
                crate::catalog::HistoryUpdate::Replace(&history),
            )?;
        let read = |core: &mut AppCore| -> anyhow::Result<()> {
            core.library.as_mut().unwrap().read_metadata_from_files(
                &[a, b],
                Default::default(),
                Default::default(),
            )?;
            let deadline = Instant::now() + Duration::from_secs(30);
            while core.library.as_ref().unwrap().rereading() {
                assert!(Instant::now() < deadline, "reread did not finish");
                let _ = core.tick(HostState::visible_at(Instant::now()));
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(())
        };
        let steps = |core: &AppCore, id| -> Vec<(String, f32)> {
            let saved = library(core)
                .session
                .catalog()
                .load_history(id)
                .readable()
                .unwrap()
                .unwrap_or_else(|| panic!("no History"));
            assert_eq!(saved.applied, saved.steps.len());
            saved
                .steps
                .iter()
                .map(|s| (s.name.clone(), s.recipe.exposure))
                .collect()
        };
        let exposure = |core: &AppCore, id, path: &std::path::Path| {
            library(core)
                .session
                .catalog()
                .load_edit(id, path)
                .unwrap()
                .unwrap()
                .recipe
                .exposure
        };
        let step = |name: &str, exposure: f32| (name.to_string(), exposure);

        read(&mut core)?;
        assert_eq!(
            steps(&core, a),
            [step("Exposure", -0.5), step("From Metadata", 0.75)]
        );
        assert_eq!(steps(&core, b), [step("From Metadata", 0.75)]);
        assert_eq!(exposure(&core, a, &paths[0]), 0.75);
        assert_eq!(exposure(&core, b, &paths[1]), 0.75);

        // Read again, unchanged: each photo still gets a step.
        let _ = core.library.as_mut().unwrap().take_descriptive_done();
        read(&mut core)?;
        assert_eq!(
            steps(&core, a),
            [
                step("Exposure", -0.5),
                step("From Metadata", 0.75),
                step("From Metadata", 0.75)
            ]
        );
        assert_eq!(steps(&core, b).len(), 2);

        // Photo b is edited after the read, its History left as it was: reading
        // the file again, unchanged, takes the file's settings again.
        let edited = crate::model::recipe::Recipe {
            exposure: -1.,
            ..Default::default()
        };
        core.library
            .as_mut()
            .unwrap()
            .session
            .catalog_mut_for_tests()
            .save_edit(
                b,
                &paths[1],
                &crate::storage::Identity::read(&paths[1])?,
                &edited,
                &Default::default(),
                crate::catalog::HistoryUpdate::Keep,
            )?;
        let _ = core.library.as_mut().unwrap().take_descriptive_done();
        read(&mut core)?;
        assert_eq!(exposure(&core, b, &paths[1]), 0.75);
        // The edit made outside History is a step of its own before the read's.
        assert_eq!(steps(&core, b).len(), 4);
        assert_eq!(
            steps(&core, b).last().unwrap(),
            &step("From Metadata", 0.75)
        );

        // The file changes; then one Undo takes that read back on both photos.
        std::fs::write(photos.join("a.xmp"), sidecar("+1.25"))?;
        std::fs::write(photos.join("b.xmp"), sidecar("+1.25"))?;
        let _ = core.library.as_mut().unwrap().take_descriptive_done();
        read(&mut core)?;
        assert_eq!(exposure(&core, a, &paths[0]), 1.25);
        assert_eq!(
            steps(&core, b).last().unwrap(),
            &step("From Metadata", 1.25)
        );
        let done = core.library.as_mut().unwrap().take_descriptive_done();
        assert_eq!(done.len(), 1);
        core.library
            .as_mut()
            .unwrap()
            .restore_descriptive_with_edits(
                &done[0].before,
                &done[0].after,
                &done[0].ratings_before,
                &done[0].ratings_after,
                &done[0].edits_before,
                &done[0].edits_after,
            )?;
        assert_eq!(exposure(&core, a, &paths[0]), 0.75);
        assert_eq!(steps(&core, a).len(), 4);
        assert_eq!(steps(&core, b).len(), 4);

        // Edited after the files are read, before what they hold is written:
        // a's History gains a step that leaves its settings as they were, b's
        // settings change. Both are left as they are then, and listed.
        core.library.as_mut().unwrap().read_metadata_from_files(
            &[a, b],
            Default::default(),
            Default::default(),
        )?;
        let deadline = Instant::now() + Duration::from_secs(30);
        while !core.library.as_mut().unwrap().poll_reread_batch() {
            assert!(Instant::now() < deadline, "files were not read");
            std::thread::sleep(Duration::from_millis(5));
        }
        let catalog = core
            .library
            .as_mut()
            .unwrap()
            .session
            .catalog_mut_for_tests();
        let mut history = catalog.load_history(a).readable().unwrap().unwrap();
        let same = history.steps.last().unwrap().recipe.clone();
        history.steps.push(crate::catalog::SavedStep {
            name: "Same".into(),
            value: String::new(),
            recipe: same.clone(),
        });
        history.applied = history.steps.len();
        catalog.save_edit(
            a,
            &paths[0],
            &crate::storage::Identity::read(&paths[0])?,
            &same,
            &Default::default(),
            crate::catalog::HistoryUpdate::Replace(&history),
        )?;
        catalog.save_edit(
            b,
            &paths[1],
            &crate::storage::Identity::read(&paths[1])?,
            &crate::model::recipe::Recipe {
                exposure: -2.,
                ..Default::default()
            },
            &Default::default(),
            crate::catalog::HistoryUpdate::Keep,
        )?;
        // The status line says the read is being saved for two frames before
        // the frame that saves it.
        let status = |core: &AppCore| {
            core.core_work_status(crate::app::work_core::Kind::MetadataReread)
                .map(|w| w.text)
        };
        for _ in 0..2 {
            assert_eq!(
                status(&core).as_deref(),
                Some("Saving metadata read from files…")
            );
            assert!(core.library.as_mut().unwrap().take_ready_reread().is_none());
        }
        let deadline = Instant::now() + Duration::from_secs(30);
        while core.library.as_ref().unwrap().rereading() {
            assert!(Instant::now() < deadline, "reread did not finish");
            let _ = core.tick(HostState::visible_at(Instant::now()));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(steps(&core, a).split_off(4), [step("Same", 0.75)]);
        assert_eq!(exposure(&core, b, &paths[1]), -2.);
        assert_eq!(steps(&core, b).len(), 4);
        let edited = |path: &std::path::Path| {
            format!(
                "{}: edited while its file was read; read it again",
                path.display()
            )
        };
        let mut left_out = core.library.as_mut().unwrap().take_reread_left_out().0;
        left_out.sort();
        assert_eq!(left_out, [edited(&paths[0]), edited(&paths[1])]);
        assert!(
            core.messages.line().contains("2 photos left as they were"),
            "{}",
            core.messages.line()
        );

        // While a's file is read, another connection reads other settings
        // into a's edit and History: a keeps that read's, b gets this one's.
        core.library.as_mut().unwrap().read_metadata_from_files(
            &[a, b],
            Default::default(),
            Default::default(),
        )?;
        let deadline = Instant::now() + Duration::from_secs(30);
        while !core.library.as_mut().unwrap().poll_reread_batch() {
            assert!(Instant::now() < deadline, "files were not read");
            std::thread::sleep(Duration::from_millis(5));
        }
        let catalog = core
            .library
            .as_mut()
            .unwrap()
            .session
            .catalog_mut_for_tests();
        let other = crate::model::recipe::Recipe {
            exposure: 3.,
            ..Default::default()
        };
        let mut history = catalog.load_history(a).readable().unwrap().unwrap();
        history.steps.push(crate::catalog::SavedStep {
            name: "From Metadata".into(),
            value: String::new(),
            recipe: other.clone(),
        });
        history.applied = history.steps.len();
        catalog.save_edit(
            a,
            &paths[0],
            &crate::storage::Identity::read(&paths[0])?,
            &other,
            &Default::default(),
            crate::catalog::HistoryUpdate::Replace(&history),
        )?;
        catalog.db_for_tests().execute(
            "UPDATE photos SET lightroom_develop=? WHERE id=?",
            rusqlite::params![sidecar("+3.00"), a.0],
        )?;
        let deadline = Instant::now() + Duration::from_secs(30);
        while core.library.as_ref().unwrap().rereading() {
            assert!(Instant::now() < deadline, "reread did not finish");
            let _ = core.tick(HostState::visible_at(Instant::now()));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(exposure(&core, a, &paths[0]), 3.);
        assert_eq!(steps(&core, a).last().unwrap(), &step("From Metadata", 3.));
        assert_eq!(
            steps(&core, b).last().unwrap(),
            &step("From Metadata", 1.25)
        );
        assert_eq!(
            core.library.as_mut().unwrap().take_reread_left_out().0,
            [edited(&paths[0])]
        );

        // Settings the read can't render are reported, file by file.
        std::fs::write(
            photos.join("a.xmp"),
            sidecar("+1.25").replace(
                "crs:Exposure2012",
                r#"crs:WhiteBalance="Unsupported" crs:Exposure2012"#,
            ),
        )?;
        read(&mut core)?;
        let _ = core.tick(HostState::visible_at(Instant::now()));
        let detail = core.messages.detail().unwrap_or_default().to_owned();
        assert!(
            core.messages
                .line()
                .contains("1 file has settings not rendered yet"),
            "{}",
            core.messages.line()
        );
        assert!(
            detail.contains("a.xmp") || detail.contains("a.dng"),
            "{detail}"
        );
        assert!(!detail.contains("b.dng"), "{detail}");
        // Read again untouched, they are reported again.
        read(&mut core)?;
        let _ = core.tick(HostState::visible_at(Instant::now()));
        assert!(
            core.messages
                .line()
                .contains("1 file has settings not rendered yet"),
            "{}",
            core.messages.line()
        );
        // A photo whose write is refused is left: its settings aren't reported,
        // and it isn't shown again.
        library(&core)
            .session
            .catalog()
            .db_for_tests()
            .execute_batch(&format!(
                "CREATE TEMP TRIGGER refuse BEFORE UPDATE ON photos WHEN NEW.id = {}
                 BEGIN SELECT RAISE(ABORT, 'refused here'); END;",
                a.0
            ))?;
        let _ = core.library.as_mut().unwrap().take_reread_finished();
        read(&mut core)?;
        let _ = core.tick(HostState::visible_at(Instant::now()));
        assert!(
            !core.messages.line().contains("not rendered"),
            "{}",
            core.messages.line()
        );
        let shown = core.library.as_mut().unwrap().take_reread_finished();
        assert!(shown.is_some_and(|ids| !ids.contains(&a)));
        library(&core)
            .session
            .catalog()
            .db_for_tests()
            .execute_batch("DROP TRIGGER refuse")?;
        let _ = core.library.as_mut().unwrap().take_reread_left_out();

        // Export options saved while the files are read are kept.
        core.library.as_mut().unwrap().read_metadata_from_files(
            &[a, b],
            Default::default(),
            Default::default(),
        )?;
        let deadline = Instant::now() + Duration::from_secs(30);
        while !core.library.as_mut().unwrap().poll_reread_batch() {
            assert!(Instant::now() < deadline, "files were not read");
            std::thread::sleep(Duration::from_millis(5));
        }
        let catalog = core
            .library
            .as_mut()
            .unwrap()
            .session
            .catalog_mut_for_tests();
        let saved = catalog.load_edit(a, &paths[0])?.unwrap();
        catalog.save_edit(
            a,
            &paths[0],
            &crate::storage::Identity::read(&paths[0])?,
            &saved.recipe,
            &crate::export_settings::ExportOptions {
                max_edge: 1234,
                ..Default::default()
            },
            crate::catalog::HistoryUpdate::Keep,
        )?;
        let deadline = Instant::now() + Duration::from_secs(30);
        while core.library.as_ref().unwrap().rereading() {
            assert!(Instant::now() < deadline, "reread did not finish");
            let _ = core.tick(HostState::visible_at(Instant::now()));
            std::thread::sleep(Duration::from_millis(5));
        }
        let saved = library(&core)
            .session
            .catalog()
            .load_edit(a, &paths[0])?
            .unwrap();
        assert_eq!(saved.export.max_edge, 1234);
        assert_eq!(
            core.library.as_mut().unwrap().take_reread_left_out().0,
            [edited(&paths[0])]
        );

        // A History this release can't read is left as it is, with its photo.
        let catalog = core
            .library
            .as_mut()
            .unwrap()
            .session
            .catalog_mut_for_tests();
        catalog.db_for_tests().execute(
            "UPDATE develop_history SET data=x'00' WHERE photo=?",
            rusqlite::params![b.0],
        )?;
        let before = exposure(&core, b, &paths[1]);
        read(&mut core)?;
        assert_eq!(exposure(&core, b, &paths[1]), before);
        let left_out = core.library.as_mut().unwrap().take_reread_left_out().0;
        assert_eq!(left_out.len(), 1, "{left_out:?}");
        assert!(
            left_out[0].starts_with(&format!(
                "{}: Its History can't be read",
                paths[1].display()
            )),
            "{left_out:?}"
        );

        // Undoing a read leaves a photo whose settings were saved since, and
        // says so until dismissed.
        std::fs::write(photos.join("a.xmp"), sidecar("+1.50"))?;
        let _ = core.library.as_mut().unwrap().take_descriptive_done();
        core.sync_undo_core();
        read(&mut core)?;
        assert_eq!(exposure(&core, a, &paths[0]), 1.5);
        core.library
            .as_mut()
            .unwrap()
            .session
            .catalog_mut_for_tests()
            .save_edit(
                a,
                &paths[0],
                &crate::storage::Identity::read(&paths[0])?,
                &crate::model::recipe::Recipe {
                    exposure: 2.,
                    ..Default::default()
                },
                &Default::default(),
                crate::catalog::HistoryUpdate::Keep,
            )?;
        core.sync_undo_core();
        // The editor applies a read's Undo (headless Undo hands it over).
        let mut command = core.undo_log.pop_undo().unwrap();
        // A photo the Undo leaves isn't shown again (b, whose History can't be
        // read, was no part of the read).
        assert_eq!(
            core.apply_core_command(&mut command, false),
            crate::app::shell::undo_core::CoreUndoOutcome::Applied
        );
        assert_eq!(exposure(&core, a, &paths[0]), 2.);
        assert!(
            core.messages
                .line()
                .contains("Develop edits of 1 photo left as they are"),
            "{}",
            core.messages.line()
        );
        assert!(
            core.messages
                .detail()
                .is_some_and(|d| d.contains(&paths[0].display().to_string())),
            "{:?}",
            core.messages.detail()
        );

        let _ = core.exit_by(Instant::now() + crate::app::work_core::DEADLINE);
        Ok(())
    }

    /// A read's Undo leaves a photo the read skipped, its rating too: rated in
    /// another window while its file was read, it keeps that rating. A photo
    /// read in part is listed as such, not as left.
    /// Undo of a read puts back only what the read changed, and Redo leaves a
    /// photo whose edit the Undo left.
    #[test]
    fn a_reads_undo_and_redo_touch_only_what_it_changed() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let photos = std::fs::canonicalize(dir.path())?.join("photos");
        std::fs::create_dir(&photos)?;
        let chart =
            std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
                .join("../../tests/corpus/charts/synthetic-d65.dng");
        let path = photos.join("a.dng");
        std::fs::copy(&chart, &path)?;
        std::fs::write(
            photos.join("a.xmp"),
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
                <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
                    <rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/"
                        xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
                        xmp:Rating="2" crs:HasSettings="True" crs:Exposure2012="+0.50"/>
                </rdf:RDF>
            </x:xmpmeta>"#,
        )?;
        let catalog_path = dir.path().join("undo-redo.rawmakase");
        Catalog::create(&catalog_path)?.add_folder(&photos)?;
        let (mut core, _) = headless_core(Instant::now());
        let opened = CatalogSession::open(&catalog_path.into())?;
        let lib = core.install_ready_catalog(crate::app::catalog::types::ReadyCatalog::new(opened));
        core.replace_library_core(lib);
        let a = core.library.as_ref().unwrap().session.photos()[0].id;
        let read = |core: &mut AppCore| -> anyhow::Result<crate::app::shell::undo_log::Command> {
            let library = core.library.as_mut().unwrap();
            let _ = library.take_descriptive_done();
            library.read_metadata_from_files(&[a], Default::default(), Default::default())?;
            let deadline = Instant::now() + Duration::from_secs(30);
            while library.reread.is_some() {
                assert!(Instant::now() < deadline, "reread did not finish");
                library.poll_reread();
                std::thread::sleep(Duration::from_millis(5));
            }
            let mut done = library.take_descriptive_done();
            assert_eq!(done.len(), 1);
            Ok(crate::app::shell::undo_log::Command::Descriptive(Box::new(
                done.remove(0),
            )))
        };
        let rating = |core: &AppCore| core.library.as_ref().unwrap().photo(a).unwrap().rating;
        let exposure = |core: &AppCore| {
            core.library
                .as_ref()
                .unwrap()
                .session
                .catalog()
                .load_edit(a, &path)
                .unwrap()
                .unwrap()
                .recipe
                .exposure
        };
        let steps = |core: &AppCore| {
            core.library
                .as_ref()
                .unwrap()
                .session
                .catalog()
                .load_history(a)
                .readable()
                .unwrap()
                .unwrap()
                .steps
                .len()
        };
        read(&mut core)?;
        assert_eq!(rating(&core), 2);

        // Read again unchanged, then rated elsewhere: Undo leaves the rating.
        let mut command = read(&mut core)?;
        core.library
            .as_mut()
            .unwrap()
            .session
            .catalog_mut_for_tests()
            .db_for_tests()
            .execute("UPDATE photos SET rating=4 WHERE id=?", [a.0])?;
        core.library
            .as_mut()
            .unwrap()
            .session
            .refresh_photos(&[a])?;
        let _ = core.apply_core_command(&mut command, false);
        assert_eq!(rating(&core), 4);

        // Rated 5 elsewhere, not shown yet; read; labelled elsewhere: Undo
        // puts back the rating the read found and keeps the label.
        core.library
            .as_mut()
            .unwrap()
            .session
            .catalog_mut_for_tests()
            .db_for_tests()
            .execute_batch(&format!("UPDATE photos SET rating=5 WHERE id={}", a.0))?;
        let mut command = read(&mut core)?;
        assert_eq!(rating(&core), 2);
        core.library
            .as_mut()
            .unwrap()
            .session
            .catalog_mut_for_tests()
            .db_for_tests()
            .execute_batch(&format!("UPDATE photos SET label='Red' WHERE id={}", a.0))?;
        core.library
            .as_mut()
            .unwrap()
            .session
            .refresh_photos(&[a])?;
        let _ = core.apply_core_command(&mut command, false);
        let photo = core.library.as_ref().unwrap().photo(a).unwrap();
        assert_eq!((photo.rating, photo.label.as_str()), (5, "Red"));

        // An Undo whose rating can't be written puts nothing back.
        let mut command = read(&mut core)?;
        core.library
            .as_mut()
            .unwrap()
            .session
            .catalog_mut_for_tests()
            .db_for_tests()
            .execute_batch(&format!(
                "CREATE TEMP TRIGGER refuse BEFORE UPDATE OF rating ON photos WHEN NEW.id = {}
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
                a.0
            ))?;
        let steps_read = steps(&core);
        assert_eq!(
            core.apply_core_command(&mut command, false),
            crate::app::shell::undo_core::CoreUndoOutcome::Failed
        );
        assert_eq!((rating(&core), steps(&core)), (2, steps_read));
        core.library
            .as_mut()
            .unwrap()
            .session
            .catalog_mut_for_tests()
            .db_for_tests()
            .execute_batch("DROP TRIGGER refuse")?;
        let _ = core.apply_core_command(&mut command, false);
        assert_eq!(rating(&core), 5);

        // Read, then edited elsewhere: Undo leaves the edit. Put back as it
        // was before the read, Redo leaves it too: the Undo didn't take it back.
        let mut command = read(&mut core)?;
        let crate::app::shell::undo_log::Command::Descriptive(change) = &command else {
            unreachable!()
        };
        let before = change.edits_before.clone();
        core.library
            .as_mut()
            .unwrap()
            .session
            .catalog_mut_for_tests()
            .save_edit(
                a,
                &path,
                &crate::storage::Identity::read(&path)?,
                &crate::model::recipe::Recipe {
                    exposure: 2.,
                    ..Default::default()
                },
                &Default::default(),
                crate::catalog::HistoryUpdate::Keep,
            )?;
        let _ = core.apply_core_command(&mut command, false);
        assert_eq!(exposure(&core), 2.);
        core.library
            .as_mut()
            .unwrap()
            .session
            .catalog_mut_for_tests()
            .restore_metadata_with_edits(&[], &[], &[], &[], &before, &[])?;
        let restored = steps(&core);
        let _ = core.apply_core_command(&mut command, true);
        assert_eq!(steps(&core), restored);
        let _ = core.exit_by(Instant::now() + crate::app::work_core::DEADLINE);
        Ok(())
    }

    /// Two photos whose folders were located at the same directory are read
    /// each as itself: each gets its own step, and neither is left out.
    #[test]
    fn two_photos_at_one_path_are_each_read() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let base = std::fs::canonicalize(dir.path())?;
        let chart =
            std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
                .join("../../tests/corpus/charts/synthetic-d65.dng");
        let sidecar = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
                <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
                    <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
                        crs:HasSettings="True" crs:Exposure2012="+0.50"/>
                </rdf:RDF>
            </x:xmpmeta>"#;
        let (x, y) = (base.join("x"), base.join("y"));
        let catalog_path = base.join("one-path.rawmakase");
        let mut catalog = Catalog::create(&catalog_path)?;
        for folder in [&x, &y] {
            std::fs::create_dir(folder)?;
            std::fs::copy(&chart, folder.join("keep.dng"))?;
            std::fs::write(folder.join("keep.xmp"), sidecar)?;
            catalog.add_folder(folder)?;
        }
        let y_root = catalog
            .roots()?
            .into_iter()
            .find(|r| std::path::Path::new(&r.1) == y)
            .unwrap()
            .0;
        catalog.relink_root(y_root, &x)?;
        drop(catalog);
        let (mut core, _) = headless_core(Instant::now());
        let opened = CatalogSession::open(&catalog_path.into())?;
        let lib = core.install_ready_catalog(crate::app::catalog::types::ReadyCatalog::new(opened));
        core.replace_library_core(lib);
        let library = core.library.as_mut().unwrap();
        let ids: Vec<_> = library.session.photos().iter().map(|p| p.id).collect();
        assert_eq!(ids.len(), 2);
        library.read_metadata_from_files(&ids, Default::default(), Default::default())?;
        let deadline = Instant::now() + Duration::from_secs(30);
        while library.reread.is_some() {
            assert!(Instant::now() < deadline, "reread did not finish");
            library.poll_reread();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(library.take_reread_left_out(), Default::default());
        for id in ids {
            let saved = library
                .session
                .catalog()
                .load_history(id)
                .readable()?
                .unwrap();
            let last = saved.steps.last().unwrap();
            assert_eq!(
                (last.name.as_str(), last.recipe.exposure),
                ("From Metadata", 0.5)
            );
        }
        let _ = core.exit_by(Instant::now() + crate::app::work_core::DEADLINE);
        Ok(())
    }

    /// What [`read_one_photo`] found.
    struct OneRead {
        rating: i32,
        history: bool,
        left: Vec<String>,
        partial: Vec<String>,
        /// The rating after the read's Undo, if it has one.
        undone: Option<i32>,
    }

    /// Reads the sidecar `xmp` of a photo whose original was imported, after
    /// `before`. Gives the photo's rating, whether it has a
    /// History, the photos left out and those read in part, and the read's
    /// Undo, done.
    fn read_one_photo(
        xmp_attrs: &str,
        before: impl FnOnce(&std::path::Path),
    ) -> anyhow::Result<OneRead> {
        let dir = tempfile::tempdir()?;
        let photos = std::fs::canonicalize(dir.path())?.join("photos");
        std::fs::create_dir(&photos)?;
        let raw = photos.join("a.ARW");
        std::fs::write(&raw, b"synthetic raw")?;
        let catalog_path = dir.path().join("replaced.rawmakase");
        Catalog::create(&catalog_path)?.add_folder(&photos)?;
        // Written after the import, so only the read can give the rating.
        std::fs::write(
            photos.join("a.xmp"),
            format!(
                r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
                <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
                    <rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/"
                        xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" {xmp_attrs}/>
                </rdf:RDF>
            </x:xmpmeta>"#
            ),
        )?;
        before(&raw);
        let (mut core, _) = headless_core(Instant::now());
        let opened = CatalogSession::open(&catalog_path.into())?;
        let lib = core.install_ready_catalog(crate::app::catalog::types::ReadyCatalog::new(opened));
        core.replace_library_core(lib);
        let library = core.library.as_mut().unwrap();
        let a = library.session.photos()[0].id;
        library.read_metadata_from_files(&[a], Default::default(), Default::default())?;
        let deadline = Instant::now() + Duration::from_secs(30);
        while !library.poll_reread_batch() {
            assert!(Instant::now() < deadline, "files were not read");
            std::thread::sleep(Duration::from_millis(5));
        }
        while library.reread.is_some() {
            assert!(Instant::now() < deadline, "reread did not finish");
            library.poll_reread();
            std::thread::sleep(Duration::from_millis(5));
        }
        let rating = library.photo(a).unwrap().rating;
        let history = library
            .session
            .catalog()
            .load_history(a)
            .readable()
            .unwrap()
            .is_some();
        let (left, partial) = library.take_reread_left_out();
        let done = library.take_descriptive_done();
        let undone = match done.first() {
            Some(done) => {
                library.restore_descriptive_with_edits(
                    &done.before,
                    &done.after,
                    &done.ratings_before,
                    &done.ratings_after,
                    &done.edits_before,
                    &done.edits_after,
                )?;
                Some(library.photo(a).unwrap().rating)
            }
            None => None,
        };
        let _ = core.exit_by(Instant::now() + crate::app::work_core::DEADLINE);
        Ok(OneRead {
            rating,
            history,
            left,
            partial,
            undone,
        })
    }

    #[test]
    fn a_missing_originals_sidecar_is_read_without_its_develop_settings() -> anyhow::Result<()> {
        let OneRead {
            rating,
            history,
            left,
            partial,
            undone,
        } = read_one_photo(
            r#"xmp:Rating="2" crs:HasSettings="True" crs:Exposure2012="+0.50""#,
            |raw| std::fs::remove_file(raw).unwrap(),
        )?;
        assert_eq!(rating, 2);
        assert!(!history, "no From Metadata step without the file");
        assert!(left.is_empty(), "{left:?}");
        assert_eq!(partial.len(), 1, "{partial:?}");
        assert!(
            partial[0].contains("wait for the photo's file"),
            "{partial:?}"
        );
        assert_eq!(undone, Some(0));
        // Only develop settings, which need the file, and a face with no
        // name, which People can't keep: nothing is read.
        let OneRead {
            rating,
            history,
            left,
            partial,
            undone,
        } = read_one_photo(
            r#"crs:HasSettings="True" crs:Exposure2012="+0.50"
                xmlns:mwg-rs="http://www.metadataworkinggroup.com/schemas/regions/"
                xmlns:stArea="http://ns.adobe.com/xmp/sType/Area#"><mwg-rs:Regions rdf:parseType="Resource"><mwg-rs:RegionList><rdf:Bag><rdf:li rdf:parseType="Resource"><mwg-rs:Area stArea:x="0.5" stArea:y="0.5" stArea:w="0.2" stArea:h="0.2" stArea:unit="normalized"/><mwg-rs:Type>Face</mwg-rs:Type></rdf:li></rdf:Bag></mwg-rs:RegionList></mwg-rs:Regions></rdf:Description><rdf:Description rdf:about="""#,
            |raw| std::fs::remove_file(raw).unwrap(),
        )?;
        assert_eq!(rating, 0);
        assert!(!history);
        assert!(partial.is_empty(), "{partial:?}");
        assert_eq!(left.len(), 1, "{left:?}");
        assert_eq!(undone, None);
        // Nor with a headline, which names files but isn't kept.
        let OneRead { left, partial, .. } = read_one_photo(
            r#"crs:HasSettings="True" crs:Exposure2012="+0.50"
                xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/" photoshop:Headline="Example""#,
            |raw| std::fs::remove_file(raw).unwrap(),
        )?;
        assert!(partial.is_empty(), "{partial:?}");
        assert_eq!(left.len(), 1, "{left:?}");
        // Neither the file nor its sidecar: listed as not read.
        let OneRead { left, partial, .. } = read_one_photo(r#"xmp:Rating="2""#, |raw| {
            std::fs::remove_file(raw).unwrap();
            std::fs::remove_file(raw.with_extension("xmp")).unwrap();
        })?;
        assert!(partial.is_empty(), "{partial:?}");
        assert_eq!(left.len(), 1, "{left:?}");
        assert!(left[0].contains("missing"), "{left:?}");
        Ok(())
    }

    /// The face regions a missing original may hold are unknown, so a read of
    /// its sidecar alone keeps those the catalog has, as a file that can't be
    /// opened does.
    #[test]
    fn a_missing_originals_face_regions_are_kept() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let photos = std::fs::canonicalize(dir.path())?.join("photos");
        std::fs::create_dir(&photos)?;
        let raw = photos.join("a.ARW");
        std::fs::write(&raw, b"synthetic raw")?;
        let sidecar = |body: &str| {
            std::fs::write(
                photos.join("a.xmp"),
                format!(
                    r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/"
 xmlns:mwg-rs="http://www.metadataworkinggroup.com/schemas/regions/"
 xmlns:stArea="http://ns.adobe.com/xmp/sType/Area#">{body}</rdf:Description></rdf:RDF></x:xmpmeta>"#
                ),
            )
        };
        sidecar(
            r#"<xmp:Rating>1</xmp:Rating><mwg-rs:Regions rdf:parseType="Resource"><mwg-rs:RegionList><rdf:Bag><rdf:li rdf:parseType="Resource"><mwg-rs:Area stArea:x="0.5" stArea:y="0.5" stArea:w="0.2" stArea:h="0.2" stArea:unit="normalized"/><mwg-rs:Name>Ann</mwg-rs:Name><mwg-rs:Type>Face</mwg-rs:Type></rdf:li></rdf:Bag></mwg-rs:RegionList></mwg-rs:Regions>"#,
        )?;
        let catalog_path = dir.path().join("regions.rawmakase");
        Catalog::create(&catalog_path)?.add_folder(&photos)?;
        let (mut core, _) = headless_core(Instant::now());
        let opened = CatalogSession::open(&catalog_path.into())?;
        let lib = core.install_ready_catalog(crate::app::catalog::types::ReadyCatalog::new(opened));
        core.replace_library_core(lib);
        let library = core.library.as_mut().unwrap();
        let a = library.session.photos()[0].id;
        let regions = |library: &mut crate::LibraryCore| -> i64 {
            library
                .session
                .catalog_mut_for_tests()
                .db_for_tests()
                .query_row("SELECT count(*) FROM faces WHERE model='mwg-rs'", [], |r| {
                    r.get(0)
                })
                .unwrap()
        };
        assert_eq!(regions(library), 1, "the import reads the region");
        std::fs::remove_file(&raw)?;
        sidecar("<xmp:Rating>2</xmp:Rating>")?;
        library.read_metadata_from_files(&[a], Default::default(), Default::default())?;
        let deadline = Instant::now() + Duration::from_secs(30);
        while library.reread.is_some() {
            assert!(Instant::now() < deadline, "reread did not finish");
            library.poll_reread();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(library.photo(a).unwrap().rating, 2);
        assert_eq!(regions(library), 1);
        // A sidecar whose regions are none of them faces has no faces either.
        sidecar(
            r#"<xmp:Rating>3</xmp:Rating><mwg-rs:Regions rdf:parseType="Resource"><mwg-rs:RegionList><rdf:Bag><rdf:li rdf:parseType="Resource"><mwg-rs:Area stArea:x="0.5" stArea:y="0.5" stArea:w="0.2" stArea:h="0.2" stArea:unit="normalized"/><mwg-rs:Name>Rex</mwg-rs:Name><mwg-rs:Type>Pet</mwg-rs:Type></rdf:li></rdf:Bag></mwg-rs:RegionList></mwg-rs:Regions>"#,
        )?;
        library.read_metadata_from_files(&[a], Default::default(), Default::default())?;
        while library.reread.is_some() {
            assert!(Instant::now() < deadline, "reread did not finish");
            library.poll_reread();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(library.photo(a).unwrap().rating, 3);
        assert_eq!(regions(library), 1);
        // Nor does one whose faces have no names, which People can't keep.
        sidecar(
            r#"<xmp:Rating>4</xmp:Rating><mwg-rs:Regions rdf:parseType="Resource"><mwg-rs:RegionList><rdf:Bag><rdf:li rdf:parseType="Resource"><mwg-rs:Area stArea:x="0.5" stArea:y="0.5" stArea:w="0.2" stArea:h="0.2" stArea:unit="normalized"/><mwg-rs:Name> </mwg-rs:Name><mwg-rs:Type>Face</mwg-rs:Type></rdf:li><rdf:li rdf:parseType="Resource"><mwg-rs:Area stArea:x="0.2" stArea:y="0.2" stArea:w="0.1" stArea:h="0.1" stArea:unit="normalized"/><mwg-rs:Type>Face</mwg-rs:Type></rdf:li></rdf:Bag></mwg-rs:RegionList></mwg-rs:Regions>"#,
        )?;
        library.read_metadata_from_files(&[a], Default::default(), Default::default())?;
        while library.reread.is_some() {
            assert!(Instant::now() < deadline, "reread did not finish");
            library.poll_reread();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(library.photo(a).unwrap().rating, 4);
        assert_eq!(regions(library), 1);
        let _ = core.exit_by(Instant::now() + crate::app::work_core::DEADLINE);
        Ok(())
    }

    #[test]
    fn a_reads_undo_leaves_the_photos_it_skipped() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let photos = dir.path().join("photos");
        std::fs::create_dir(&photos)?;
        // As the catalog keeps it: /private/var on macOS, \\?\ on Windows.
        let photos = std::fs::canonicalize(&photos)?;
        for name in ["a.ARW", "b.ARW", "c.ARW"] {
            std::fs::write(photos.join(name), b"synthetic raw")?;
        }
        let catalog_path = dir.path().join("skipped.rawmakase");
        Catalog::create(&catalog_path)?.add_folder(&photos)?;
        let (mut core, _) = headless_core(Instant::now());
        let opened = CatalogSession::open(&catalog_path.into())?;
        let lib = core.install_ready_catalog(crate::app::catalog::types::ReadyCatalog::new(opened));
        core.replace_library_core(lib);
        let library = core.library.as_mut().unwrap();
        let id = |library: &crate::LibraryCore, name: &str| {
            library
                .session
                .photos()
                .iter()
                .find(|p| p.path.ends_with(name))
                .unwrap()
                .id
        };
        let [a, b, c] = [
            id(library, "a.ARW"),
            id(library, "b.ARW"),
            id(library, "c.ARW"),
        ];
        let sidecar = |attrs: &str, body: &str| {
            format!(
                r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
                <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
                    <rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/"
                        xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" {attrs}>{body}</rdf:Description>
                </rdf:RDF>
            </x:xmpmeta>"#
            )
        };
        // a's settings can't be worked out for this synthetic RAW: it is left.
        std::fs::write(
            photos.join("a.xmp"),
            sidecar(
                r#"xmp:Rating="3" crs:HasSettings="True" crs:Exposure2012="+1.00""#,
                "",
            ),
        )?;
        std::fs::write(photos.join("b.xmp"), sidecar(r#"xmp:Rating="2""#, ""))?;
        // c's develop settings can't be read, its rating can: read in part.
        std::fs::write(
            photos.join("c.xmp"),
            sidecar(
                r#"xmp:Rating="4" crs:HasSettings="True""#,
                "<crs:ToneCurvePV2012><rdf:Seq><rdf:li>not,a,point</rdf:li></rdf:Seq></crs:ToneCurvePV2012>",
            ),
        )?;
        let rating = |library: &crate::LibraryCore, id: crate::catalog::PhotoId| {
            library.photo(id).unwrap().rating
        };
        library.read_metadata_from_files(&[a, b, c], Default::default(), Default::default())?;
        let deadline = Instant::now() + Duration::from_secs(30);
        while !library.poll_reread_batch() {
            assert!(Instant::now() < deadline, "files were not read");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        // Another window rates a while its file is read.
        library
            .session
            .catalog_mut_for_tests()
            .db_for_tests()
            .execute("UPDATE photos SET rating=5 WHERE id=?", [a.0])?;
        let deadline = Instant::now() + Duration::from_secs(30);
        while library.reread.is_some() {
            assert!(Instant::now() < deadline, "reread did not finish");
            library.poll_reread();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(
            [rating(library, a), rating(library, b), rating(library, c)],
            [5, 2, 4]
        );
        let (left, partial) = library.take_reread_left_out();
        assert_eq!(left.len(), 1, "{left:?}");
        assert!(left[0].starts_with(&photos.join("a.ARW").display().to_string()));
        assert_eq!(partial.len(), 1, "{partial:?}");
        assert!(partial[0].starts_with(&photos.join("c.ARW").display().to_string()));

        let done = library.take_descriptive_done();
        assert_eq!(done.len(), 1);
        library.restore_descriptive_with_edits(
            &done[0].before,
            &done[0].after,
            &done[0].ratings_before,
            &done[0].ratings_after,
            &done[0].edits_before,
            &done[0].edits_after,
        )?;
        assert_eq!(
            [rating(library, a), rating(library, b), rating(library, c)],
            [5, 0, 0]
        );

        // A photo whose write is refused is rolled back, and listed once.
        library
            .session
            .catalog_mut_for_tests()
            .db_for_tests()
            .execute_batch(&format!(
                "CREATE TEMP TRIGGER refuse BEFORE UPDATE OF rating ON photos WHEN NEW.id = {}
                 BEGIN SELECT RAISE(ABORT, 'refused here'); END;",
                b.0
            ))?;
        std::fs::write(photos.join("b.xmp"), sidecar(r#"xmp:Rating="1""#, ""))?;
        library.read_metadata_from_files(&[b], Default::default(), Default::default())?;
        let deadline = Instant::now() + Duration::from_secs(30);
        while library.reread.is_some() {
            assert!(Instant::now() < deadline, "reread did not finish");
            library.poll_reread();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(rating(library, b), 0);
        let detail = library.messages.detail().unwrap_or_default().to_owned();
        assert_eq!(detail.matches("refused here").count(), 1, "{detail}");
        let (left, partial) = library.take_reread_left_out();
        assert!(partial.is_empty());
        assert_eq!(left.len(), 1, "{left:?}");
        assert!(left[0].contains("refused here"), "{left:?}");
        let _ = core.exit_by(Instant::now() + crate::app::work_core::DEADLINE);
        Ok(())
    }

    /// Headless `AppCore::tick` flushes a dirty Develop edit before committing
    /// Read Metadata from Files (never deadlocking against deferred autosave),
    /// respects `holds_catalog_writes()`, and aborts cleanly if flushing fails.
    #[test]
    fn headless_tick_flushes_dirty_edit_before_committing_reread_and_respects_write_lock()
    -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let photos = dir.path().join("photos");
        std::fs::create_dir(&photos)?;
        // As the catalog keeps it: /private/var on macOS, \\?\ on Windows.
        let photos = std::fs::canonicalize(&photos)?;
        let raw_path = photos.join("a.ARW");
        std::fs::write(&raw_path, b"synthetic raw a")?;
        std::fs::write(
            photos.join("a.xmp"),
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
                <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
                    <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
                        crs:HasSettings="True" crs:Exposure2012="+1.00"/>
                </rdf:RDF>
            </x:xmpmeta>"#,
        )?;
        let catalog_path = dir.path().join("reread-headless.rawmakase");
        Catalog::create(&catalog_path)?.add_folder(&photos)?;

        let start = Instant::now();
        let (mut core, _) = headless_core(start);
        let opened = CatalogSession::open(&catalog_path.into())?;
        let lib = core.install_ready_catalog(crate::app::catalog::types::ReadyCatalog::new(opened));
        core.replace_library_core(lib);
        let first = core.library.as_ref().unwrap().session.photos()[0].id;

        // Open `first` with an unsaved Develop edit.
        core.document.path = Some(raw_path.clone());
        core.document.catalog_photo = Some(first);
        core.document.file = Some(crate::storage::Identity::read(&raw_path)?);
        core.document.edit.setup_mut().exposure = -0.5;
        core.document.edit.save_state_mut().mark_changed_at(start);

        // Hold catalog writes while reread finishes reading on the worker:
        // `tick_visible_core` must wait instead of committing under the lock.
        assert!(core.activity.begin_file_change());
        core.library.as_mut().unwrap().read_metadata_from_files(
            &[first],
            Default::default(),
            Default::default(),
        )?;
        let wait_ready = Instant::now() + Duration::from_secs(10);
        while !core.library.as_ref().unwrap().reread_is_ready() {
            assert!(Instant::now() < wait_ready, "reread worker did not finish");
            let _ = core.tick(HostState::visible_at(Instant::now()));
            std::thread::sleep(Duration::from_millis(5));
        }
        // Still held while catalog writes are locked or while a dialog is open.
        let _ = core.tick(HostState::visible_at(Instant::now()));
        assert!(core.library.as_ref().unwrap().rereading());
        assert!(
            core.library
                .as_mut()
                .unwrap()
                .take_reread_finished()
                .is_none()
        );
        core.activity.finish_file_change();
        assert!(core.activity.begin_dialog());
        let _ = core.tick(HostState::visible_at(Instant::now()));
        assert!(core.library.as_ref().unwrap().rereading());
        assert!(
            core.library
                .as_mut()
                .unwrap()
                .take_reread_finished()
                .is_none()
        );

        // Release activity: headless tick flushes the dirty -0.5 edit without
        // deadlocking. The sidecar's settings can't be worked out for this
        // synthetic RAW, so the photo is left with that edit, and listed.
        core.activity.finish_dialog();
        // The frames that show the read being saved save nothing yet.
        for _ in 0..2 {
            let _ = core.tick(HostState::visible_at(Instant::now()));
            assert!(core.document.edit.save_state().needs_save());
            assert!(core.library.as_ref().unwrap().rereading());
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while core.library.as_ref().unwrap().rereading() {
            assert!(Instant::now() < deadline, "headless reread deadlocked");
            let _ = core.tick(HostState::visible_at(Instant::now()));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            core.library.as_mut().unwrap().take_reread_finished(),
            Some(Vec::new())
        );
        let record = core
            .library
            .as_ref()
            .unwrap()
            .session
            .catalog()
            .edit_record(first)?;
        assert!(record.recipe.as_deref().is_some_and(|r| r.contains("-0.5")));
        let left_out = core.library.as_mut().unwrap().take_reread_left_out().0;
        assert_eq!(left_out.len(), 1, "{left_out:?}");
        assert!(
            left_out[0].starts_with(&format!(
                "{}: its develop settings can't be used",
                raw_path.display()
            )),
            "{left_out:?}"
        );
        assert!(core.library.as_mut().unwrap().take_reread_left_out() == Default::default());
        assert!(
            core.library
                .as_mut()
                .unwrap()
                .take_descriptive_done()
                .is_empty()
        );

        // If flushing a dirty Develop edit fails, headless tick aborts reread
        // cleanly instead of stalling forever.
        core.document.file = None;
        core.document.edit.setup_mut().exposure = 0.25;
        core.document
            .edit
            .save_state_mut()
            .mark_changed_at(Instant::now());
        core.library.as_mut().unwrap().read_metadata_from_files(
            &[first],
            Default::default(),
            Default::default(),
        )?;
        let deadline = Instant::now() + Duration::from_secs(10);
        while core.library.as_ref().unwrap().rereading() {
            assert!(Instant::now() < deadline, "failed-flush reread deadlocked");
            let _ = core.tick(HostState::visible_at(Instant::now()));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            core.library.as_mut().unwrap().take_reread_finished(),
            Some(Vec::new())
        );
        assert!(
            core.messages
                .line()
                .contains("Metadata not read: unsaved changes could not be saved first."),
            "got {:?}",
            core.messages.line()
        );
        assert!(
            !core
                .library
                .as_ref()
                .unwrap()
                .sidecar_pause_gate()
                .is_paused()
        );

        let _ = core.exit_by(Instant::now() + crate::app::work_core::DEADLINE);
        Ok(())
    }

    #[test]
    fn flush_dirty_edit_by_retries_first_time_departed_failure_without_retrying_prior_failure()
    -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let photos = dir.path().join("photos");
        std::fs::create_dir(&photos)?;
        let photos = std::fs::canonicalize(&photos)?;
        let a_path = photos.join("a.ARW");
        let b_path = photos.join("b.ARW");
        let c_path = photos.join("c.ARW");
        std::fs::write(&a_path, b"synthetic raw a")?;
        std::fs::write(&b_path, b"synthetic raw b")?;
        std::fs::write(&c_path, b"synthetic raw c")?;
        let catalog_path = dir.path().join("flush_retry.rawmakase");
        Catalog::create(&catalog_path)?.add_folder(&photos)?;

        let start = Instant::now();
        let (mut core, _wakes) = headless_core(start);
        let opened = CatalogSession::open(&catalog_path.into())?;
        let ready = crate::app::catalog::types::ReadyCatalog::new(opened);
        let lib = core.install_ready_catalog(ready);
        core.replace_library_core(lib);
        let (a, b, c) = {
            let lib = core.library.as_ref().unwrap();
            let a = lib
                .session
                .photos()
                .iter()
                .find(|p| p.path == a_path)
                .unwrap()
                .id;
            let b = lib
                .session
                .photos()
                .iter()
                .find(|p| p.path == b_path)
                .unwrap()
                .id;
            let c = lib
                .session
                .photos()
                .iter()
                .find(|p| p.path == c_path)
                .unwrap()
                .id;
            (a, b, c)
        };

        // Writer: A always fails; B fails on its first call then succeeds.
        let a_calls = Arc::new(AtomicUsize::new(0));
        let b_calls = Arc::new(AtomicUsize::new(0));
        let a_calls_w = a_calls.clone();
        let b_calls_w = b_calls.clone();
        core.autosave = crate::app::develop::autosave::Autosave::with_writer(move |_cat, job| {
            if job.to.photo == a {
                a_calls_w.fetch_add(1, Ordering::SeqCst);
                anyhow::bail!("permanent failure on a");
            }
            if job.to.photo == b {
                let n = b_calls_w.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    anyhow::bail!("transient failure on b");
                }
            }
            Ok(job.to.catalog.clone())
        });

        // 1. Fail A first and let it settle into `failed`.
        core.document.catalog_photo = Some(a);
        core.document.opened_at(a_path);
        core.document.edit.setup_mut().exposure = 0.2;
        core.document.edit.commit(Default::default(), None);
        assert!(core.enqueue_open_save());
        core.document.open(Some(b));
        core.drain_autosave_blocking();
        assert_eq!(a_calls.load(Ordering::SeqCst), 1);
        assert!(core.has_unsaved_autosave_for(a));

        // 2. Enqueue B so B is in flight while A is already retained-failed,
        //    switch document to C, and call `flush_dirty_edit_by`.
        core.document.catalog_photo = Some(b);
        core.document.opened_at(b_path);
        core.document.edit.setup_mut().exposure = 0.5;
        core.document.edit.commit(Default::default(), None);
        assert!(core.enqueue_open_save());
        core.document.open(Some(c));

        let flushed = core.flush_dirty_edit_by(Instant::now() + Duration::from_secs(5));
        // Overall flush returns Failed because A always fails,
        // but A was retried only ONCE (total calls = 2: initial + 1 flush retry),
        // and B's first-time failure during drain WAS retried once and succeeded!
        assert_eq!(flushed, crate::app::work_core::Flushed::Failed);
        assert_eq!(
            a_calls.load(Ordering::SeqCst),
            2,
            "A must not be double-retried"
        );
        assert_eq!(
            b_calls.load(Ordering::SeqCst),
            2,
            "B must be retried once after first failure"
        );
        assert!(core.has_unsaved_autosave_for(a));
        assert!(!core.has_unsaved_autosave_for(b));
        Ok(())
    }

    #[test]
    fn retry_banner_is_retired_when_newer_save_for_same_photo_succeeds() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let photos = dir.path().join("photos");
        std::fs::create_dir(&photos)?;
        let photos = std::fs::canonicalize(&photos)?;
        let a_path = photos.join("a.ARW");
        let b_path = photos.join("b.ARW");
        let c_path = photos.join("c.ARW");
        std::fs::write(&a_path, b"synthetic raw a")?;
        std::fs::write(&b_path, b"synthetic raw b")?;
        std::fs::write(&c_path, b"synthetic raw c")?;
        let catalog_path = dir.path().join("retry_banner.rawmakase");
        Catalog::create(&catalog_path)?.add_folder(&photos)?;

        let start = Instant::now();
        let (mut core, _wakes) = headless_core(start);
        let opened = CatalogSession::open(&catalog_path.into())?;
        let ready = crate::app::catalog::types::ReadyCatalog::new(opened);
        let lib = core.install_ready_catalog(ready);
        core.replace_library_core(lib);
        let (a, b, c) = {
            let lib = core.library.as_ref().unwrap();
            let a = lib
                .session
                .photos()
                .iter()
                .find(|p| p.path == a_path)
                .unwrap()
                .id;
            let b = lib
                .session
                .photos()
                .iter()
                .find(|p| p.path == b_path)
                .unwrap()
                .id;
            let c = lib
                .session
                .photos()
                .iter()
                .find(|p| p.path == c_path)
                .unwrap()
                .id;
            (a, b, c)
        };

        // A fails on its first call, then blocks on `gate` for its retry and
        // succeeds on call 2 and call 3; B always fails.
        let gate = Arc::new((std::sync::Mutex::new(true), std::sync::Condvar::new()));
        let gate_w = gate.clone();
        let a_calls = Arc::new(AtomicUsize::new(0));
        let a_calls_w = a_calls.clone();
        core.autosave = crate::app::develop::autosave::Autosave::with_writer(move |_cat, job| {
            if job.to.photo == b {
                anyhow::bail!("permanent failure on b");
            }
            if job.to.photo == a {
                let n = a_calls_w.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    anyhow::bail!("transient failure on a");
                }
                let (lock, cvar) = &*gate_w;
                let mut open = lock.lock().unwrap();
                while !*open {
                    open = cvar.wait(open).unwrap();
                }
            }
            Ok(job.to.catalog.clone())
        });

        // 1. Fail A and B so both banners are shown and retained.
        core.document.catalog_photo = Some(a);
        core.document.opened_at(a_path.clone());
        core.document.edit.setup_mut().exposure = 0.2;
        core.document.edit.commit(Default::default(), None);
        assert!(core.enqueue_open_save());

        core.document.open(Some(b));
        core.document.opened_at(b_path);
        core.document.edit.setup_mut().exposure = 0.3;
        core.document.edit.commit(Default::default(), None);
        assert!(core.enqueue_open_save());
        core.document.open(Some(c));
        core.drain_autosave_blocking();
        assert!(core.messages.has_entry_with("Edits not saved for a.ARW:"));
        assert!(core.messages.has_entry_with("Edits not saved for b.ARW:"));

        // 2. Close gate and trigger A's background retry so it stays in flight.
        *gate.0.lock().unwrap() = false;
        core.autosave_core_at(Instant::now() + Duration::from_secs(60));
        assert!(core.autosave.busy());

        // 3. While A's retry is in flight, edit A again and queue a newer save
        //    behind the retry, then release the gate and drain both.
        core.document.open(Some(a));
        core.document.opened_at(a_path);
        core.document.edit.setup_mut().exposure = 0.8;
        core.document.edit.commit(Default::default(), None);
        assert!(core.enqueue_open_save());
        core.document.open(Some(c));
        {
            let (lock, cvar) = &*gate;
            *lock.lock().unwrap() = true;
            cvar.notify_all();
        }
        core.drain_autosave_blocking();

        assert_eq!(a_calls.load(Ordering::SeqCst), 3);
        assert!(!core.has_unsaved_autosave_for(a));
        assert!(core.has_unsaved_autosave_for(b));
        assert!(
            !core.messages.has_entry_with("Edits not saved for a.ARW:"),
            "stale banner for fully saved photo A must be retired"
        );
        assert!(core.messages.has_entry_with("Edits not saved for b.ARW:"));
        Ok(())
    }

    #[test]
    fn open_doc_generic_save_banner_is_retired_on_success_while_other_photo_fails()
    -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let photos = dir.path().join("photos");
        std::fs::create_dir(&photos)?;
        let photos = std::fs::canonicalize(&photos)?;
        let a_path = photos.join("a.ARW");
        let b_path = photos.join("b.ARW");
        std::fs::write(&a_path, b"synthetic raw a")?;
        std::fs::write(&b_path, b"synthetic raw b")?;
        let catalog_path = dir.path().join("open_banner.rawmakase");
        Catalog::create(&catalog_path)?.add_folder(&photos)?;

        let start = Instant::now();
        let (mut core, _wakes) = headless_core(start);
        let opened = CatalogSession::open(&catalog_path.into())?;
        let ready = crate::app::catalog::types::ReadyCatalog::new(opened);
        let lib = core.install_ready_catalog(ready);
        core.replace_library_core(lib);
        let (a, b) = {
            let lib = core.library.as_ref().unwrap();
            let a = lib
                .session
                .photos()
                .iter()
                .find(|p| p.path == a_path)
                .unwrap()
                .id;
            let b = lib
                .session
                .photos()
                .iter()
                .find(|p| p.path == b_path)
                .unwrap()
                .id;
            (a, b)
        };

        let a_calls = Arc::new(AtomicUsize::new(0));
        let a_calls_w = a_calls.clone();
        core.autosave = crate::app::develop::autosave::Autosave::with_writer(move |_cat, job| {
            if job.to.photo == b {
                anyhow::bail!("permanent failure on b");
            }
            if job.to.photo == a {
                let n = a_calls_w.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    anyhow::bail!("transient failure on a");
                }
            }
            Ok(job.to.catalog.clone())
        });

        // 1. Leave B failing so its departed Save banner stays retained.
        core.document.catalog_photo = Some(b);
        core.document.opened_at(b_path);
        core.document.edit.setup_mut().exposure = 0.3;
        core.document.edit.commit(Default::default(), None);
        assert!(core.enqueue_open_save());
        core.document.open(Some(a));
        core.drain_autosave_blocking();
        assert!(core.has_unsaved_autosave_for(b));
        assert!(core.messages.has_entry_with("Edits not saved for b.ARW:"));

        // 2. Edit open photo A: first save fails with the generic open-photo banner.
        core.document.opened_at(a_path);
        core.document.edit.setup_mut().exposure = 0.6;
        core.document.edit.commit(Default::default(), None);
        assert!(core.enqueue_open_save());
        core.drain_autosave_blocking();
        assert_eq!(a_calls.load(Ordering::SeqCst), 1);
        assert!(
            core.messages
                .has_entry_with("Edits not saved: transient failure on a")
        );

        // 3. A's next save succeeds: its generic banner must clear while B's stays up.
        assert!(core.enqueue_open_save());
        core.drain_autosave_blocking();
        assert_eq!(a_calls.load(Ordering::SeqCst), 2);
        assert!(!core.document.edit.save_state().needs_save());
        assert!(
            !core.messages.has_entry_with("Edits not saved: "),
            "open photo's own failure banner must clear once it saves"
        );
        assert!(
            core.messages.has_entry_with("Edits not saved for b.ARW:"),
            "departed photo B's failure banner must remain visible"
        );
        Ok(())
    }

    #[test]
    fn protected_open_photo_retains_failed_autosave_across_retry_and_flush() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let photos = dir.path().join("photos");
        std::fs::create_dir(&photos)?;
        let photos = std::fs::canonicalize(&photos)?;
        let a_path = photos.join("a.ARW");
        let b_path = photos.join("b.ARW");
        std::fs::write(&a_path, b"synthetic raw a")?;
        std::fs::write(&b_path, b"synthetic raw b")?;
        let catalog_path = dir.path().join("protected_retry.rawmakase");
        Catalog::create(&catalog_path)?.add_folder(&photos)?;

        let start = Instant::now();
        let (mut core, _wakes) = headless_core(start);
        let opened = CatalogSession::open(&catalog_path.into())?;
        let ready = crate::app::catalog::types::ReadyCatalog::new(opened);
        let lib = core.install_ready_catalog(ready);
        core.replace_library_core(lib);
        let (a, b) = {
            let lib = core.library.as_ref().unwrap();
            let a = lib
                .session
                .photos()
                .iter()
                .find(|p| p.path == a_path)
                .unwrap()
                .id;
            let b = lib
                .session
                .photos()
                .iter()
                .find(|p| p.path == b_path)
                .unwrap()
                .id;
            (a, b)
        };

        core.autosave = crate::app::develop::autosave::Autosave::with_writer(|_cat, _job| {
            anyhow::bail!("persistent failure on a")
        });

        // Fail A as a departed photo so it is retained in `autosave.failed`.
        core.document.catalog_photo = Some(a);
        core.document.opened_at(a_path.clone());
        core.document.edit.setup_mut().exposure = 0.4;
        core.document.edit.commit(Default::default(), None);
        assert!(core.enqueue_open_save());
        core.document.open(Some(b));
        core.drain_autosave_blocking();
        assert!(core.has_unsaved_autosave_for(a));

        // Reopen A as Protected while its failed save stays retained.
        core.document.open(Some(a));
        core.document.opened_at(a_path);
        core.document
            .edit
            .save_state_mut()
            .protect("missing mask raster".into());

        // Close flush must retry A, keep A retained in `autosave.failed`, and
        // return `Flushed::Failed` rather than silently dropping A's edit.
        let flushed = core.flush_dirty_edit_by(Instant::now() + Duration::from_secs(5));
        assert_eq!(flushed, crate::app::work_core::Flushed::Failed);
        assert!(
            core.has_unsaved_autosave_for(a),
            "protected open photo must not drop its retained failed autosave on retry/flush"
        );
        Ok(())
    }

    #[test]
    fn tick_visible_core_keeps_checksums_paused_when_availability_finishes() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let folder = dir.path().join("photos");
        std::fs::create_dir(&folder)?;
        let _ = crate::environment::preview_reads::fixture::dng(&folder);
        let catalog_path = dir.path().join("library.rawmakase");
        crate::catalog::Catalog::create(&catalog_path)?.add_folder(&folder)?;
        let opened = crate::catalog_session::CatalogSession::open(
            &crate::catalog::CatalogLocation::File(catalog_path),
        )?;

        let (mut core, _wakes) = headless_core(Instant::now());
        core.session.checksums_paused = true;
        let ready = crate::app::catalog::types::ReadyCatalog::new(opened);
        let lib = core.install_ready_catalog(ready);
        core.library = Some(lib);

        // Wait until the background availability worker has produced its result,
        // then drive `tick_visible_core`, which polls availability and starts
        // checksums inside `poll_previews()`. Because `checksums_paused` was
        // seeded before `poll_previews()`, nothing may be checksummed.
        let deadline = Instant::now() + Duration::from_secs(5);
        while core.library.as_ref().unwrap().availability.checking() {
            assert!(Instant::now() < deadline, "availability never finished");
            core.tick_visible_core(true, false, false);
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(150));
        core.tick_visible_core(true, false, false);
        assert_eq!(
            core.library.as_ref().unwrap().session.checksum_count(),
            (0, 1),
            "checksums started inside poll_previews() must stay paused when checksums_paused is set"
        );

        core.session.checksums_paused = false;
        let deadline = Instant::now() + Duration::from_secs(10);
        while core.library.as_ref().unwrap().session.reading_checksums() {
            assert!(Instant::now() < deadline, "checksums did not resume");
            core.tick_visible_core(true, false, false);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            core.library.as_ref().unwrap().session.checksum_count(),
            (1, 1)
        );
        Ok(())
    }

    #[test]
    fn occluded_tick_drains_finished_previews_and_resumes_background_readers() -> anyhow::Result<()>
    {
        let dir = tempfile::tempdir()?;
        let folder = dir.path().join("photos");
        std::fs::create_dir(&folder)?;
        let first_dng = crate::environment::preview_reads::fixture::dng(&folder);
        let second_dng = folder.join("second.dng");
        std::fs::copy(&first_dng, &second_dng)?;
        let catalog_path = dir.path().join("library.rawmakase");
        crate::catalog::Catalog::create(&catalog_path)?.add_folder(&folder)?;
        let opened = crate::catalog_session::CatalogSession::open(
            &crate::catalog::CatalogLocation::File(catalog_path),
        )?;

        let (mut core, _wakes) = headless_core(Instant::now());
        let ready = crate::app::catalog::types::ReadyCatalog::new(opened);
        let mut lib = core.install_ready_catalog(ready);
        lib.wait_for_availability_held();

        // Simulate a visible grid frame before occlusion with:
        // 1. a real embedded thumbnail in flight (`pending`),
        // 2. a second visible thumbnail that overflowed `thumb_tx`
        //    (`deferred_thumbs`), and
        // 3. a Develop edited-preview render in flight (`pending_edits`).
        let photo_a = lib.session.photos()[0].clone();
        let photo_b = lib.session.photos()[1].clone();
        lib.cache
            .begin_slot(crate::app::library::textures::PreviewSlot::Grid);
        lib.cache.request_thumbnail_in(
            crate::app::library::textures::PreviewSlot::Grid,
            &photo_a.path,
        );
        // Mark `photo_b` as shown in the Grid slot and deferred without sending
        // it to `thumb_tx`, simulating a full channel before occlusion.
        lib.cache.defer_thumbnail_for_tests(
            crate::app::library::textures::PreviewSlot::Grid,
            photo_b.path.clone(),
        );
        lib.cache
            .commit_slot(crate::app::library::textures::PreviewSlot::Grid, 2);
        lib.cache.render_edited(
            &photo_a,
            crate::app::library::previews::source::EditSource::saved(
                crate::model::recipe::Recipe::default(),
            ),
        );
        assert!(lib.cache.has_pending_thumbnails());
        assert!(lib.cache.has_pending_visible_edits());
        lib.sync_background_pause(false, false);
        assert!(
            lib.availability.is_paused(),
            "pending/deferred visible thumbnails must keep availability paused before occluded ticks"
        );
        lib.start_checksums();
        core.library = Some(lib);

        // Drive ONLY occluded ticks (no visible draw pass). Occluded
        // maintenance must retry the deferred thumbnail, drain all finished
        // previews, clear availability and foreground pause, and let checksums
        // finish both photos.
        let deadline = Instant::now() + Duration::from_secs(10);
        while core.library.as_ref().unwrap().session.reading_checksums() {
            assert!(
                Instant::now() < deadline,
                "occluded tick did not drain pending/deferred previews and resume checksums"
            );
            let _ = core.tick(HostState::occluded(Instant::now()));
            core.library.as_mut().unwrap().poll_checksums();
            std::thread::sleep(Duration::from_millis(5));
        }
        let lib = core.library.as_ref().unwrap();
        assert!(!lib.cache.has_pending_thumbnails());
        assert!(
            lib.cache.thumbs().contains_key(&photo_b.path),
            "occluded tick must retry and complete the deferred thumbnail"
        );
        assert!(!lib.cache.has_pending_visible_edits());
        assert!(
            !lib.availability.is_paused(),
            "occluded tick must clear availability pause once thumbnails drain"
        );
        assert_eq!(lib.session.checksum_count(), (2, 2));
        Ok(())
    }

    #[test]
    fn occluded_tick_syncs_stand_in_renewals_after_preview_invalidation() -> anyhow::Result<()> {
        use crate::app::develop::stand_in::{StandIn, Wanted};
        use crate::app::image_buffer::PackedRgba;

        let dir = tempfile::tempdir()?;
        let folder = dir.path().join("photos");
        std::fs::create_dir(&folder)?;
        let _ = crate::environment::preview_reads::fixture::dng(&folder);
        let catalog_path = dir.path().join("library.rawmakase");
        crate::catalog::Catalog::create(&catalog_path)?.add_folder(&folder)?;
        let opened = crate::catalog_session::CatalogSession::open(
            &crate::catalog::CatalogLocation::File(catalog_path),
        )?;

        let (mut core, _wakes) = headless_core(Instant::now());
        let ready = crate::app::catalog::types::ReadyCatalog::new(opened);
        let mut lib = core.install_ready_catalog(ready);
        lib.wait_for_availability_held();

        let photo = lib.session.photos()[0].clone();
        let wanted = Wanted {
            photo: photo.id,
            path: photo.path.clone(),
            identity: "id".into(),
            monitor: None,
        };
        let image = PackedRgba::from_rgb([2, 2], &[0u8; 12]);
        // Before invalidation, a `path_gen == 0` stand-in is accepted.
        assert!(
            core.stand_ins
                .receive(
                    StandIn::new(Some(1), wanted.clone(), image.clone()),
                    1,
                    Some(photo.id),
                )
                .is_some()
        );
        // Queue an async preview-cache invalidation for `photo.path` (as
        // `note_original` / `Edit In` does when an original is rewritten).
        lib.cache.invalidate_file(photo.path.clone());
        core.library = Some(lib);

        // Drive ONLY occluded ticks. Once the edits worker completes the purge
        // and occluded maintenance drains `take_invalidated_files()`, it must
        // also call `sync_stand_in_renewals()` so pre-rewrite (`path_gen == 0`)
        // stand-ins are immediately rejected without waiting for a visible draw.
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let _ = core.tick(HostState::occluded(Instant::now()));
            let accepted = core
                .stand_ins
                .receive(
                    StandIn::new(Some(1), wanted.clone(), image.clone()),
                    1,
                    Some(photo.id),
                )
                .is_some();
            if !accepted {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "occluded tick did not sync stand-in renewals after preview invalidation"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }
}
