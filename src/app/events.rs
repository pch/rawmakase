//! Accept worker results at a single generation-checked boundary.
use crate::app::Module;
use crate::app::develop::before_after::Side;
use crate::app::shell::messages::Topic;
use crate::app::{
    Editor,
    worker::{self, Event, LoadedHeader, Pane, RenderStage, TaskKind},
};
use crate::export_settings::ExportOptions;
use eframe::egui;

impl Editor {
    pub(in crate::app) fn events(&mut self, ctx: &egui::Context) {
        self.core.poll_autosave_core();
        self.drain_settled_autosaves();
        // A Point Color sample stops as soon as its tab is no longer where the photo is
        // edited (the Library, Before, another tab), whichever way that happened, and a
        // mask's as soon as its dropper is put away.
        if self.core.document.point_color_pick.is_running() && !self.samples_point_color() {
            self.core.document.point_color_pick.invalidate();
        }
        while let Ok(event) = self.core.rx.try_recv() {
            let Some(event) = self.core.handle_core_event(event) else {
                continue;
            };
            match event {
                Event::ProfileDownloaded { id, result } => self.profile_downloaded(id, result),
                Event::HostDialog { id, result } => self.handle_host_dialog(id, result, ctx),
                Event::CatalogFolderDirectory {
                    action,
                    current,
                    directory,
                } => {
                    self.request_file_dialog(
                        crate::app::shell::host::HostRequest::PickFolder {
                            title: Some("Find missing folder on this computer".into()),
                            directory,
                        },
                        crate::app::shell::dialogs::DialogPurpose::CatalogFolder {
                            action,
                            current,
                        },
                    );
                }
                Event::FoldersAdded { result, source } => {
                    let added = result.is_ok();
                    self.core.set_catalog_work(None);
                    let result = result.map(|ready| self.install_ready_catalog_deferred(*ready));
                    self.catalog_arrived_with(result, None, added.then_some(source.as_slice()));
                    if added {
                        let _ = self.save_session();
                    }
                }
                Event::CatalogReady(result) => {
                    self.core.set_catalog_work(None);
                    let result = result.map(|ready| self.install_ready_catalog_deferred(*ready));
                    self.catalog_ready(result);
                }
                Event::FolderSyncScanned(scanned) => self.folder_sync_scanned(*scanned),
                Event::FolderSyncApplied(result) => {
                    self.core.set_catalog_work(None);
                    self.folder_synced(result);
                }
                // The dialog's own DialogClosed follows.
                Event::FileOpPlanned(planned) => self.file_op_planned(*planned),
                // Each read's id is its own: only its reader takes it.
                Event::NamesRead { request, read } => match read {
                    Ok(reads) => {
                        self.names_read(request, Ok(reads.clone()));
                        self.rename_names_read(request, Ok(reads));
                    }
                    Err(why) => {
                        self.names_read(request, Err(why.clone()));
                        self.rename_names_read(request, Err(why));
                    }
                },
                Event::RenameOrdered(catalog, cancel, ordered) => {
                    self.rename_ordered(catalog, cancel, *ordered)
                }
                Event::RenamePlanned(planned) => self.rename_planned(*planned),
                Event::FileOpDone(batch, done) => self.file_op_done(batch, *done),
                Event::ImportVolumes(dialog, drives) => self.import_drives(dialog, drives),
                Event::ImportFound(found) => self.import_found(*found),
                Event::ImportScanned(scanned) => self.import_scanned(*scanned),
                Event::ImportThumbnail(thumbnail) => self.import_thumbnail(*thumbnail),
                Event::ImportPlanned(planned) => self.import_planned(*planned),
                Event::AddImportPlanned(planned) => self.add_import_planned(*planned),
                Event::ImportDone(run, done) => self.import_done(run, *done),
                Event::AddImportDone(run, done) => self.add_import_done(run, *done),
                Event::FileOpsRecovered(catalog, recovered) => {
                    self.file_ops_recovered(catalog, *recovered)
                }
                Event::FileOpResolved(catalog, operation, resolved) => {
                    self.file_op_resolved(catalog, operation, *resolved)
                }
                Event::CatalogExported(result) => self.catalog_exported(*result),
                Event::FolderQuestion(question) => {
                    self.modal = Some(crate::app::Modal::FolderQuestion(*question))
                }

                Event::SystemProbed { generation, system } => {
                    self.system_probed(generation, *system)
                }
                Event::Monitor(p) => {
                    self.core.activity.finish_dialog();
                    self.view.monitor = crate::app::preferences::monitor::MonitorProfile::Custom(p);
                    let _ = self.save_session();
                    self.schedule();
                }
                Event::DecodeCacheFolder(folder) => {
                    self.core.activity.finish_dialog();
                    self.move_decode_cache(Some(folder));
                }
                Event::ExternalEditor(program) => {
                    self.core.activity.finish_dialog();
                    self.add_external_editor(program);
                }
                Event::PresetLoad(p) => {
                    self.core.activity.finish_dialog();
                    self.ensure_aspect_read();
                    let loaded = crate::presets::load_preset(&p).and_then(|preset| {
                        let m =
                            self.core.document.metadata.as_ref().ok_or_else(|| {
                                anyhow::anyhow!("Open a photo to apply a preset to")
                            })?;
                        let left_out = preset.leaves_out_conversion(m);
                        Ok((
                            crate::presets::applied_to(
                                preset,
                                self.core.document.edit.recipe(),
                                m,
                                &self.core.libraries.lensfun,
                            ),
                            left_out,
                        ))
                    });
                    match loaded {
                        Ok((r, left_out)) => {
                            self.replace_edit(r, None);
                            if left_out {
                                self.core.messages.warn(
                                    "Preset applied without its negative conversion: it \
                                     doesn't say which decode of a scan its levels are in, \
                                     so they may not fit this SilverFast linear scan",
                                );
                            }
                        }
                        Err(e) => self.core.messages.fail(e.to_string()),
                    }
                }
                Event::Auto {
                    id,
                    kind,
                    result,
                    holder_in_crop,
                } if id == self.core.document.load_id() => {
                    self.auto_ready(kind, result, holder_in_crop)
                }
                Event::PointColorSample {
                    id,
                    generation,
                    mask,
                    sampled,
                    result,
                } if id == self.core.document.load_id()
                    && self.core.document.point_color_pick.is_running()
                    && self.core.document.point_color_pick.id() == generation =>
                {
                    self.point_color_sample_ready(mask, &sampled, result)
                }
                Event::TargetedSample {
                    id,
                    generation,
                    sampled,
                    result,
                } if id == self.core.document.load_id()
                    && self.core.document.targeted_pick.is_running()
                    && self.core.document.targeted_pick.id() == generation =>
                {
                    self.targeted_sample_ready(&sampled, result)
                }
                Event::InfraredHealed { id, generation }
                    if id == self.core.document.load_id()
                        && self.core.document.infrared_heal.id() == generation =>
                {
                    self.core.document.infrared_heal.finish(generation);
                    self.core.document.infrared_heal_for = None;
                    self.context.request_repaint();
                }
                Event::FilmDustDetected {
                    id,
                    generation,
                    result,
                } => self.film_dust_detected(id, generation, result),
                Event::DepthGenerated {
                    id,
                    generation,
                    result,
                } => self.depth_generated(id, generation, result),
                Event::FilmDustHealed {
                    id,
                    generation,
                    error,
                } if id == self.core.document.load_id()
                    && self.core.document.film_dust_heal.id() == generation =>
                {
                    self.core.document.film_dust_heal.finish(generation);
                    let key = self.core.document.film_dust_heal_for.take();
                    self.core.document.film_dust_heal_failed = match (key, error) {
                        (Some(k), Some(why)) => Some((k, why)),
                        _ => None,
                    };
                    self.context.request_repaint();
                }
                Event::Upright {
                    id,
                    generation,
                    analysed,
                    result,
                } if id == self.core.document.load_id() => {
                    self.upright_ready(generation, &analysed, result)
                }
                Event::CameraLook {
                    id,
                    generation,
                    profile,
                    result,
                } if id == self.core.document.load_id() => {
                    self.camera_look_ready(generation, profile, result)
                }
                Event::CameraThumbnail {
                    id,
                    generation,
                    result,
                } if id == self.core.document.load_id() => {
                    self.camera_thumbnail_ready(generation, result)
                }
                Event::Straighten {
                    id,
                    generation,
                    analysed,
                    result,
                } if id == self.core.document.load_id() => {
                    self.auto_straighten_ready(generation, &analysed, result)
                }
                Event::Selection(done) => self.selection_done(*done),
                Event::MaskPrepared(prepared) => self.mask_prepared(*prepared),
                Event::RetouchPrepared(prepared) => self.retouch_prepared(*prepared),
                Event::AiRemoved(done) => self.ai_remove_done(*done),
                Event::AiDenoise(update) => self.ai_denoise_update(*update),
                Event::AiDenoiseStored(path) => self.ai_result_stored(&path),
                Event::AiUpscale(request_id, update) => self.ai_upscale_update(request_id, *update),
                Event::AiUpscaleStored(path) => self.ai_upscale_result_stored(&path),
                Event::ModelInstalled(result) => {
                    self.core.ai_denoise_model.finished(&result);
                    if matches!(result, Err(crate::model_install::InstallError::Cancelled)) {
                        self.core.messages.note("Model download cancelled");
                    } else {
                        self.model_installed(result);
                    }
                }
                Event::UpscaleModelInstalled(result) => {
                    self.core.ai_upscale_model.finished(&result);
                    if matches!(result, Err(crate::model_install::InstallError::Cancelled)) {
                        self.core
                            .messages
                            .note("AI Upscale model download cancelled");
                    } else {
                        self.upscale_model_installed(result);
                    }
                }
                Event::UpscaleModelRemoved(result) => {
                    self.core.ai_upscale_model.removed();
                    match result {
                        Ok(()) => self.core.messages.done("AI Upscale model removed"),
                        Err(e) => self
                            .core
                            .messages
                            .fail(format!("AI Upscale model not removed: {e}")),
                    }
                }
                Event::Lensfun {
                    generation,
                    job,
                    result,
                } => {
                    if let Some((level, said)) = self.core.lensfun.finished(generation, job, result)
                    {
                        self.core.messages.say(level, said);
                    }
                }
                Event::FaceModelInstalled(result) => {
                    self.core.faces_model.finished(&result);
                    match result {
                        Ok(()) => {
                            // Turned off while they downloaded, nothing starts.
                            let on = self.core.library.as_mut().is_some_and(|l| l.finds_people());
                            if let Some(library) = self.core.library.as_mut().filter(|_| on) {
                                library.resume_finding_people();
                                self.core
                                    .messages
                                    .done("Face models installed: finding people starts")
                            } else {
                                self.core.messages.done("Face models installed")
                            }
                        }
                        Err(crate::model_install::InstallError::Cancelled) => {
                            self.core.messages.note("Face model download cancelled")
                        }
                        Err(e) => self
                            .core
                            .messages
                            .fail(format!("Face models not installed: {e}")),
                    }
                }
                Event::ModelRemoved(result) => {
                    self.core.ai_denoise_model.removed();
                    match result {
                        Ok(()) => self.core.messages.done("AI Denoise model removed"),
                        Err(e) => self.core.messages.fail(format!("Model not removed: {e}")),
                    }
                }
                Event::FilmDustModelInstalled(result) => {
                    self.core.film_dust_model.finished(&result);
                    match result {
                        Ok(()) => {
                            self.core.messages.done("AI Film Dust model installed");
                            // Only for the photo that asked for the model, once its
                            // full-resolution image is ready.
                            self.maybe_start_pending_film_dust_detection();
                        }
                        Err(crate::model_install::InstallError::Cancelled) => {
                            self.core.document.film_dust_detect_after_install = None;
                            self.core
                                .messages
                                .note("AI Film Dust model download cancelled");
                        }
                        Err(e) => {
                            self.core.document.film_dust_detect_after_install = None;
                            self.core
                                .messages
                                .fail(format!("AI Film Dust model download failed: {e}"));
                        }
                    }
                }
                Event::FilmDustModelRemoved(result) => {
                    self.core.film_dust_model.removed();
                    match result {
                        Ok(()) => self.core.messages.done("AI Film Dust model removed"),
                        Err(e) => self
                            .core
                            .messages
                            .fail(format!("AI Film Dust model not removed: {e}")),
                    }
                }
                Event::DepthModelInstalled(result) => {
                    self.core.depth_model.finished(&result);
                    match result {
                        Ok(()) => {
                            self.core.messages.done("Depth model installed");
                            self.maybe_start_pending_depth_generation();
                        }
                        Err(crate::model_install::InstallError::Cancelled) => {
                            self.cancel_depth_request();
                            self.core.messages.note("Depth model download cancelled");
                        }
                        Err(e) => {
                            self.core
                                .messages
                                .fail(format!("Depth model download failed: {e}"));
                        }
                    }
                }
                Event::DepthModelRemoved(result) => {
                    self.core.depth_model.removed();
                    match result {
                        Ok(()) => self.core.messages.done("Depth model removed"),
                        Err(e) => self
                            .core
                            .messages
                            .fail(format!("Depth model not removed: {e}")),
                    }
                }
                Event::XmpLibrary { scan, library } => self.presets_scanned(scan, library),
                Event::PresetScanFailed { scan, error } => self.preset_scan_failed(scan, error),
                Event::Profiles {
                    id,
                    profiles,
                    errors,
                    groups,
                    imported,
                } if id == self.core.document.load_id() => {
                    let before = self.core.document.edit.recipe().clone();
                    self.core.document.profiles = profiles;
                    self.core.document.profile_errors = errors;
                    self.core.document.profile_groups = groups;
                    self.refresh_photo_defaults();
                    self.refresh_preset_support();
                    if let Some(text) = self.core.document.pending_lightroom.take() {
                        self.apply_lightroom_edits(&text);
                    }
                    if imported {
                        let current = self.unchanged_current_photo(&before);
                        self.refresh_library_defaults_preserving(current);
                    }
                }
                // Profiles imported for a photo no longer open: none keeps its preview.
                Event::Profiles { imported: true, .. } => self.refresh_library_defaults(),
                Event::Import(kind, paths) => {
                    self.core.activity.finish_dialog();
                    self.import(kind, paths, ctx);
                }
                Event::OnboardingScanned { generation, found } => {
                    self.onboarding_scanned(generation, *found)
                }
                Event::Imported(summary) => self.imported(*summary, ctx),
                Event::ProfilesManaged(done) => self.profiles_managed(*done),
                Event::RawDefaultProfiles(listed) => self.raw_default_profiles_ready(*listed),
                Event::Synced(result) => self.synced(*result),
                Event::PresetsExported(result) => {
                    self.core.activity.finish_dialog();
                    match result {
                        Ok(done) => self.core.messages.done(done),
                        Err(e) => self.core.messages.fail(e),
                    }
                }
                Event::PresetSave(p) => {
                    self.core.activity.finish_dialog();
                    let m = self.core.document.metadata.clone().unwrap_or_default();
                    match crate::presets::save_preset(&p, self.core.document.edit.recipe(), &m) {
                        Ok(()) => self.core.messages.done("Preset saved"),
                        Err(e) => self.core.messages.fail(e.to_string()),
                    }
                }
                Event::Header(header) if header.id == self.core.document.load_id() => {
                    self.header_ready(*header)
                }
                Event::StandIn(stand_in) => self.stand_in_ready(ctx, *stand_in),
                Event::Embedded { id, image: im } if id == self.core.document.load_id() => {
                    // The stored preview, which shows the edit, stays until the
                    // first render.
                    if self.preview.stand_in.is_some() {
                        continue;
                    }
                    // The camera JPEG is uncropped and unedited; when the Library
                    // already has the edited thumbnail, keep showing that until
                    // the first render instead of flashing the original.
                    let edited = self
                        .core
                        .document
                        .catalog_photo
                        .zip(self.core.library.as_ref())
                        .is_some_and(|(id, l)| l.has_edited_thumbnail(id));
                    if edited {
                        continue;
                    }
                    let k = (360. / im.width().max(im.height()) as f32).min(1.);
                    let navigator = image::imageops::thumbnail(
                        &im,
                        ((im.width() as f32 * k) as u32).max(1),
                        ((im.height() as f32 * k) as u32).max(1),
                    );
                    self.set_pixels(
                        ctx,
                        false,
                        [im.width(), im.height()],
                        im.as_raw(),
                        Some(navigator),
                        None,
                    );
                    self.preview.embedded = true;
                    self.preview.mode = crate::app::develop::state::TextureMode::Whole;
                    // Placed by the photo's crop once that is known: the whole frame
                    // until then, or the camera's own crop when the JPEG is of that
                    // (`viewport::embedded_frame`).
                    self.preview.crop = Some([0., 0., 1., 1.]);
                    self.preview.straighten = None;
                    self.preview.status = "Camera preview • developing RAW…".into();
                }
                Event::Ready {
                    id,
                    full,
                    file,
                    status,
                } if id == self.core.document.load_id() => {
                    self.preview.refining_full =
                        full.fast && !self.core.document.opened_from_copy();
                    self.core.document.set_image(full);
                    self.core.document.image_file = file;
                    if self
                        .open_rollback
                        .as_ref()
                        .is_some_and(|rb| rb.load_id == id)
                    {
                        self.open_rollback = None;
                    }
                    if self.pending_step.as_ref().is_some_and(|s| s.load_id == id) {
                        self.pending_step = None;
                    }
                    self.core.document.finish_load(id);
                    // An Upright mode chosen before the photo decoded still needs analysing.
                    self.ensure_analysis();
                    // A dust detection or depth estimation requested alongside
                    // model download or half-size RAW load may have waited for
                    // this full-resolution decode.
                    self.maybe_start_pending_film_dust_detection();
                    self.maybe_start_pending_depth_generation();
                    if !self.core.document.edit.save_state().is_protected() {
                        // A raw default that could not be used stays explained.
                        let text: String = match self.defaults_note() {
                            Some(note) => format!("{status} · {note}"),
                            None => status,
                        };
                        self.core.messages.note(text);
                    }
                    self.schedule();
                }
                Event::Reference { ticket, outcome } => self.reference_ready(ticket, outcome),
                Event::Rendered {
                    id,
                    pane: Pane::Before,
                    preview,
                    stage,
                    ..
                } if id == self.preview.before.task.id() => {
                    self.side_rendered(Side::Before, ctx, preview, stage, id);
                }
                Event::Rendered {
                    id,
                    pane: Pane::Reference,
                    preview,
                    stage,
                    ..
                } if id == self.preview.reference.task.id() => {
                    self.side_rendered(Side::Reference, ctx, preview, stage, id);
                }
                Event::Rendered {
                    id,
                    pane: Pane::Magnifier,
                    preview,
                    stage,
                    ..
                } if id == self.preview.magnifier.task.id() => {
                    self.magnifier_rendered(Pane::Magnifier, ctx, preview, stage, id);
                }
                Event::Rendered {
                    id,
                    pane: Pane::BeforeMagnifier,
                    preview,
                    stage,
                    ..
                } if id == self.preview.before_magnifier.task.id() => {
                    self.magnifier_rendered(Pane::BeforeMagnifier, ctx, preview, stage, id);
                }
                Event::Rendered {
                    id,
                    pane: Pane::After,
                    preview,
                    histogram,
                    thumbnail,
                    samples,
                    scope,
                    stage,
                    status,
                    filter_notices,
                } => {
                    let Some(request) = self.preview.request(id) else {
                        continue;
                    };
                    self.preview.showing(id);
                    if id == self.preview.task.id() {
                        self.core.filter_notices = filter_notices;
                    }
                    if let Some(recipe) = &request.recipe {
                        self.view.masking.render_shown(recipe);
                    }
                    let region = matches!(
                        request.mode,
                        crate::app::develop::state::TextureMode::Region(_)
                    );
                    // A region's own histogram would describe only what is
                    // visible; the whole photo's follows as `Histogram`, with its
                    // vectorscope frame. A slider's Alt view is not the photo
                    // and leaves the edit's other measurements alone.
                    if !region && request.measures {
                        self.preview.histogram = *histogram;
                    }
                    if !region
                        && !request.alt_view
                        && (stage != worker::RenderStage::Draft
                            || scope.is_some()
                            || !self.view.vectorscope.shown)
                    {
                        let (sdr_rendition, ai) = self.preview.sdr_rendition_for(id);
                        self.keep_scope_frame(request.recipe.as_ref(), sdr_rendition, ai, scope);
                    }
                    let orientation = request
                        .recipe
                        .as_ref()
                        .map(crate::app::develop::state::Orientation::of);
                    let straighten = request.recipe.as_ref().map(|r| r.straighten);
                    match preview {
                        worker::PreviewSurface::CpuRgb8 {
                            image,
                            display_rgb,
                            navigator,
                        } => self.set_pixels(
                            ctx,
                            region,
                            [image.width, image.height],
                            &display_rgb,
                            navigator,
                            orientation,
                        ),
                        worker::PreviewSurface::GpuLease {
                            sdr,
                            navigator,
                            hdr,
                        } => self.set_presented_lease(region, sdr, navigator, hdr, orientation),
                        worker::PreviewSurface::ReadbackRgba8 {
                            width,
                            height,
                            rgba,
                        } => self.set_rgba_pixels(ctx, region, [width, height], &rgba, orientation),
                    }
                    // Zoomed in, only regions render: a whole frame of an Alt view under
                    // the photo's first region would show wherever panning uncovers it.
                    self.preview.failed = false;
                    self.preview.shown_threshold_hdr = request.threshold_hdr;
                    if !region {
                        self.preview.texture_alt_view = request.alt_view;
                        self.preview.texture_clipping = request.clipping;
                    } else {
                        self.preview.region_alt_view = request.alt_view;
                        self.preview.region_clipping = request.clipping;
                        if !request.alt_view && self.preview.texture_alt_view {
                            self.preview.texture = None;
                            self.preview.texture_alt_view = false;
                            self.preview.texture_clipping = crate::rendered::ClipOverlay::NONE;
                        }
                    }
                    // Pixels asked for by a hover or loupe that has since ended are
                    // not kept.
                    if !request.alt_view {
                        self.preview.keep_samples(region, samples);
                        self.preview.samples_recipe = request.recipe;
                    }
                    self.preview.mode = request.mode;
                    self.preview.region_frame = request.frame;
                    if region {
                        self.preview.region_straighten = straighten;
                    } else {
                        self.preview.crop = Some(request.crop);
                        self.preview.straighten = straighten;
                    }
                    if stage != RenderStage::Draft {
                        if request.full_size {
                            self.start_neighbour_prefetch();
                        }
                        self.preview.task.finish(id);
                        // The thumbnail is cached under the current edit and the exact
                        // filter plan that rendered it: an earlier render an edit or
                        // extension reload overtook is not stored as the current edit's.
                        if id == self.preview.task.id() {
                            let captured = self
                                .preview
                                .submitted_filters
                                .as_ref()
                                .filter(|(rid, _, _)| *rid == id)
                                .map(|(_, fgen, f)| (*fgen, f.clone()));
                            let filters_current = !self.core.document.edit.recipe().has_filters()
                                || captured.as_ref().is_none_or(|(fgen, _)| {
                                    *fgen == self.core.extensions.filters.generation()
                                });
                            if filters_current {
                                let rendered_filters = captured.map(|(_, f)| f);
                                match thumbnail {
                                    Some(small) => {
                                        self.refresh_library_thumbnail(
                                            ctx,
                                            small,
                                            request.ai,
                                            rendered_filters,
                                        );
                                    }
                                    None => {
                                        self.ask_library_thumbnail();
                                        if self.preview.deferred_library_thumbnail {
                                            if self.preview.thumbnail_requested == Some(id) {
                                                if self.shows_library_edit() {
                                                    self.handoff_deferred_library_thumbnail();
                                                }
                                                self.preview.deferred_library_thumbnail = false;
                                            } else {
                                                self.flush_deferred_library_thumbnail();
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    self.preview.status = status;
                    self.core.messages.settle(Topic::Render);
                }
                Event::Histogram {
                    id,
                    histogram,
                    scope,
                } => {
                    if let Some(request) = self.preview.request(id) {
                        if request.measures {
                            self.preview.histogram = *histogram;
                        }
                        if !request.alt_view {
                            let (sdr_rendition, ai) = self.preview.sdr_rendition_for(id);
                            self.keep_scope_frame(
                                request.recipe.as_ref(),
                                sdr_rendition,
                                ai,
                                scope,
                            );
                        }
                    }
                }
                Event::LoadRefused { id, refusal } if id == self.core.document.load_id() => {
                    self.load_refused(id, refusal);
                }
                Event::Failed {
                    id,
                    task: TaskKind::Load,
                    error,
                } if id == self.core.document.load_id() => {
                    if self
                        .open_rollback
                        .as_ref()
                        .is_some_and(|rb| rb.load_id == id)
                    {
                        self.open_rollback = None;
                    }
                    if self.pending_step.as_ref().is_some_and(|s| s.load_id == id) {
                        self.pending_step = None;
                    }
                    self.core.document.failed = Some(error.clone());
                    self.core.messages.fail_on(Topic::Load, error);
                    self.preview.refining_full = false;
                    self.core.document.film_dust_detect_after_install = None;
                    self.cancel_depth_request();
                    self.core.document.finish_load(id);
                    // No render is coming to take over from the stored preview,
                    // or from the camera's: the photo shows it couldn't be opened.
                    self.preview.stand_in = None;
                    if self.preview.embedded {
                        self.preview.texture = None;
                        self.preview.navigator = None;
                        self.preview.embedded = false;
                        self.preview.status.clear();
                    }
                }
                Event::Failed {
                    id,
                    task: TaskKind::Render(Pane::After),
                    error,
                } if id == self.preview.task.id() => {
                    self.core.messages.fail_on(Topic::Render, error);
                    self.preview.failed = true;
                    // The photo's render that was to replace a slider's Alt view
                    // failed: the view's frames go rather than stay as the photo.
                    if !self.preview.pending.alt_view {
                        self.preview.forget_alt_view_frames();
                    }
                    // The render's work is over, as when it is shown.
                    if self.preview.pending.full_size {
                        self.start_neighbour_prefetch();
                    }
                    self.preview.task.finish(id);
                    self.preview.stand_in = None;
                    if self.preview.deferred_library_thumbnail
                        && self.preview.thumbnail_requested == Some(id)
                    {
                        self.handoff_deferred_library_thumbnail();
                    }
                }
                Event::Failed {
                    id,
                    task: TaskKind::Render(Pane::Before),
                    error,
                } if id == self.preview.before.task.id() => {
                    self.side_failed(Side::Before, id, &error);
                }
                Event::Failed {
                    id,
                    task: TaskKind::Render(Pane::Reference),
                    error,
                } if id == self.preview.reference.task.id() => {
                    self.side_failed(Side::Reference, id, &error);
                }
                Event::Failed {
                    id,
                    task: TaskKind::Render(Pane::Magnifier),
                    error,
                } if id == self.preview.magnifier.task.id() => {
                    self.core.messages.warn(format!("Magnifier: {error}"));
                    self.preview.magnifier.task.finish(id);
                }
                Event::Failed {
                    id,
                    task: TaskKind::Render(Pane::BeforeMagnifier),
                    error,
                } if id == self.preview.before_magnifier.task.id() => {
                    self.core.messages.warn(format!("Magnifier: {error}"));
                    self.preview.before_magnifier.task.finish(id);
                }
                Event::Extensions(done) => self.extension_done(*done),
                Event::MergeHdr(done) => self.merge_hdr_done(*done),
                Event::MergePano(done) => self.merge_pano_done(*done),
                Event::EditIn(added) => self.edit_added(*added),
                Event::EditInLooked(looked) => self.sent_looked(*looked),
                Event::EditInChanged(paths) => self.sent_changed(paths),
                Event::EditInUnwatched(paths) => self.sent_unwatched(paths),
                Event::EditInLaunched(launched) => self.editor_launched(*launched),
                Event::PhotoExported {
                    ticket,
                    index,
                    outcome,
                } => self.photo_exported(ticket, index, &outcome),
                Event::BatchExported { ticket, outcomes } => self.batch_exported(ticket, outcomes),
                _ => {}
            }
        }
        // Sync extension filter changes (install, enable/disable, dev reload, GPU disable)
        // to Library previews and Develop renders even when `Recipe` is unchanged.
        if let Some(library) = &mut self.core.library {
            library.sync_extension_filters();
        }
        let filters_gen = self.core.extensions.filters.generation();
        if filters_gen != self.core.filters_render_gen {
            self.core.filters_render_gen = filters_gen;
            if self.core.document.full().is_some()
                && (self.core.document.edit.recipe().has_filters()
                    || self.effective_recipe().has_filters())
            {
                self.schedule();
            }
        }
    }
    /// Builds a `LibraryCore` on the UI thread from a catalog opened on a worker.
    #[cfg(test)]
    pub(in crate::app) fn install_ready_catalog(
        &self,
        ready: crate::app::catalog::types::ReadyCatalog,
    ) -> Box<crate::app::library::LibraryCore> {
        self.core.install_ready_catalog(ready)
    }
    /// Builds a `LibraryCore` on the UI thread from a catalog opened on a
    /// worker, deferring the initial availability scan until
    /// [`Self::catalog_arrived_with`] restores the session source or newly
    /// added folders.
    pub(in crate::app) fn install_ready_catalog_deferred(
        &self,
        ready: crate::app::catalog::types::ReadyCatalog,
    ) -> Box<crate::app::library::LibraryCore> {
        self.core.install_ready_catalog_deferred(ready)
    }
    /// A catalog arrived (opened, or read again after adding or relinking a folder), or
    /// failed to.
    pub(in crate::app) fn catalog_ready(
        &mut self,
        result: Result<Box<crate::app::library::LibraryCore>, String>,
    ) {
        self.catalog_arrived_with(result, None, None);
    }
    /// The catalog read again after a synchronization, `follow` naming the photo open in
    /// Develop and where its file was found moved: it stays open where the catalog still
    /// lists it there (see [`crate::app::catalog::keeps_open_photo`]).
    pub(in crate::app) fn catalog_arrived(
        &mut self,
        result: Result<Box<crate::app::library::LibraryCore>, String>,
        follow: Option<crate::app::catalog::Follow>,
    ) {
        self.catalog_arrived_with(result, follow, None);
    }
    fn catalog_arrived_with(
        &mut self,
        result: Result<Box<crate::app::library::LibraryCore>, String>,
        follow: Option<crate::app::catalog::Follow>,
        added_folders: Option<&[String]>,
    ) {
        self.core.activity.finish_dialog();
        self.save_computer_name();
        // Folder locations may have changed with it.
        self.preferences_catalog_changed();
        match result {
            Ok(mut l)
                if crate::app::catalog::keeps_open_photo(
                    follow.as_ref(),
                    self.core.document.catalog_photo,
                    self.core.library.as_ref().is_some_and(|old| {
                        old.session.catalog().location() == l.session.catalog().location()
                    }),
                    |id| l.photo(id).map(|p| p.path.clone()),
                ) =>
            {
                // After a synchronization the open photo stays open, its
                // edit, History and pending save kept; where its file was
                // found moved, the document follows it.
                let (_, path) = follow.expect("kept");
                if let Some(path) = path {
                    self.core.document.relink(path);
                }
                self.onboarding.catalog_error = None;
                self.core.messages.absorb(&mut l.messages);
                l.set_defaults(self.preview_defaults());
                let selected = self.core.document.catalog_photo;
                if self
                    .core
                    .library
                    .as_ref()
                    .is_some_and(|old| old.sidecar_manual_running())
                {
                    self.core
                        .messages
                        .warn("Save Metadata to Files was interrupted");
                }
                if let Some(old) = &self.core.library {
                    l.carry_missing_check(old);
                }
                self.deferred_left_photos.retain(|(cat, id), _| {
                    cat == l.session.catalog().location() && l.photo(*id).is_some()
                });
                self.core.library = Some(l);
                self.core.reconcile_autosave_with_catalog(true);
                let layout = self.core.session.layout().clone();
                if let (Some(mut library), Some(id)) = (self.library_host(), selected) {
                    library.apply_layout(&layout);
                    library.select(Some(id));
                }
                if let Some(library) = &mut self.core.library {
                    library.start_initial_availability();
                }
                // A same-catalog sync may have moved or relinked the reference
                // photo; refresh it so any in-flight check on its old path is
                // superseded by the new path.
                self.load_reference();
                let _ = self.save_session();
            }
            Ok(mut l) => {
                self.onboarding.catalog_error = None;
                // The photo being left is Previous, as when moving between photos.
                if let Some(settings) = self.current_settings() {
                    self.core.previous_settings = Some(settings);
                }
                self.close_document();
                self.selection.clear_catalog();
                self.ai_remove.clear_document();
                if !l.messages.line().is_empty() {
                    self.core.messages.absorb(&mut l.messages);
                } else if l.session.photos().is_empty() {
                    self.core
                        .messages
                        .note("Catalog ready. Add a folder of photos to begin.");
                } else {
                    self.core.messages.note("Catalog ready. Offline photos remain in the library; locate their folders to develop them.");
                }
                // Commands never cross catalogs; reloading this one (after
                // adding or relinking a folder) keeps them.
                let reloaded = self.core.library.as_ref().is_some_and(|old| {
                    old.session.catalog().location() == l.session.catalog().location()
                });
                if !reloaded {
                    let until = std::time::Instant::now() + crate::app::work_core::DEADLINE;
                    while self.core.autosave.busy() && self.core.wait_autosave_until(until) {}
                    self.drain_settled_autosaves();
                    self.deferred_left_photos.clear();
                    self.deferred_reference = false;
                    // A folder chosen for removal belongs to the catalog left.
                    if matches!(self.modal, Some(crate::app::Modal::RemoveFolder(_))) {
                        self.modal = None;
                    }
                    self.core.undo_log.clear();
                    // Photo ids belong to their catalog, and so does the reference.
                    self.clear_reference();
                } else {
                    self.deferred_left_photos.retain(|(cat, id), _| {
                        cat == l.session.catalog().location() && l.photo(*id).is_some()
                    });
                }
                l.set_defaults(self.preview_defaults());
                // A catalog opened (not read again) may have file
                // operations a crash left unfinished.
                if !reloaded {
                    self.recover_files_later(l.session.catalog().location().clone());
                }
                if self
                    .core
                    .library
                    .as_ref()
                    .is_some_and(|old| old.sidecar_manual_running())
                {
                    self.core
                        .messages
                        .warn("Save Metadata to Files was interrupted");
                }
                if reloaded && let Some(old) = &self.core.library {
                    l.carry_missing_check(old);
                }
                if !reloaded {
                    self.file_ops.cancel_importing();
                }
                self.core.library = Some(l);
                self.core.reconcile_autosave_with_catalog(reloaded);
                self.core.module = Module::Library;
                // On launch, return to the folder, photo and module of last time.
                let restore = self.waiting.take_restore();
                let layout = self.core.session.layout().clone();
                if let Some(mut library) = self.library_host() {
                    if let Some(restore) = &restore {
                        library.restore_source(&restore.place.source, restore.place.photo);
                    }
                    // The Library as it was shown, on launch and when this
                    // catalog is loaded again (a folder added or relinked);
                    // another catalog starts with every photo shown.
                    if restore.is_some() || reloaded {
                        library.apply_layout(&layout);
                    }
                    if let Some(source) = added_folders {
                        library.show_added_folders(source);
                    }
                    if restore.as_ref().is_some_and(|r| r.clear_selection) {
                        library.select(None);
                    }
                }
                // Develop reopens on its photo, even one the filters now hide.
                if let Some(restore) = restore
                    && restore.place.module == crate::app::library::Module::Develop
                    && let Some(id) = restore
                        .place
                        .photo
                        .or_else(|| self.core.library.as_ref()?.selected())
                {
                    self.develop_catalog_photo(id);
                }
                self.open_pending_photo();
                // Start the initial availability check only after the restored
                // source, newly added folders, and any immediate Develop load
                // are in place so priority directories match what is shown and
                // remote scans start paused behind an active Develop load.
                if let Some(library) = &mut self.core.library {
                    library.start_initial_availability();
                }
                let _ = self.save_session();
            }
            Err(e) => {
                self.waiting.failed();
                self.onboarding.catalog_error = Some(e.clone());
                self.core
                    .messages
                    .fail(format!("Catalog operation failed: {e}"));
            }
        }
    }

    fn load_refused(&mut self, id: u64, refusal: crate::app::library::Refusal) {
        let photo_id = self.core.document.catalog_photo;
        let filename = photo_id
            .and_then(|pid| self.core.library.as_ref()?.photo(pid))
            .map(|p| p.filename.clone());
        if let (Some(pid), Some(library)) = (photo_id, &mut self.core.library)
            && let Some(photo) = library.photo(pid).cloned()
        {
            match &refusal {
                crate::app::library::Refusal::Unsupported { .. } => {
                    library.record_refusal(&photo, true, Some(refusal.clone()));
                }
                crate::app::library::Refusal::Copy(_) if !library.is_available(&photo.path) => {
                    library.record_refusal(&photo, false, Some(refusal.clone()));
                }
                _ => {}
            }
        }
        let (mut filename, mut refusal) = (filename, refusal);
        if self.pending_step.as_ref().is_some_and(|s| s.load_id == id) {
            let mut step = self.pending_step.take().unwrap();
            // If the user already left Develop (e.g. pressed G for Library)
            // while the step was in flight, do not yank them back to Develop.
            if self.core.module == Module::Develop {
                if step.first_refusal.is_none() {
                    step.first_refusal =
                        Some((filename.clone().unwrap_or_default(), refusal.clone()));
                }
                let next_candidate = self.core.library.as_mut().and_then(|library| {
                    let mut at = library.navigate(step.current, step.direction)?;
                    loop {
                        if at == step.current
                            || step.origin == crate::app::RollbackTarget::DevelopPhoto(at)
                        {
                            return None;
                        }
                        let photo = library.photo(at)?.clone();
                        if library.cached_develop_refusal(&photo).is_none() {
                            return Some(at);
                        }
                        match library.navigate(at, step.direction) {
                            Some(next) if next != at => at = next,
                            _ => return None,
                        }
                    }
                });
                let shift = self.shift_kept(step.shift.take());
                if let Some(next) = next_candidate {
                    let before_load = self.core.document.load_id();
                    self.develop_catalog_photo(next);
                    let moved = match shift.clone() {
                        Some(s) if self.core.document.catalog_photo == Some(next) => {
                            self.shift_to(s.anchor, s.before, next)
                        }
                        other => other,
                    };
                    if self.core.document.load_id() != before_load
                        && self.core.document.catalog_photo == Some(next)
                        && self.core.document.loading()
                    {
                        self.open_rollback = None;
                        self.pending_step = Some(crate::app::PendingStep {
                            origin: step.origin,
                            direction: step.direction,
                            current: next,
                            load_id: self.core.document.load_id(),
                            first_refusal: step.first_refusal,
                            shift: moved,
                        });
                        return;
                    }
                }
                // No editable photos follow in this direction: restore the
                // origin (Library or previous Develop photo) and report the
                // first refused photo's reason.
                match step.origin {
                    crate::app::RollbackTarget::Library => {
                        self.close_document();
                        self.core.module = Module::Library;
                        self.shift_back(shift);
                        if let Some((first_name, first_refusal)) = step.first_refusal {
                            let message = if first_name.is_empty() {
                                first_refusal.detail()
                            } else {
                                format!("{first_name} can't be opened: {}", first_refusal.detail())
                            };
                            self.core.messages.warn(message);
                        }
                        return;
                    }
                    crate::app::RollbackTarget::DevelopPhoto(origin_id) => {
                        let before_load = self.core.document.load_id();
                        self.develop_catalog_photo(origin_id);
                        if self.core.document.catalog_photo == Some(origin_id) {
                            self.shift_back(shift);
                        }
                        self.open_rollback = None;
                        if self.core.document.load_id() != before_load {
                            if let Some((first_name, first_refusal)) = step.first_refusal {
                                let message = if first_name.is_empty() {
                                    first_refusal.detail()
                                } else {
                                    format!(
                                        "{first_name} can't be opened: {}",
                                        first_refusal.detail()
                                    )
                                };
                                self.core.messages.warn(message);
                            }
                            return;
                        }
                        // Reopening `origin_id` did not start a new load (e.g., busy
                        // activity, failed flush, or origin removed): fall through so
                        // `document.finish_load(id)` clears the loading state.
                        if let Some((first_name, first_refusal)) = step.first_refusal {
                            filename = (!first_name.is_empty()).then_some(first_name);
                            refusal = first_refusal;
                        }
                    }
                }
            } else if self.core.module == Module::Library {
                // G pressed while the step's photo loaded: its range goes too.
                let shift = self.shift_kept(step.shift.take());
                self.close_document();
                self.shift_back(shift);
                return;
            }
        }
        if self
            .open_rollback
            .as_ref()
            .is_some_and(|rb| rb.load_id == id)
        {
            let rollback = self.open_rollback.take().unwrap();
            match rollback.target {
                crate::app::RollbackTarget::Library => {
                    self.close_document();
                    self.core.module = Module::Library;
                    let message = match filename {
                        Some(name) => format!("{name} can't be opened: {}", refusal.detail()),
                        None => refusal.detail(),
                    };
                    self.core.messages.warn(message);
                    return;
                }
                crate::app::RollbackTarget::DevelopPhoto(prev) => {
                    if self.core.module == Module::Library {
                        self.close_document();
                        return;
                    }
                    let before_load = self.core.document.load_id();
                    self.develop_catalog_photo(prev);
                    self.open_rollback = None;
                    if self.core.document.load_id() != before_load {
                        let message = match filename {
                            Some(name) => format!("{name} can't be opened: {}", refusal.detail()),
                            None => refusal.detail(),
                        };
                        self.core.messages.warn(message);
                        return;
                    }
                }
            }
        }
        let detail = refusal.detail();
        self.core.document.failed = Some(detail.clone());
        match filename {
            Some(name) => self
                .core
                .messages
                .warn(format!("{name} can't be opened: {detail}")),
            None => self.core.messages.fail_on(Topic::Load, detail),
        }
        self.preview.refining_full = false;
        self.core.document.film_dust_detect_after_install = None;
        self.cancel_depth_request();
        self.core.document.finish_load(id);
        self.preview.stand_in = None;
        if self.preview.embedded {
            self.preview.texture = None;
            self.preview.navigator = None;
            self.preview.embedded = false;
            self.preview.status.clear();
        }
    }

    fn header_ready(&mut self, header: LoadedHeader) {
        self.core.poll_autosave_core();
        self.drain_settled_autosaves();
        self.open_rollback = None;
        self.pending_step = None;
        let LoadedHeader {
            path: p,
            from,
            file,
            metadata: m,
            recipe: mut r,
            export: ex,
            status,
            ..
        } = header;
        // Opened from its original, the Library learns which file it is now: a
        // copy built from another file goes out of date, a file counted offline
        // is re-checked back online, and the refusal cache learns it is editable.
        if from.editable_preview().is_none()
            && let (Some(l), Some(photo)) =
                (&mut self.core.library, self.core.document.catalog_photo)
        {
            if let Some(now) = &file {
                l.note_original(photo, now);
            }
            if !l.is_available(&p) {
                l.found(&p);
            }
            if let Some(entry) = l.photo(photo).cloned() {
                l.record_refusal(&entry, true, None);
            }
        }
        self.core.document.file = file;
        self.core.document.from = from;
        self.core.document.metadata = Some(m);
        self.core.settle_open_save_banners();
        self.core.messages.note(status);
        self.core.document.export = ex;
        // If this photo still has a queued, in-flight or failed-retained
        // background autosave for the same file, restore that unsaved edit
        // instead of reading stale rows from the catalog. If the unsaved save
        // was for a different file now replaced on disk, discard it (abandoning
        // any in-flight job) with a warning so the edit is never silently
        // dropped and cannot permanently block flush or close.
        let mut pending_reopen = None;
        if let Some(photo) = self.core.document.catalog_photo
            && let Some((job, failed)) = self.core.unsaved_autosave_for(photo)
            && let Some(identity) = self.core.document.file.as_ref()
        {
            if identity.same_photo(&job.to.source) {
                pending_reopen = Some((photo, job, failed));
            } else {
                self.core.discard_autosave_for(photo);
                let name = job
                    .to
                    .raw
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| job.to.raw.display().to_string());
                self.core.messages.warn(format!(
                    "{name} changed on disk; its unsaved edit was not saved"
                ));
            }
        }
        // A pending save replaces the stored edit, not Lightroom's history or
        // orientation. Read those for both openings from the same catalog.
        let stored = self
            .core
            .library
            .as_ref()
            .zip(self.core.document.catalog_photo)
            .map(|(l, photo)| {
                let catalog = l.session.catalog();
                let record = catalog.edit_record(photo);
                self.core.document.lightroom_orientation =
                    record.as_ref().ok().and_then(|r| r.orientation);
                self.core.document.lightroom_history =
                    catalog.lightroom_history(photo).unwrap_or_default();
                self.core.document.snapshots.list = catalog.snapshots(photo).unwrap_or_default();
                (catalog, photo, record)
            });
        if let Some((photo, pending_job, failed_error)) = pending_reopen {
            let stored_history = if let Some((catalog, ..)) = stored
                && matches!(
                    pending_job.edit.history_update(),
                    crate::catalog::HistoryUpdate::Keep
                ) {
                catalog.load_history(photo)
            } else {
                crate::edit_session::StoredHistory::None
            };
            self.core.document.origin = crate::app::develop::state::EditOrigin::Saved;
            self.core.document.export = pending_job.export.clone();
            self.core.document.lightroom_notice = self
                .core
                .document
                .edit
                .open_unsaved(&pending_job.edit, stored_history, failed_error.clone())
                .unwrap_or_default();
            if let Some(error) = failed_error
                && !self.core.document.edit.save_state().is_protected()
            {
                self.core.discard_autosave_for(photo);
                self.core
                    .messages
                    .fail_on(Topic::Save, format!("Edits not saved: {error}"));
            }
            self.preview.opened_orientation = Some(crate::app::develop::state::Orientation::of(
                self.core.document.edit.recipe(),
            ));
            self.preview.library_thumbnail = Some(self.core.document.edit.recipe().clone());
            self.core.document.path = Some(p);
            self.save_session_deferred();
            return;
        }
        use crate::edit_session::{Opening, Stored};
        let opening = if let Some((catalog, photo, record)) = stored {
            // Reuse the identity the loader read off the UI thread.
            let start = record.and_then(|r| match self.core.document.file.as_ref() {
                Some(identity) => {
                    crate::edits::Start::capture_for(&r, identity, self.core.raw_defaults().clone())
                }
                None => crate::edits::Start::capture(
                    &r,
                    self.core.document.original(&p),
                    self.core.raw_defaults().clone(),
                ),
            });
            match start {
                Ok(crate::edits::Start::Saved(saved)) => {
                    self.core.document.origin = crate::app::develop::state::EditOrigin::Saved;
                    self.core.document.export = saved.export;
                    Opening {
                        recipe: saved.recipe,
                        stored: Stored::Edit(catalog.load_history(photo)),
                    }
                }
                Ok(start) => {
                    // No RAWmakase edit yet: start from the Lightroom edit, as
                    // Lightroom shows it, once camera profiles are known. Without
                    // one, the raw defaults the photo opened with stay.
                    if let Some(m) = &self.core.document.metadata {
                        crate::edits::orient(&mut r, m, self.core.document.lightroom_orientation);
                    }
                    self.core.document.pending_lightroom = match start {
                        crate::edits::Start::Lightroom(text, _) => Some(text),
                        _ => None,
                    };
                    if self.core.document.pending_lightroom.is_some() {
                        self.core.document.origin =
                            crate::app::develop::state::EditOrigin::Lightroom;
                    }
                    self.core.document.export = ExportOptions::default();
                    Opening {
                        recipe: r,
                        stored: Stored::Nothing,
                    }
                }
                Err(e) => {
                    // Unreadable is not unedited: it must not follow the defaults.
                    self.core.document.origin = crate::app::develop::state::EditOrigin::Saved;
                    Opening {
                        recipe: r,
                        stored: Stored::Unreadable(format!("{e:#}")),
                    }
                }
            }
        } else {
            Opening {
                recipe: r,
                stored: Stored::Nothing,
            }
        };
        self.core.document.lightroom_notice =
            self.core.document.edit.open(opening).unwrap_or_default();
        // The Library thumbnail the minimap stands in with was made from this edit.
        self.preview.opened_orientation = Some(crate::app::develop::state::Orientation::of(
            self.core.document.edit.recipe(),
        ));
        self.preview.library_thumbnail = Some(self.core.document.edit.recipe().clone());
        self.core.document.path = Some(p);
        self.save_session_deferred();
    }
}
impl Editor {
    /// Whether the viewport shows the catalog photo's edit as the library would.
    pub(in crate::app) fn shows_library_edit(&self) -> bool {
        self.shows_library_edit_but_for_crop()
            && !self.view.is(crate::app::develop::state::Tool::Crop)
    }
    /// [`Self::shows_library_edit`] but for the Crop tool, which shows the photo
    /// uncropped and so never renders its thumbnail.
    fn shows_library_edit_but_for_crop(&self) -> bool {
        self.core.library.is_some()
            && self.core.document.catalog_photo.is_some()
            && self.core.document.path.is_some()
            && !self.view.zoom.on
            && !self.view.compare.shows_before()
            && self.core.presets.preview.is_none()
            && !self.preview.peek.is_peeking()
    }
    /// After a finished whole-photo render of the current edit, shows it as
    /// the photo's Library and filmstrip thumbnail. A render made with a partial
    /// AI Denoise result is not the photo's thumbnail: the final result's render
    /// will be.
    fn refresh_library_thumbnail(
        &mut self,
        ctx: &egui::Context,
        small: image::RgbImage,
        ai: crate::app::develop::state::RenderedAi,
        rendered_filters: Option<std::sync::Arc<crate::develop::filters::ResolvedFilters>>,
    ) {
        use crate::app::develop::state::RenderedAi;
        use crate::app::library::PreviewAi;
        if self.preview.mode != crate::app::develop::state::TextureMode::Whole
            || !self.shows_library_edit()
        {
            return;
        }
        let rendered_edit = self.core.document.edit.recipe().as_rendered();
        let shows = match ai {
            _ if !(rendered_edit.ai_denoise.renders() || rendered_edit.ai_upscale.renders()) => {
                PreviewAi::Off
            }
            RenderedAi::None => PreviewAi::Plain,
            RenderedAi::Complete => PreviewAi::Finished,
            RenderedAi::Partial => return,
        };
        let (Some(library), Some(id)) = (&mut self.core.library, self.core.document.catalog_photo)
        else {
            return;
        };
        let rendered = self.core.document.image_file.as_ref().map(|file| {
            match self.core.document.from.editable_preview() {
                Some(copy) => crate::app::library::RenderedFrom::Copy(&copy.file, file),
                None => crate::app::library::RenderedFrom::Original(file),
            }
        });
        library.update_edited_with_filters(
            id,
            rendered,
            shows,
            small,
            self.core.document.edit.recipe(),
            rendered_filters,
        );
        if let Some(mut host) = self.library_host() {
            host.sync_textures(ctx);
        }
        self.preview.library_thumbnail = Some(self.core.document.edit.recipe().clone());
        self.preview.deferred_library_thumbnail = false;
    }
    /// After a finished whole-photo render with the Crop tool open, asks the
    /// Library to render the edit as the photo's thumbnail when it changed
    /// since the thumbnail was made, so a turn or a new crop shows in the
    /// filmstrip and the grid at once, and still does when Develop is left
    /// with the tool open (#1330).
    fn ask_library_thumbnail(&mut self) {
        if self.preview.mode != crate::app::develop::state::TextureMode::Whole
            || !self.view.is(crate::app::develop::state::Tool::Crop)
            || self.core.library.is_none()
            || self.core.document.catalog_photo.is_none()
            || self.core.document.path.is_none()
            || self.view.compare.shows_before()
            || self.core.presets.preview.is_some()
            || self.preview.peek.is_peeking()
            || self.preview.library_thumbnail.as_ref() == Some(self.core.document.edit.recipe())
        {
            return;
        }
        let (Some(library), Some(id)) = (&mut self.core.library, self.core.document.catalog_photo)
        else {
            return;
        };
        library.render_edited(id, self.core.document.edit.recipe());
        self.preview.library_thumbnail = Some(self.core.document.edit.recipe().clone());
        self.preview.deferred_library_thumbnail = false;
    }
}

#[cfg(test)]
#[path = "events_editor_tests.rs"]
mod editor_tests;
