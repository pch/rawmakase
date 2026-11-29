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
        if let Some(library) = self.library.as_mut() {
            library.poll_sidecar_writer();
            self.messages.absorb(&mut library.messages);
        }
        remaining
    }

    /// Shared ungated maintenance run by both [`Self::tick_ungated_core`] and
    /// frontend tick loops: releases freed allocator memory once CPU work goes
    /// quiet and updates editable-preview build pacing.
    pub fn tick_ungated_maintenance(&mut self, now: Instant, extra_slow_previews: bool) {
        if let Some(after) = self.poll_freed(now) {
            self.schedule_after(after);
        }
        let pace = self.core_preview_pace(extra_slow_previews);
        self.editable_builds.set_pace(pace);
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
        let busy = self.session.checksums_paused
            || extra_pauses_checksums
            || self.core_work_pauses_checksums();
        let pace = self.core_preview_pace(extra_slow_previews);
        let stack_bursts = stack_bursts_allowed
            && self.module == Module::Library
            && !self.activity.is_busy()
            && !self.close.is_confirming_work();
        if let Some(library) = self.library.as_mut() {
            library.session.pause_checksums(busy);
            library.set_preview_pace(pace);
            library.poll_previews();
            if stack_bursts {
                library.make_import_stacks();
            }
            self.messages.absorb(&mut library.messages);
        }
        if !self.activity.is_busy() && self.library.as_ref().is_some_and(|l| l.reread_is_ready()) {
            // Flush any dirty Develop edit or wait for any in-flight autosave
            // before committing Read Metadata from Files so Undo snapshots the
            // latest edit and autosave cannot race the catalog write.
            let until = Instant::now() + Duration::from_millis(50);
            let flushed = self.flush_dirty_edit_by(until);
            if self.autosave.busy()
                && let Some(completion) = self.autosave.wait_until(until)
            {
                self.background_saved_core(completion);
            }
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
            faces_model: ModelInstaller::faces(
                std::env::temp_dir()
                    .join("rawmakase-headless-models")
                    .join("faces"),
            ),
            onnx_runtime: Default::default(),
            ai_loupe,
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

    /// Headless `AppCore::tick` flushes a dirty Develop edit before committing
    /// Read Metadata from Files (never deadlocking against deferred autosave),
    /// respects `holds_catalog_writes()`, and aborts cleanly if flushing fails.
    #[test]
    fn headless_tick_flushes_dirty_edit_before_committing_reread_and_respects_write_lock()
    -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let photos = dir.path().join("photos");
        std::fs::create_dir(&photos)?;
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
        core.library
            .as_mut()
            .unwrap()
            .read_metadata_from_files(&[first])?;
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

        // Release activity: headless tick flushes the dirty -0.5 edit and
        // commits the sidecar's +1.00 develop edit without deadlocking.
        core.activity.finish_dialog();
        let deadline = Instant::now() + Duration::from_secs(10);
        while core.library.as_ref().unwrap().rereading() {
            assert!(Instant::now() < deadline, "headless reread deadlocked");
            let _ = core.tick(HostState::visible_at(Instant::now()));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            core.library.as_mut().unwrap().take_reread_finished(),
            Some(vec![first])
        );
        assert!(
            core.library
                .as_ref()
                .unwrap()
                .session
                .catalog()
                .edit_record(first)?
                .lightroom()
                .is_some_and(|x| x.contains(r#"crs:Exposure2012="+1.00""#))
        );
        // The flushed -0.5 edit was captured in `edits_before` of the undo command.
        let done = core.library.as_mut().unwrap().take_descriptive_done();
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].edits_before.len(), 1);
        assert!(
            done[0].edits_before[0]
                .recipe
                .as_deref()
                .is_some_and(|r| r.contains("-0.5"))
        );

        // If flushing a dirty Develop edit fails, headless tick aborts reread
        // cleanly instead of stalling forever.
        core.document.file = None;
        core.document.edit.setup_mut().exposure = 0.25;
        core.document
            .edit
            .save_state_mut()
            .mark_changed_at(Instant::now());
        core.library
            .as_mut()
            .unwrap()
            .read_metadata_from_files(&[first])?;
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
}
