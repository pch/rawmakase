use crate::app::Editor;
use crate::app::Module;
use crate::app::develop::state::Tool;
use crate::app::develop::workflow::Flushed;
use crate::app::merge_hdr::MERGE_HDR;
use crate::app::merge_pano::MERGE_PANO;
use crate::app::shell::commands::registry::bindings;
use crate::app::shell::dialogs::{CatalogDialog, FolderAction};
use crate::app::shell::frame_keys::FrameKeys;
use crate::app::shell::lights::Lights;
use crate::app::shell::panels::WorkspacePanel;
use crate::app::ui::design::{self, Tone, inset, radius, size, space, text};
use crate::app::ui::theme;
use crate::app::ui::widgets::{TOP_BAR_SEGMENTS, segment_bar};
use crate::app::work::{AUTO_SYNC, FILE_CHANGE, FOLDER_CHANGE, OUTPUT, SENDING, SIDECAR_SAVE};
use crate::catalog::PhotoId;
use eframe::egui::{self, Color32, Pos2, Rect, Vec2};
use std::time::Instant;

impl Editor {
    /// Flushes any active Library text field being typed (and pending Develop
    /// edits when Develop sidecars are enabled) and saves catalog metadata of
    /// `ids` (masters only) to their XMP sidecars.
    pub(in crate::app) fn save_metadata_to_files(&mut self, ids: Vec<PhotoId>) {
        let write_develop = self
            .core
            .library
            .as_ref()
            .is_some_and(|l| l.session.sidecar_settings().write_develop);
        let open_needs_flush = self.core.document.catalog_photo.is_some_and(|open| {
            ids.contains(&open)
                && (self.core.document.edit.save_state().needs_save()
                    || self.core.has_unsaved_autosave_for(open))
        });
        let departed_needs_flush = ids.iter().any(|&id| {
            self.core.document.catalog_photo != Some(id) && self.core.has_unsaved_autosave_for(id)
        });
        let auto_sync_needs_flush = self.auto_sync_coming().any(|id| ids.contains(&id));
        let flushed = if !write_develop {
            true
        } else if departed_needs_flush {
            self.flush()
        } else if open_needs_flush {
            self.flush_open_only()
                && (!self.core.document.catalog_photo.is_some_and(|open| {
                    ids.contains(&open) && self.core.has_unsaved_autosave_for(open)
                }) || self.flush())
        } else if auto_sync_needs_flush {
            self.settle_auto_sync()
        } else {
            true
        };
        if !flushed {
            if self.core.activity.holds_catalog_writes() {
                self.core
                    .messages
                    .note("Finish the running operation before saving metadata to files");
            }
            return;
        }
        let Some(mut library) = self.library_host() else {
            return;
        };
        if let Err(e) = library.commit_drafts() {
            self.core
                .messages
                .fail(format!("Metadata not saved: {e:#}"));
            return;
        }
        library.save_metadata_to_files(&ids);
        self.take_library_messages();
    }

    /// Top-bar progress and Stop button while a manual Save Metadata to Files
    /// batch is running.
    fn sidecar_write_progress(&mut self, ui: &mut egui::Ui) {
        let Some((true, done, total)) = self
            .core
            .library
            .as_ref()
            .and_then(|l| l.sidecar_progress())
        else {
            return;
        };
        if total == 0 {
            return;
        }
        let palette = theme::palette(ui.ctx());
        ui.label(
            egui::RichText::new(format!("Saving metadata to files ({done} / {total})"))
                .size(text::LABEL)
                .color(palette.tone(Tone::SOFT)),
        );
        ui.add_space(space::S);
        if ui
            .small_button("Stop")
            .on_hover_text("Stop after the file under way")
            .clicked()
            && let Some(library) = &mut self.core.library
        {
            library.cancel_sidecar_save();
        }
        ui.add_space(space::M);
    }

    /// Whether any workspace modal other than the folder-sync review is open.
    pub(in crate::app) fn other_workspace_modal(&self) -> bool {
        self.preferences.open
            || self.export_modal()
            || self.modal.is_some()
            || self.view.shortcuts
            || self.report_issue.is_open()
            || self.curve_save_open()
            || self.lut_import_open()
            || self.profile_manager_open()
            || self.file_ops.dialog_open()
            || self.auto_stack_open()
            || self.capture_time_open()
            || self.keyword_dialog_open()
            || self.smart_editor_open()
            || self.collection_dialog_open()
            || self.merge_hdr.dialog_open()
            || self.merge_pano.dialog_open()
            || self.edit_in.asking.is_some()
            || self.core.close.is_asking_to_quit()
    }

    pub(in crate::app) fn workspace_modal(&self) -> bool {
        self.other_workspace_modal() || self.folder_sync.is_reviewing()
    }
    /// Carries out what the Library asked for this frame, in the order it asked
    /// (`library::outbox`). A request that opens a window (Remove Copy, Remove Folder,
    /// Read Metadata, a file operation) while another is open, or one opened earlier
    /// this frame, is refused with a message rather than replacing it.
    pub(in crate::app) fn library_requests(&mut self, ctx: &egui::Context) {
        use crate::app::library::CopyAction;
        use crate::app::library::{FileRequest, PreviewsRequest, outbox::Request};
        while let Some(request) = self.core.library.as_mut().and_then(|l| l.next_request()) {
            self.take_library_messages();
            // Each of these opens a window: a confirmation, a folder to choose, a
            // name to type.
            let dialog = matches!(
                request,
                Request::Copy(CopyAction::Remove(_))
                    | Request::Removal(_)
                    | Request::Read(_)
                    | Request::MergeHdr(_)
                    | Request::MergePano(_)
                    | Request::ExportPhotos(..)
                    | Request::ConfigureEditors
                    | Request::File(_)
            );
            if dialog && self.workspace_modal() {
                self.core
                    .messages
                    .warn("Finish what the open window asks first, then try again.");
                continue;
            }
            match request {
                Request::Copy(action) => self.virtual_copy(action),
                Request::Previews(PreviewsRequest::Build(ids, kind)) => {
                    self.build_previews_from_menu(&ids, kind)
                }
                Request::Previews(PreviewsRequest::Discard(ids, kinds)) => {
                    self.discard_previews(&ids, &kinds)
                }
                Request::Previews(PreviewsRequest::BuildEditable(ids)) => {
                    self.build_editable_previews_from_menu(&ids)
                }
                Request::Previews(PreviewsRequest::DiscardEditable(ids)) => {
                    self.discard_editable_previews(&ids)
                }
                Request::Sync(scope, name) => self.start_folder_sync(scope, name),
                Request::Find(photo) => self.choose_file_on_disk(photo, ctx),
                Request::Removal(removal) => {
                    self.modal = Some(crate::app::Modal::RemoveFolder(removal))
                }
                Request::Export(request) => self.export_as_catalog(request),
                Request::SaveMetadata(ids) => self.save_metadata_to_files(ids),
                Request::Read(ids) => self.modal = Some(crate::app::Modal::ReadMetadata(ids)),
                Request::ExportPhotos(ids, previous) => self.export_photos(ids, previous),
                Request::MergeHdr(ids) => self.open_merge_hdr(ids),
                Request::MergePano(ids) => self.open_merge_pano(ids),
                Request::EditIn(ids, which) => self.edit_in(ids, which),
                Request::ConfigureEditors => {
                    self.open_preferences(crate::app::preferences::Tab::ExternalEditing)
                }
                Request::File(FileRequest::Remove(ids)) => self.request_photo_removal(ids),
                Request::File(FileRequest::Delete(ids)) => self.request_photo_delete(ids, false),
                Request::File(FileRequest::Trash(ids)) => self.request_photo_trash(ids),
                Request::File(FileRequest::DeleteRejected) => self.request_rejected_delete(),
                Request::File(FileRequest::Rename(ids)) => self.request_rename(ids),
                Request::File(FileRequest::ChooseParent { root, from }) => {
                    self.choose_parent_for(root, from)
                }
                Request::File(FileRequest::MoveFolder {
                    root,
                    from,
                    to_root,
                    to,
                }) => self.request_folder_move(root, from, to_root, to),
                Request::File(FileRequest::ChooseParents { folders }) => {
                    self.choose_parents_for(folders)
                }
                Request::File(FileRequest::MoveFolders {
                    folders,
                    to_root,
                    to,
                }) => self.request_folders_move(folders, to_root, to),
                Request::File(FileRequest::MoveBeside {
                    folders,
                    dir,
                    drive,
                }) => self.request_folders_beside(folders, dir, drive),
                Request::File(FileRequest::RenameFolder { root, logical }) => {
                    self.rename_folder(root, logical)
                }
                Request::File(FileRequest::TrashFolder { root, logical }) => {
                    self.request_folder_trash(root, logical)
                }
                Request::File(FileRequest::Move {
                    photos,
                    root,
                    to,
                    name,
                }) => self.request_photo_move(photos, root, to, name),
                Request::File(FileRequest::ChooseFolder(ids)) => self.choose_folder_for(ids),
                Request::File(FileRequest::NewFolder {
                    root,
                    parent,
                    name,
                    photos,
                    inside,
                }) => self.name_new_folder(root, parent, name, photos, inside),
            }
        }
        self.take_library_messages();
    }
    /// Whether the People view shows over the Library, hiding the photos the
    /// selection holds: what acts on them (keys, the menu bar's items) does
    /// nothing there.
    pub(in crate::app) fn people_hides_photos(&self) -> bool {
        self.core.module == Module::Library
            && self.core.library.as_ref().is_some_and(|l| l.people_open())
    }
    /// Whether the Library's Auto-Stack by Capture Time window is open.
    pub(in crate::app) fn auto_stack_open(&self) -> bool {
        self.library_host_ref().is_some_and(|l| l.auto_stack_open())
    }
    /// Whether the Library's Edit Capture Time window is open.
    pub(in crate::app) fn capture_time_open(&self) -> bool {
        self.library_host_ref()
            .is_some_and(|l| l.capture_time_open())
    }
    /// Whether a window of the Library's keywords is open: a keyword set's
    /// or a keyword's.
    pub(in crate::app) fn keyword_dialog_open(&self) -> bool {
        self.library_host_ref()
            .is_some_and(|l| l.keyword_set_dialog_open() || l.keyword_list_dialog_open())
    }
    /// Whether Create or Edit Smart Collection is open.
    pub(in crate::app) fn smart_editor_open(&self) -> bool {
        self.library_host_ref()
            .is_some_and(|l| l.smart_editor_open())
    }
    /// Whether a Collections window (Create Collection…, Rename…, Delete) is open.
    pub(in crate::app) fn collection_dialog_open(&self) -> bool {
        self.library_host_ref()
            .is_some_and(|l| l.collection_dialog_open())
    }

    /// The open Develop tool with keys of its own.
    pub(in crate::app) fn key_tool(&self) -> Option<crate::app::shell::keymap::Tool> {
        use crate::app::shell::keymap::Tool as KeyTool;
        if self.core.module != Module::Develop {
            return None;
        }
        match self.view.tool() {
            Tool::Crop => Some(KeyTool::Crop),
            // The same keys: brush size, Delete, pins and Visualize Spots.
            Tool::Remove | Tool::AiRetouch => Some(KeyTool::Remove),
            Tool::RedEye => Some(KeyTool::RedEye),
            Tool::Mask => Some(KeyTool::Mask),
            Tool::Guided => Some(KeyTool::Guided),
            _ => None,
        }
    }
    /// The contexts whose bindings can take a key now: everywhere, the module
    /// and the Library's view or Develop's tool, the zoom keys' and the
    /// reference card's; and the states of the window some bindings don't run
    /// in ([`crate::app::shell::keymap::Guards`]).
    pub(in crate::app) fn live_keys(&self, ctx: &egui::Context) -> crate::app::shell::keymap::Live {
        use crate::app::shell::keymap::{Context, Guards};
        let popup = egui::Popup::is_any_open(ctx);
        let mut now = Guards::NONE;
        for (on, guard) in [
            (ctx.text_edit_focused(), Guards::TYPING),
            (popup, Guards::POPUP),
            (ctx.memory(|m| m.focused().is_some()), Guards::FOCUS),
            (self.core.activity.is_busy(), Guards::BUSY),
            (self.workspace_modal(), Guards::MODAL),
        ] {
            if on {
                now = now.with(guard);
            }
        }
        let mut live = vec![Context::Everywhere];
        if self.view.shortcuts {
            live.push(Context::ShortcutSheet);
        }
        match self.core.module {
            Module::Library => {
                live.push(Context::Library);
                if self.core.library.as_ref().is_some_and(|l| l.people_open()) {
                    live.push(Context::People);
                }
                // The People view takes no photo keys: the grid behind it is hidden.
                if let Some(library) = self.core.library.as_ref().filter(|l| !l.people_open()) {
                    live.push(if library.survey_open() {
                        Context::Survey
                    } else if library.compare_open() {
                        Context::Compare
                    } else if library.loupe_open() {
                        Context::Loupe
                    } else {
                        Context::Grid
                    });
                    // The Loupe's zoom keys wait for a menu to close.
                    if library.loupe_open() && !popup {
                        live.push(Context::LoupeZoom);
                    }
                    // So do the magnifier's, in every view of photos.
                    if !popup {
                        live.push(Context::PhotoViews);
                    }
                }
            }
            Module::Develop => {
                live.extend([Context::Develop, Context::LoupeZoom, Context::PhotoViews]);
                // As `slider_keys` takes keys: not behind a dialog, while typing
                // or while the photo is not ready.
                if self.view.slider_keys.on && self.basic_keys_ready(ctx) {
                    live.push(Context::SliderKeys);
                }
                live.extend(self.key_tool().map(Context::Tool));
            }
        }
        crate::app::shell::keymap::Live::new(live).during(now)
    }
    /// The frame's keys, told first which contexts are active: a step's
    /// commands can change the module, the view or the tool for the next.
    pub(in crate::app) fn keys<'c>(&self, ctx: &'c egui::Context) -> FrameKeys<'c> {
        let keys = FrameKeys::of(ctx);
        keys.set_live(self.live_keys(ctx));
        keys
    }

    pub(in crate::app) fn metadata_shortcuts(&mut self, ctx: &egui::Context) {
        self.keys(ctx);
        // The People view hides the photos a rating, flag or label would go to.
        let people = self.people_hides_photos();
        if self.core.activity.is_busy() {
            return;
        }
        // Its own keys instead: choosing faces, confirming and taking them back.
        if people {
            if let Some(mut library) = self.library_host() {
                library.selection_keys(ctx);
            }
            self.take_library_messages();
            return;
        }
        // With a brush tool open, [ and ] size the brush instead of rating the
        // photo; with the Crop tool open, X swaps the crop's orientation
        // instead of rejecting, and Shift+X does neither. Only a press the
        // tool's own keys have, Shift aside: Reject on F9 still rejects.
        let brushing = self.core.module == Module::Develop && self.tool_has_size();
        let cropping = self.core.module == Module::Develop && self.view.is(Tool::Crop);
        let tool = self.key_tool();
        let tools_key = |press: &crate::app::shell::keymap::Press| {
            let keys = FrameKeys::of(ctx);
            tool.is_some_and(|tool| {
                bindings::ALL
                    .iter()
                    .filter(|b| b.context == crate::app::shell::keymap::Context::Tool(tool))
                    .any(|b| keys.has_chord(press, b, crate::app::shell::keymap::Mods::SHIFT))
            })
        };
        let auto_advance = self.core.session.auto_advance;
        let shortcut = crate::app::library::photo_metadata::shortcut(ctx)
            .filter(|(e, _, press)| {
                use crate::app::library::photo_metadata::Edit;
                let suppressed = (brushing && matches!(e, Edit::RatingDelta(_)))
                    || (cropping && matches!(e, Edit::Flag(-1)));
                !(suppressed && tools_key(press))
            })
            // Photo > Auto Advance: every key moves on, as Shift does.
            .map(|(edit, shift, index)| (edit, shift || auto_advance, index));
        // A spot resize still being grouped is logged before the rating it precedes.
        if shortcut.is_some() {
            self.finish_wheel_gesture();
        }
        if let Some((edit, advance, press)) = shortcut
            && self.core.library.is_some()
        {
            // The press is the edit's alone: German Shift+7 types `/`, which
            // would also deselect in the grid, or pick the next spot source.
            FrameKeys::of(ctx).remove_press(&press);
            if let Err(error) = self.command_metadata(edit, None, advance) {
                self.core
                    .messages
                    .fail(format!("Metadata could not be saved: {}", error.message));
            }
        }
        // The frame's other keys still move and select.
        if self.core.module == Module::Library
            && let Some(mut library) = self.library_host()
        {
            library.selection_keys(ctx);
        }
        self.take_library_messages();
    }
    /// How fast the Library renders edited previews and builds editable
    /// previews: at full pace only with the Library in front and nothing else
    /// rendering, neither an export, a preview build, Develop's load, an
    /// output a command started, nor AI Denoise. An editable build itself
    /// doesn't count.
    pub(in crate::app) fn preview_pace(&self) -> crate::app::library::Pace {
        self.core.core_preview_pace(self.ui_work_slows_previews())
    }
    /// Active monotonic clock reading: `host.now` while inside [`Self::tick`],
    /// or `Instant::now()` when called directly outside a tick.
    pub(in crate::app) fn now(&self) -> std::time::Instant {
        self.core.now()
    }
    /// Ask the host to schedule the next display frame (never spin synchronously).
    pub(in crate::app) fn schedule_frame(&mut self) {
        self.core.schedule_frame();
    }
    /// Ask the host to wake no later than `at`.
    pub(in crate::app) fn schedule_at(&mut self, at: std::time::Instant) {
        self.core.schedule_at(at);
    }
    /// Two-tier host tick: advances background work, polls and timers and
    /// drains accumulated frame/timer wake requests into a
    /// [`crate::app::shell::host::TickSchedule`].
    ///
    /// Host contract:
    /// - Call `tick` after any batch of `&mut Editor` calls, whenever a worker
    ///   invokes [`crate::app::shell::host::Wake`], and when the previously
    ///   returned [`crate::app::shell::host::TickSchedule::next_deadline`] elapses.
    /// - `TickSchedule { immediate: true, .. }` means "schedule the next
    ///   display frame" — never spin synchronously.
    ///
    /// Ungated work runs even when `!host.visible` (occluded/minimized).
    /// Visible-only background polls run only when `host.visible` is `true`,
    /// preserving the after-Develop-frame order of `add_merged` / `add_stitched`
    /// / `add_edits`. View-driven work (per-consumer preview demand passes,
    /// `smart_editor_window`, `updates.receipt.acknowledge()`, `folder_sync`
    /// review modal opening, `library.sync_textures`, and `library.poll_people`,
    /// which saves the faces found only while the window is drawn, as before the
    /// tick) stays in the view.
    pub(in crate::app) fn tick(
        &mut self,
        host: crate::app::shell::host::HostState,
    ) -> crate::app::shell::host::TickSchedule {
        let ctx = self.context.clone();
        self.tick_with_ctx(host, &ctx)
    }
    fn tick_with_ctx(
        &mut self,
        host: crate::app::shell::host::HostState,
        ctx: &egui::Context,
    ) -> crate::app::shell::host::TickSchedule {
        let prev_now = self.core.begin_tick(host);
        self.tick_ungated(host, ctx);
        if host.visible {
            self.tick_visible_before_frame();
            self.tick_visible_after_frame();
        }
        self.core.end_tick(prev_now, host.now)
    }
    /// Ungated tier: runs even when the window is occluded or minimized.
    fn tick_ungated(&mut self, host: crate::app::shell::host::HostState, ctx: &egui::Context) {
        self.control_commands_at(host.now, ctx);
        self.extensions_frame_at(host.now);
        self.events(ctx);
        // Behind other windows too: it holds the foreground until it is told
        // that the import copies.
        self.poll_import();
        self.finish_pending_treatment();
        self.end_aiming_off_mask();
        self.end_command_input_when_stale();
        self.tick_gestures(host);
        // A batch finished or steps waiting, while the window is not drawn too.
        self.sync_undo();
        self.run_auto_sync();
        self.mark_edits_coming();
        self.save_when_due_at(host.now);
        // Files an external editor may save, followed in front or behind.
        self.watch_sent_at(host.now, ctx);
        // Once work has gone quiet, what it freed goes back to the system;
        // also update editable-preview build pacing whether or not the window
        // is drawn.
        self.core
            .tick_ungated_maintenance(host.now, self.ui_work_slows_previews());
        let heavy_work = self.work_pauses_checksums();
        let user_checksums_paused = self.core.session.checksums_paused;
        if let Some(library) = &mut self.core.library {
            library.sync_background_pause(heavy_work, user_checksums_paused);
        }
        self.drain_settled_autosaves();
        self.reconcile_view();
    }
    /// Keeps `PreviewBuilds`'s display long edge in sync with the current
    /// monitor so `StandardPreviewSize::Auto` matches the display's physical
    /// pixels.
    fn update_display_standard_size(&mut self, ctx: &egui::Context) {
        if self
            .ui_scale
            .zoom_changed(ctx.zoom_factor(), ctx.cumulative_frame_nr())
        {
            ctx.request_repaint();
            return;
        }
        let ppp = ctx.pixels_per_point();
        let long_edge = (ppp.is_finite() && ppp > 0.)
            .then(|| ctx.input(|i| i.viewport().monitor_size))
            .flatten()
            .filter(|size| size.x.is_finite() && size.y.is_finite())
            .map(|size| (size.x.max(size.y) * ppp).round() as u32)
            .filter(|&edge| edge > 0);
        self.core.preview_builds.set_display_long_edge(long_edge);
    }

    /// `host.visible`-gated polls that run before the Develop frame.
    fn tick_visible_before_frame(&mut self) {
        if self.core.module == Module::Develop {
            self.ensure_aspect_read();
        }
        self.poll_update_replies();
        self.themes.poll_state();
        // Bursts of photos added are stacked in the Library alone, with
        // nothing over it and nothing else changing the catalog.
        let stack_bursts = self.core.module == Module::Library
            && !self.onboarding.visible
            && !self.core.activity.is_busy()
            && !self.workspace_modal()
            && !self.core.close.is_confirming_work();
        if stack_bursts && let Some(library) = &mut self.core.library {
            library.make_import_stacks();
        }
        self.take_library_messages();
        self.poll_preview_builds();
        self.compare_one_to_one();
        self.hover_one_to_one();
        self.place_faces();
        self.poll_editable_builds();
    }
    /// `host.visible`-gated polls that run after the Develop frame, preserving
    /// their after-Develop-frame order.
    fn tick_visible_after_frame(&mut self) {
        // A merged DNG waiting for the catalog, retried until nothing holds it.
        self.add_merged();
        self.add_stitched();
        // Edit In's TIFFs too.
        self.add_edits();
        self.poll_folder_sync_state();
        self.poll_file_recovery();
    }
    /// What goes on without the interface, including while the window is not
    /// drawn: control requests, worker results (a photo loading, an export
    /// finishing) and saving what they changed. Each only takes what is new,
    /// so running it twice in a pass changes nothing.
    #[cfg(test)]
    pub(in crate::app) fn background(&mut self, ctx: &egui::Context) {
        let host = host_state_from_ctx(ctx, false);
        let schedule = self.tick_with_ctx(host, ctx);
        apply_tick_schedule(ctx, schedule);
    }
    /// The editable builds' pace from now on: the edited previews'. Set after
    /// whatever can start or end work, so the next photo never starts at a
    /// pace the frame already changed.
    fn pace_editable_builds(&mut self) {
        let pace = self.preview_pace();
        self.core.editable_builds.set_pace(pace);
    }
    pub(in crate::app) fn draw(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.update_display_standard_size(&ctx);
        // Every shortcut below takes its keys from here.
        let keys = FrameKeys::begin(&ctx, self.core.keymap.effective());
        // A key Preferences waits for runs nothing; the page takes it.
        keys.set_capturing(self.capturing_keys());
        // AppKit runs an enabled menu item's key before egui sees it.
        #[cfg(target_os = "macos")]
        keys.set_menu_chords(self.menu_chords(&ctx, self.native_menu));
        // Before any field takes this frame's keys, or gives them up.
        let typing = ctx.text_edit_focused();
        let host = host_state_from_ctx(&ctx, true);
        let prev_now = self.core.begin_tick(host);
        // Already done by `logic` this pass in the app; a pass run without it
        // (a test's) still takes requests and results here.
        self.tick_ungated(host, &ctx);
        self.take_library_messages();
        if let Some(library) = &mut self.core.library {
            library.external_editors = self.edit_in.names();
        }
        let work = self.running_work();
        self.messages_ui
            .set_work(&ctx, &mut self.core.messages, work);
        // Strictly view-driven: acknowledge update receipt once a frame draws.
        self.acknowledge_update_receipt();
        // Background catalog readers pause while heavier work or visible
        // previews read files; the Preferences toggle pauses checksums alone.
        let heavy_work = self.work_pauses_checksums();
        let user_checksums_paused = self.core.session.checksums_paused;
        let busy = user_checksums_paused || heavy_work;
        // Edited previews take more than two cores only while the Library is
        // in front and nothing else renders, so Develop, exports and preview
        // builds keep the computer.
        let pace = self.preview_pace();
        let display = self.view.display_profile();
        let map_source = self.map.source();
        let faces_dir = self.core.faces_model.path();
        let onnx_runtime = self.core.onnx_runtime.clone();
        let changing = self.core.activity.is_changing_folder();
        let loading = self.core.document.loading();
        let mut people_due = None;
        if let Some(mut library) = self.library_host() {
            // Over whatever is shown, an empty Library or Develop included:
            // while it is open it holds the keys (`workspace_modal`).
            library.smart_editor_window(&ctx);
            library.sync_background_pause(heavy_work, user_checksums_paused);
            library.sync_availability_pause(loading);
            library.set_preview_pace(pace);
            library.set_display(display);
            library.set_map(map_source);
            library.begin_egui_demand_pass();
            library.poll_previews();
            library.sync_textures(&ctx);
            let models = faces_dir
                .as_deref()
                .map(|dir| crate::app::library::FaceModels {
                    dir,
                    runtime: &onnx_runtime,
                });
            // A folder change (Synchronize Folder, Add Photo Folder, Import from
            // Another Catalog, a merge's or Edit In's file added) writes the
            // catalog on a connection of its own until the catalog opens again,
            // and choosing the folder counts as one already: a scan neither saves
            // nor starts meanwhile, and is scanned again after, and grouping's
            // answer is written after.
            if changing {
                library.stop_people_scan();
            }
            people_due = library.poll_people(models, busy || changing, changing);
        }
        self.core.sync_stand_in_renewals();
        if let Some(at) = people_due {
            self.schedule_at(at);
        }
        self.take_library_messages();
        self.egui_views = Default::default();
        self.tick_visible_before_frame();
        self.themes.apply_if_dirty(&ctx);
        self.ui_scale.sync(&ctx);
        // Entering a module draws its chrome: the whole-window mode belongs to
        // the module it was turned on in.
        let loupe = self.core.library.as_ref().is_some_and(|l| l.loupe_open());
        let entered = self.core.chrome.follow(self.core.module, loupe);
        self.chrome_view(entered);
        // Before any of the frame's keys are read.
        crate::app::library::take_folder_filter_escape(&ctx);
        crate::app::ui::widgets::take_slider_escape(&ctx);
        if let Some(mut library) = self.library_host() {
            library.take_face_name_keys(&ctx);
        }
        // Preferences is modal: keys go to it, not to the photo behind.
        #[cfg(any(target_os = "macos", test))]
        {
            // Once a frame: a discarded pass draws again, and must not run
            // the next item waiting.
            if ctx.current_pass_index() == 0 {
                let chosen = self.native_menu_choices();
                self.menu_actions(chosen, &ctx);
            }
            keys.choose(std::mem::take(&mut self.menu_commands));
        }
        let modal = self.workspace_modal();
        if !modal {
            self.keys(&ctx);
            self.messages_ui.dismiss_key(&ctx, &mut self.core.messages);
        }
        // Slider Keys took its keys in `raw_input_hook`; a step ends first.
        self.slider_keys();
        if !modal {
            // Sync Scope is a popover of its own, not an egui popup: like a
            // menu, it takes Escape before the lights, the chrome and a tool.
            self.sync_scope_escape(&ctx);
            // Escape turns the lights back on, then leaves the whole-window
            // mode, as it does in Lightroom. It is taken here, before the
            // Library's views and Develop's tools, so they keep it while the
            // chrome is up and the photo is the way out while it is not. A menu
            // open over the view closes first, and a field being typed in lets
            // go of its own Escape before the lights come on.
            let menu = egui::Popup::is_any_open(&ctx);
            if self.core.lights != Lights::On
                && !menu
                && !ctx.text_edit_focused()
                && FrameKeys::of(&ctx).take(&bindings::SHOW_CHROME).is_some()
            {
                self.core.lights = Lights::On;
            } else if self.core.chrome.hidden(self.core.module)
                && !menu
                && FrameKeys::of(&ctx).take(&bindings::SHOW_CHROME).is_some()
            {
                let shown = self.core.chrome.show();
                self.chrome_view(shown);
            }
            self.fullscreen_key(&ctx);
            self.metadata_shortcuts(&ctx);
            self.workspace_shortcuts(&ctx);
            if !self.core.activity.is_busy() {
                self.extension_keys(&ctx);
            }
            self.preferences_shortcut(&ctx);
            if !self.onboarding.visible && !self.core.activity.is_busy() {
                self.panel_keys(&ctx);
            }
            // Lightroom's Cmd+F, from a field too, but not with a menu open or
            // while work holds the window. Last of the frame's keys, which act in
            // the view they were pressed in.
            if self.core.module == Module::Library
                && !egui::Popup::is_any_open(&ctx)
                && !self.core.activity.is_busy()
                && self.keys(&ctx).take(&bindings::LIBRARY_FIND).is_some()
            {
                self.find_in_library();
            }
        }
        // The sidebar runs the window's height, beside the bar. Whether it
        // shows is read once: its toggle hiding it must not bring the bar's
        // toggle up under the same click.
        let sidebar_shown = self.sidebar_shown();
        let sidebar = if sidebar_shown {
            self.library_left_panel(ui)
        } else {
            crate::app::library::Action::None
        };
        self.take_library_messages();
        if self.core.chrome.shown(self.core.module) {
            self.workspace_bar(ui, sidebar_shown);
        }
        // A file dialog or a running Sync: nothing behind them takes clicks, so no
        // catalog action is chosen only to be dropped.
        if self.core.activity.is_busy() {
            ui.disable();
        }
        if self.onboarding.visible {
            self.onboarding_ui(ui);
        } else if self.core.module == Module::Library {
            self.left_develop();
            self.library_workspace(ui, sidebar);
        } else {
            self.core.stand_ins.in_develop();
            // An uncropped photo taking the chosen aspect is an edit of its own
            // before any interaction or shortcut in this frame.
            self.ensure_aspect_read();
            // A pointer click ends any pending wheel scroll or control-surface
            // turn as its own step before controls react to the click.
            if ctx.input(|i| {
                i.events
                    .iter()
                    .any(|e| matches!(e, egui::Event::PointerButton { .. }))
            }) {
                self.on_pointer_button();
            }
            self.settle_mask_selection();
            if !modal {
                self.develop_shortcuts(&ctx);
                // If a shortcut (such as `R`) opened Crop in this pass, read and
                // apply any remembered aspect before panel widgets clone drafts.
                self.ensure_aspect_read();
            }
            // The catalog's sidebar, drawn before the bar, runs the window's
            // height; the filmstrip and toolbar take the rest of its width.
            self.library_action(sidebar, &ctx);
            // Before the filmstrip and the toolbar, which show the magnifier.
            self.show_magnifier_in_view();
            let filmstrip = self.panel_shown(WorkspacePanel::Filmstrip);
            // The right tool rail, Adjustments inspector, and Presets/History
            // drawers run full window height like the left Catalog sidebar;
            // the status bar, filmstrip and toolbar stay scoped to the middle
            // column under the photo.
            self.egui_views.floating_masks =
                self.core.session.masks_floating && self.mask_list_can_float();
            self.develop_side_panels(ui);
            if filmstrip {
                self.status_bar(ui);
                self.filmstrip(ui);
            }
            if self.core.chrome.shown(self.core.module) {
                self.toolbar(ui);
            }
            // Reference View's panel docks inside the room above the
            // toolbar, beside the photo's view, so the toolbar runs under
            // both photos and they line up.
            self.reference_panel(ui);
            self.develop_photo(ui);
            // Last in the frame's edit: the steps move the photo the frame ends on,
            // through an out-of-frame key-held gesture lease.
            self.slider_key_steps(&ctx);
            self.slider_keys_label(&ctx);
        }
        // Apply explicit visibility transitions for any views/panels that were
        // not drawn in this egui pass (e.g. Library, hidden chrome, collapsed
        // panels), replacing CPU-side sweeps and pre-frame hover resets.
        let views = std::mem::take(&mut self.egui_views);
        if !views.peek {
            self.end_peek();
        }
        if !views.before_peek {
            self.end_before_peek();
        }
        if !views.histogram {
            self.view.clipping.set_hover(None);
        }
        if !views.detail {
            self.view.alt_view = None;
        }
        if !views.mask_panel {
            self.view.masking.clear_panel_hover();
        }
        if !views.mask_adjustments {
            self.view.masking.set_dragging_slider(false);
        }
        if !views.mask_overlay {
            self.view.masking.set_hovered_pin(None);
        }
        self.core.set_vectorscope_shown(views.vectorscope);
        self.core.set_reference_scope_shown(views.reference_scope);
        self.core
            .set_preset_thumbnails_shown(views.preset_thumbnails);
        self.core.set_look_thumbnails_shown(views.look_thumbnails);
        self.core.set_curve_histogram_shown(views.curve_histogram);
        self.core.sync_hdr_preview_slots(views.hdr_slots);
        if let Some(mut library) = self.library_host() {
            library.end_egui_demand_pass();
        }
        // The Profile menu went with the adjustments, its preview showing.
        if !views.look_menu {
            self.end_menu_profile_hover();
        }
        // Expire any pointer-held gesture whose widget was not drawn (or did
        // not consume pointer-up) now that widgets in this pass have handled
        // the release and any same-frame Escape.
        self.tick_gestures(crate::app::shell::host::HostState {
            pointer_down: ctx.input(|i| i.pointer.primary_down()),
            ..host
        });
        if self.core.module == Module::Develop && !self.onboarding.visible {
            self.reconcile_view();
        }
        if self.core.chrome.hidden(self.core.module) {
            title_bar_pad(ui);
        }
        self.take_library_messages();
        self.library_requests(&ctx);
        self.tick_visible_after_frame();
        // Strictly view-driven: opens the folder-sync review modal once ready.
        self.open_folder_sync_review_if_ready();
        if !self.core.activity.is_busy()
            && self.core.importing.is_none()
            && let Some(reread) = self
                .core
                .library
                .as_mut()
                .and_then(|library| library.take_ready_reread())
        {
            // Flush any dirty Develop edit, wait for any in-flight autosave,
            // and settle waiting Auto Sync batches (now unheld because
            // `take_ready_reread` cleared `library.reread`) before committing
            // Read Metadata from Files so Undo snapshots the latest edits and
            // neither autosave nor Auto Sync can race or overwrite the result.
            let abort_reason = (!self.flush())
                .then_some("Metadata not read: unsaved changes could not be saved first.");
            if let Some(library) = &mut self.core.library {
                library.finish_ready_reread(reread, abort_reason);
            }
            self.take_library_messages();
        }
        if let Some(library) = &mut self.core.library
            && let Some(edited) = library.take_reread_finished()
        {
            self.core.messages.absorb(&mut library.messages);
            if !edited.is_empty() {
                self.refresh_previews(&edited);
                self.reopen_synced(&edited);
            }
            // Reading metadata can bring in the reference photo's Lightroom edit.
            self.load_reference();
        }
        // The files a read left as they were are listed once nothing else is
        // asked, and stay until the user closes the list.
        if self.modal.is_none()
            && let Some(library) = &mut self.core.library
        {
            let (left, partial) = library.take_reread_left_out();
            if !left.is_empty() || !partial.is_empty() {
                self.modal = Some(crate::app::Modal::ReadMetadataLeftOut(left, partial));
            }
        }
        self.remove_copy_window(&ctx);
        self.delete_synced_mask_window(&ctx);
        self.remove_folder_window(&ctx);
        self.catalog_exported_window(&ctx);
        self.folder_sync_window(&ctx);
        self.discard_for_find_window(&ctx);
        self.read_metadata_window(&ctx);
        self.read_metadata_left_out_window(&ctx);
        self.merge_hdr_window(&ctx);
        self.merge_pano_window(&ctx);
        self.edit_in_window(&ctx);
        self.file_op_window(&ctx);
        // Opened from the sidebar in either module, with or without photos.
        let collection_asked = self
            .library_host()
            .and_then(|mut l| l.collection_dialog_window(&ctx));
        self.take_library_messages();
        if let Some(asked) = collection_asked {
            self.create_collection_of_copies(asked);
        }
        self.shortcuts_window(&ctx);
        self.report_issue_window(&ctx);
        self.copy_dialog_window(&ctx);
        self.sync_scope_window(&ctx);
        self.preset_rename_window(&ctx);
        self.preset_manager_window(&ctx);
        self.curve_save_window(&ctx);
        self.preferences_window(&ctx);
        // Above Preferences, where Change… asks it.
        self.folder_question_window(&ctx);
        // Above Preferences too, which opens it.
        self.lut_import_window(&ctx);
        // Above Preferences too, which opens it.
        self.profile_manager_window(&ctx);
        self.export_windows(&ctx);
        self.batch_window(&ctx);
        let dialog = modal || self.view.shortcuts || self.report_issue.is_open();
        self.update_notice(&ctx, dialog);
        // Last, after whatever else this frame opened or asked: see its docs.
        self.develop_key_steps(&ctx, typing);
        self.develop_rotate_keys(&ctx);
        // After the photo views and every key that may turn the magnifier on.
        self.magnifier_cue(&ctx);
        self.remember_magnifier_mode();
        // A press that ran neither of two commands on one key says so.
        for report in FrameKeys::of(&ctx).take_reports() {
            self.core.messages.warn(report);
        }
        self.pending_work(&ctx);
        #[cfg(target_os = "macos")]
        self.update_native_menu(&ctx);
        crate::app::shell::panels::keep_resize_cursor(&ctx);
        if crate::app::ui::widgets::collect_sections(
            &ctx,
            &mut self.core.session.collapsed,
            &mut self.core.session.expanded,
            &mut self.core.session.solo,
        ) {
            self.save_session_deferred();
        }
        self.remember_maximized(&ctx);
        self.sync_undo();
        self.run_auto_sync();
        self.mark_edits_coming();
        // The layout is kept once a drag (the thumbnail size) or typing (the search)
        // ends, or when the window closes.
        let closing = ctx.input(|i| i.viewport().close_requested());
        let busy = !closing && (ctx.input(|i| i.pointer.any_down()) || ctx.text_edit_focused());
        self.remember_place(if busy {
            LayoutEdit::Changing
        } else {
            LayoutEdit::Settled
        });
        if !busy {
            self.remember_zoom_level();
        }
        // After the frame's clicks and keys: Develop opened, an export or build
        // started, thumbnails queued, or Preferences › Pause checksums toggled
        // take effect this frame rather than waiting for the next pass.
        self.pace_editable_builds();
        let loading = self.core.document.loading();
        let heavy_work = self.work_pauses_checksums();
        let user_checksums_paused = self.core.session.checksums_paused;
        if let Some(library) = &mut self.core.library {
            library.sync_background_pause(heavy_work, user_checksums_paused);
            library.sync_availability_pause(loading);
        }
        // Last, so a message from anything above shows this frame, over it all.
        self.take_library_messages();
        crate::app::shell::lights::paint(
            ui,
            self.core.lights,
            self.drop_area,
            self.messages_ui.line_rect(),
        );
        self.messages_ui.show(&ctx, &mut self.core.messages);
        let schedule = self.core.end_tick(prev_now, host.now);
        apply_tick_schedule(&ctx, schedule);
    }
    /// What the Library said since last asked is said by the app.
    pub(in crate::app) fn take_library_messages(&mut self) {
        if let Some(library) = &mut self.core.library {
            self.core.messages.absorb(&mut library.messages);
        }
    }
    /// Saves the session when the window is maximized or restored. A minimized
    /// window keeps what it was: Windows reports it as not maximized. On macOS
    /// the state comes from AppKit (`window_platform::titlebar::refresh_window_state`).
    pub(in crate::app) fn remember_maximized(&mut self, ctx: &egui::Context) {
        let (maximized, now) = ctx.input(|i| {
            let viewport = i.viewport();
            let maximized = viewport
                .maximized
                .filter(|_| viewport.minimized != Some(true));
            (maximized, i.time)
        });
        match self.restoring_maximized {
            RestoreMaximized::Pending if maximized == Some(true) => {
                self.restoring_maximized = RestoreMaximized::Done;
            }
            RestoreMaximized::Pending => {
                // Applied once the first frame has shown the window, which X11
                // window managers wait for. Not to a minimized window, which it
                // would restore.
                if maximized == Some(false) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
                }
                self.restoring_maximized = RestoreMaximized::Asked {
                    until: now + MAXIMIZE_GRACE,
                };
                return;
            }
            RestoreMaximized::Asked { until } => {
                if maximized != Some(true) && now < until {
                    return;
                }
                self.restoring_maximized = RestoreMaximized::Done;
            }
            RestoreMaximized::Done => {}
        }
        if let Some(maximized) = maximized
            && maximized != self.core.session.maximized
        {
            self.core.session.maximized = maximized;
            self.save_session_deferred();
        }
    }
    /// Saves the session when the place in the catalog, or a settled layout, changed.
    pub(in crate::app) fn remember_place(&mut self, layout: LayoutEdit) {
        let place = self.current_place();
        let shown = self.library_host_ref().map(|l| l.layout());
        if self
            .core
            .session
            .remember_place(place, shown, layout == LayoutEdit::Changing)
        {
            self.save_session_deferred();
        }
    }
    /// Saves the session when the zoom level a click zooms to changed. Called
    /// once a drag ends, so the slider doesn't write it on every frame.
    pub(in crate::app) fn remember_zoom_level(&mut self) {
        let level = self.view.zoom.saved_level();
        if self.core.session.zoom_level.unwrap_or(1.) != level {
            self.core.session.zoom_level = Some(level);
            self.save_session_deferred();
        }
    }
    fn workspace_shortcuts(&mut self, ctx: &egui::Context) {
        // Over the People view the key is taken and does nothing: it would write the
        // sidecars of the photos hidden behind it.
        if !self.core.activity.is_busy()
            && self.keys(ctx).take(&bindings::SAVE_METADATA).is_some()
            && !self.people_hides_photos()
        {
            let ids = self.preview_command_scope();
            if !ids.is_empty() {
                self.save_metadata_to_files(ids);
            }
        }
        if !self.core.activity.is_busy() && !ctx.text_edit_focused() {
            // The Loupe zooms with Develop's keys, whatever the photo; a menu
            // or popup takes the keys first.
            if self.core.module == Module::Library
                && !egui::Popup::is_any_open(ctx)
                && self.core.library.as_ref().is_some_and(|l| l.loupe_open())
            {
                self.zoom_keys(ctx);
            }
            // Compare, Survey and the grid show the magnifier by the Loupe's
            // key.
            if self.core.module == Module::Library
                && !egui::Popup::is_any_open(ctx)
                && self
                    .core
                    .library
                    .as_ref()
                    .is_some_and(|l| !l.loupe_open() && !l.people_open())
                && self.keys(ctx).take(&bindings::MAGNIFIER).is_some()
            {
                self.toggle_magnifier();
            }
            // Develop has its own keys; the log is the same.
            if self.core.module == Module::Library {
                // Consumed, with the modifiers held for the key, so an undo
                // that opens Develop is not run again by Develop's keys.
                // Redo first: Cmd+Z's pattern ignores an extra Shift, so it
                // would also take Cmd+Shift+Z.
                let redo = self.keys(ctx).take(&bindings::LIBRARY_REDO).is_some();
                let undo = self.keys(ctx).take(&bindings::LIBRARY_UNDO).is_some();
                if undo {
                    self.undo();
                } else if redo {
                    self.redo();
                }
            }
            // Cmd+G and Cmd+D are other commands (Stack, Select None).
            if self.keys(ctx).take(&bindings::LIBRARY).is_some() && self.flush_for_navigation() {
                self.core.module = Module::Library;
                if let Some(mut library) = self.library_host() {
                    library.show_grid();
                }
            }
            // E from Develop: the photo in the Library's Loupe.
            if self.core.module == Module::Develop
                && self.keys(ctx).take(&bindings::LOUPE_FROM_DEVELOP).is_some()
                && self.flush_for_navigation()
                && let Some(id) = self.core.document.catalog_photo
                && let Some(mut library) = self.library_host()
            {
                library.reveal(id);
                library.open_loupe();
                self.core.module = Module::Library;
            }
            // Lightroom's Import Photos and Video, in Library and Develop.
            if self.keys(ctx).take(&bindings::IMPORT_PHOTOS).is_some()
                && self.core.library.is_some()
            {
                self.request_import();
            }
            // What acts on the photos the People view hides takes the key and does
            // nothing there.
            let hidden = self.people_hides_photos();
            // Lightroom's Edit in Photoshop: the first external editor, in
            // Library and Develop.
            if self.keys(ctx).take(&bindings::EDIT_IN).is_some() && !hidden {
                self.edit_in_chosen(0);
            }
            // Photo › Photo Merge › HDR…, in Library and Develop.
            if self.keys(ctx).take(&bindings::MERGE_HDR).is_some()
                && !hidden
                && let Some(ids) = self.core.library.as_ref().map(|l| l.selected_ids())
                && ids.len() > 1
            {
                self.open_merge_hdr(ids);
            }
            // Photo › Photo Merge › Panorama…, in Library and Develop.
            if self.keys(ctx).take(&bindings::MERGE_PANO).is_some()
                && !hidden
                && let Some(ids) = self.core.library.as_ref().map(|l| l.selected_ids())
                && ids.len() > 1
            {
                self.open_merge_pano(ids);
            }
            // Lightroom's Create Virtual Copy, in Library and Develop.
            // Only the first key-down: a held key must not make copy after copy.
            if self.keys(ctx).take(&bindings::VIRTUAL_COPY).is_some() && !hidden {
                let id = if self.core.module == Module::Library {
                    self.core.library.as_ref().and_then(|l| l.selected())
                } else {
                    self.core.document.catalog_photo
                };
                if let Some(id) = id {
                    self.virtual_copy(crate::app::library::CopyAction::Create(id));
                }
            }
            // F hides the chrome, leaving the photo the window; in the Library
            // it is the grid that takes the window first, and the photo that
            // takes it on the next press (see `chrome`). No modifier at all, so
            // Shift+F is not it; the event's own modifiers, which a quick
            // key-up cannot outrun. Held, it changes once, and the setup view
            // has no chrome to hide.
            if !self.onboarding.visible && self.keys(ctx).take(&bindings::CHROME).is_some() {
                self.toggle_chrome();
            }
            if self.keys(ctx).take(&bindings::DEVELOP).is_some() {
                if self.core.module == Module::Library {
                    if let Some(id) = self
                        .core
                        .library
                        .as_mut()
                        .and_then(|l| l.selected_or_first())
                    {
                        self.develop_catalog_photo(id);
                    }
                } else {
                    self.core.module = Module::Develop;
                }
            }
        }
    }

    /// F11: the window fills the display, or gives it back. Unlike F's
    /// whole-window mode, this is the window's own state, kept by the system.
    fn fullscreen_key(&mut self, ctx: &egui::Context) {
        if self.keys(ctx).take(&bindings::FULLSCREEN).is_some() {
            toggle_fullscreen(ctx);
        }
    }

    /// F: hides the open module's chrome, or brings it back (see `chrome`).
    /// The Library's info panel goes with the chrome, so a field still being
    /// typed in it is saved first, as hiding the panel does; false, with the
    /// chrome still up, if it could not be. With no photo for the Library's
    /// next step, the chrome comes back.
    pub(in crate::app) fn toggle_chrome(&mut self) -> bool {
        if self.core.chrome.shown(self.core.module)
            && self.core.module == Module::Library
            && !self.commit_library_drafts()
        {
            return false;
        }
        let loupe = self.core.library.as_ref().is_some_and(|l| l.loupe_open());
        let view = self.core.chrome.toggle(self.core.module, loupe);
        self.chrome_view(view);
        // No photo to give the window to, as a search matching none leaves
        // the grid: the press brings the chrome back instead.
        if view == crate::app::shell::chrome::View::OpenLoupe
            && !self.core.library.as_ref().is_some_and(|l| l.loupe_open())
        {
            let shown = self.core.chrome.show();
            self.chrome_view(shown);
        }
        true
    }
    /// Cmd+F: the grid's Search field, first bringing back what hides it, as its
    /// own keys do: the lights come on and the whole-window mode ends.
    fn find_in_library(&mut self) {
        self.core.lights = Lights::On;
        if self.core.chrome.hidden(self.core.module) {
            let view = self.core.chrome.show();
            self.chrome_view(view);
        }
        let pass = self.context.cumulative_pass_nr();
        if let Some(mut library) = self.library_host() {
            library.find(pass);
        }
    }
    /// Applies what the whole-window mode did to the Library's view: the photo
    /// takes the window, or the grid takes it back.
    pub(in crate::app) fn chrome_view(&mut self, view: crate::app::shell::chrome::View) {
        let Some(mut library) = self.library_host() else {
            return;
        };
        match view {
            crate::app::shell::chrome::View::Unchanged => {}
            crate::app::shell::chrome::View::OpenLoupe => library.open_loupe(),
            crate::app::shell::chrome::View::CloseLoupe => library.close_loupe(),
        }
    }

    /// The catalog menu under the catalog's name: where it is, adding photos,
    /// other catalogs, Lightroom, and its settings.
    pub(in crate::app) fn catalog_menu(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        use crate::app::ui::icons::Icon;
        let palette = theme::palette(ctx);
        ui.set_width(268.);
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let location = self
            .core
            .library
            .as_ref()
            .map(|l| l.session.catalog().location().clone());
        // Which catalog this is and how many photos it holds; where it lives
        // is in its hover.
        ui.add_space(space::XS);
        egui::Frame::new()
            .inner_margin(design::margin(space::L, space::S))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let Some(library) = &self.core.library else {
                    ui.label(
                        egui::RichText::new("No catalog open")
                            .size(text::BODY)
                            .color(palette.tone(Tone::SOFT)),
                    );
                    return;
                };
                let location = library.session.catalog().location();
                let crate::catalog::CatalogLocation::File(path) = location;
                ui.label(
                    egui::RichText::new(location.name())
                        .size(text::BODY)
                        .color(palette.tone(Tone::STRONG)),
                )
                .on_hover_text(crate::app::ui::widgets::pretty_path(path));
                ui.add_space(space::XXS);
                let photos = match library.session.photos().len() {
                    1 => "1 photo".to_string(),
                    n => format!("{n} photos"),
                };
                ui.label(
                    egui::RichText::new(photos)
                        .size(text::LABEL)
                        .color(palette.tone(Tone::FAINT)),
                );
            });
        menu_separator(ui);
        if menu_row(
            ui,
            Icon::FolderPlus,
            "Add Photo Folder…",
            location.is_some(),
        )
        .clicked()
        {
            self.catalog_dialog(CatalogDialog::Folder(FolderAction::Add), ctx);
            ui.close();
        }
        if menu_row(ui, Icon::Import, "Import Photos…", location.is_some())
            .on_hover_text("Copy photos from a card or folder into the library")
            .clicked()
        {
            self.request_import();
            ui.close();
        }
        let selected = self
            .core
            .library
            .as_ref()
            .and_then(|l| l.selected_sync_scope());
        let scanning = self.folder_sync.is_scanning();
        if menu_row(
            ui,
            Icon::Folder,
            "Synchronize Folder…",
            selected.is_some() && !scanning,
        )
        .on_hover_text(
            "Find photos added, deleted, moved or renamed outside RAWmakase in the selected folder",
        )
        .clicked()
            && let Some((scope, name)) = selected
        {
            self.start_folder_sync(scope, name);
            ui.close();
        }
        if menu_row(
            ui,
            Icon::Folder,
            "Synchronize All Folders…",
            location.is_some() && !scanning,
        )
        .clicked()
        {
            self.start_folder_sync(
                crate::catalog::folder_sync::SyncScope::All,
                "All Folders".into(),
            );
            ui.close();
        }
        let checking_all = self
            .core
            .library
            .as_ref()
            .is_some_and(|l| l.availability.is_full_check_running());
        if menu_row(
            ui,
            Icon::Search,
            if checking_all {
                "Finding Missing Photos…"
            } else {
                "Find Missing Photos"
            },
            location.is_some() && !checking_all,
        )
        .on_hover_text(if checking_all {
            "Checking every folder in the catalog for missing photos…"
        } else {
            "Check every folder in the catalog to find missing or offline photos"
        })
        .clicked()
        {
            self.find_missing_photos();
            ui.close();
        }
        if menu_row(
            ui,
            Icon::Rejected,
            "Delete Rejected Photos…",
            self.core.library.is_some(),
        )
        .on_hover_text(
            "Move the rejected photos shown here to the Trash, or remove them from the catalog",
        )
        .clicked()
        {
            self.request_rejected_delete();
            ui.close();
        }
        if menu_row(
            ui,
            Icon::SmartCollection,
            "New Smart Collection…",
            self.core.library.is_some(),
        )
        .on_hover_text("A collection of the photos that match rules, as Lightroom's")
        .clicked()
        {
            self.core.module = Module::Library;
            if let Some(mut library) = self.library_host() {
                library.new_smart_collection();
            }
            ui.close();
        }
        menu_separator(ui);
        if menu_row(ui, Icon::Folder, "Open Catalog…", true).clicked() {
            self.catalog_dialog(CatalogDialog::Open, ctx);
            ui.close();
        }
        self.open_recent_menu(ui, ctx);
        if menu_row(ui, Icon::Add, "New Catalog…", true).clicked() {
            self.catalog_dialog(CatalogDialog::Create, ctx);
            ui.close();
        }
        menu_separator(ui);
        if menu_row(ui, Icon::Collection, "Import from Lightroom", true)
            .on_hover_text("Its catalog, camera and lens profiles and presets")
            .clicked()
        {
            self.open_onboarding();
            ui.close();
        }
        if menu_row(
            ui,
            Icon::Collection,
            "Import from Another Catalog…",
            self.core.library.is_some(),
        )
        .on_hover_text("Adds another RAWmakase catalog's photos to this one")
        .clicked()
        {
            self.catalog_dialog(CatalogDialog::ImportCatalog, ctx);
            ui.close();
        }
        ui.add_space(space::XS);
    }
    /// The Catalog menu's Open Recent: the catalogs opened last, but for the
    /// open one, and Clear Menu.
    fn open_recent_menu(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        use crate::app::ui::icons::Icon;
        let recent = self.recent_catalogs();
        submenu_row(ui, Icon::Folder, "Open Recent", !recent.is_empty(), |ui| {
            ui.set_width(268.);
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            if let Some(path) = recent_rows(ui, &recent) {
                self.load_catalog(path, ctx);
                ui.close();
            }
            menu_separator(ui);
            if menu_row(ui, Icon::Close, "Clear Menu", true)
                .on_hover_text("Forgets this list; the catalogs stay where they are")
                .clicked()
            {
                self.clear_recent_catalogs();
                ui.close();
            }
        });
    }
    /// Starts an explicit full-catalog availability scan across every local and
    /// network folder, reporting the result and showing Offline Photographs
    /// when any photos are missing.
    pub(in crate::app) fn find_missing_photos(&mut self) {
        if let Some(library) = &mut self.core.library {
            library.find_missing_photos();
        }
    }
    /// Whether the catalog's sidebar shows: in both modules, not the setup view.
    fn sidebar_shown(&self) -> bool {
        !self.onboarding.visible && self.panel_shown(WorkspacePanel::Left)
    }
    /// The catalog's name, whose menu opens, creates or imports one. In the
    /// sidebar (`width` given) it spans it, captioned "Catalog"; in the bar it
    /// is as wide as the name.
    fn catalog_switcher(&mut self, ui: &mut egui::Ui, width: Option<f32>) {
        let palette = theme::palette(ui.ctx());
        let ctx = ui.ctx().clone();
        let catalog = self
            .core
            .library
            .as_ref()
            .map(|library| library.session.catalog().location().name())
            .unwrap_or_else(|| "No catalog".into());
        let name = ui.painter().layout_no_wrap(
            catalog,
            egui::FontId::proportional(text::BODY),
            palette.tone(Tone::BRIGHT),
        );
        let busy = self.core.activity.is_busy();
        // In the bar, every element is painted in a 28 px slot so all centers line up.
        let size = match width {
            Some(width) => Vec2::new(width, 40.),
            None => Vec2::new(name.size().x.min(320.) + 36., 28.),
        };
        let (rect, response) = ui.allocate_exact_size(
            size,
            if busy {
                egui::Sense::hover()
            } else {
                egui::Sense::click()
            },
        );
        let open = egui::Popup::is_id_open(&ctx, egui::Popup::default_response_id(&response));
        let lit = response.hovered() || open;
        if lit {
            ui.painter().rect_filled(
                rect,
                6.,
                palette.tone(if width.is_some() {
                    Tone::CARD
                } else {
                    Tone::FIELD
                }),
            );
        }
        let color = palette.tone(if lit { Tone::STRONG } else { Tone::TEXT });
        // In the sidebar, on the columns of its captions and counts.
        let (text_left, chevron_x) = if width.is_some() {
            (rect.left() + 10., rect.right() - 15.5)
        } else {
            (rect.left() + 10., rect.right() - 14.)
        };
        let clip = Rect::from_min_max(
            Pos2::new(text_left, rect.top()),
            Pos2::new(chevron_x - 10., rect.bottom()),
        );
        let name_y = if width.is_some() {
            rect.center().y - name.size().y + 1.
        } else {
            rect.center().y - name.size().y / 2.
        };
        ui.painter()
            .with_clip_rect(clip)
            .galley(Pos2::new(text_left, name_y), name, color);
        if width.is_some() {
            ui.painter().with_clip_rect(clip).text(
                Pos2::new(text_left, rect.center().y + 2.),
                egui::Align2::LEFT_TOP,
                "Catalog",
                egui::FontId::proportional(text::MICRO),
                palette.tone(Tone::FAINT),
            );
        }
        crate::app::ui::icons::paint_at(
            ui.painter(),
            crate::app::ui::icons::Icon::ChevronDown,
            Pos2::new(chevron_x, rect.center().y),
            11.,
            palette.tone(if lit { Tone::TEXT } else { Tone::FAINT }),
        );
        let response = response
            .on_hover_text("Catalog: open, create or import")
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        egui::Popup::menu(&response).show(|ui| self.catalog_menu(ui, &ctx));
    }
    fn shortcuts_button(&mut self, ui: &mut egui::Ui) {
        let hover = format!(
            "Keyboard shortcuts · {}",
            crate::app::shell::shortcuts::keys_text("Cmd+/")
        );
        if crate::app::shell::shortcuts::icon_button(
            ui,
            crate::app::ui::icons::Icon::Keyboard,
            &hover,
        )
        .clicked()
        {
            self.view.shortcuts = !self.view.shortcuts;
        }
    }
    fn report_issue_button(&mut self, ui: &mut egui::Ui) {
        if crate::app::shell::shortcuts::icon_button(
            ui,
            crate::app::ui::icons::Icon::Bug,
            "Report an issue",
        )
        .clicked()
        {
            self.open_report_issue();
        }
    }
    fn gear_button(&mut self, ui: &mut egui::Ui) {
        let shortcut = if cfg!(target_os = "macos") {
            "⌘,"
        } else {
            "Ctrl+,"
        };
        if crate::app::preferences::gear_button(ui)
            .on_hover_text(format!("Preferences · {shortcut}"))
            .clicked()
        {
            self.open_preferences(crate::app::preferences::Tab::General);
        }
    }
    /// Lightroom's top panel: progress on the left, module picker on the
    /// right. On macOS it is also the title bar, beside the traffic lights.
    fn workspace_bar(&mut self, ui: &mut egui::Ui, sidebar: bool) {
        let palette = theme::palette(ui.ctx());
        // Its separator, as the side panels' edges are.
        egui::Panel::top("workspace-modes")
            .exact_size(BAR_HEIGHT)
            .frame(
                egui::Frame::new()
                    .fill(palette.tone(Tone::BAR))
                    .inner_margin(design::margin(inset::STAGE, 0.)),
            )
            .show(ui, |ui| {
                // The bar is the title bar on macOS: its empty space moves the
                // window, and a double click does what System Settings says.
                crate::window_platform::titlebar::drag(
                    ui,
                    ui.max_rect().expand2(Vec2::new(18., 0.)),
                );
                // Beside the sidebar, which holds the traffic lights, its
                // toggle, the catalog menu, Preferences and the shortcuts.
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.;
                    if !sidebar {
                        ui.add_space(fastframe_titlebar::footprint(ui.ctx(), BAR_HEIGHT).left);
                    }
                    // The panel toggles: none in the setup view, which has no panels.
                    let toggles = !self.onboarding.visible;
                    if toggles && !sidebar {
                        ui.add_enabled_ui(!self.core.activity.is_busy(), |ui| {
                            self.panel_toggle(ui, WorkspacePanel::Left);
                        });
                        ui.add_space(space::M);
                    }
                    // The setup view has no sidebar; its catalog menu stays here.
                    if self.onboarding.visible {
                        self.catalog_switcher(ui, None);
                        ui.add_space(space::M);
                    }
                    if self.core.activity.is_busy() {
                        crate::app::ui::widgets::spinner(ui, 14.);
                    }
                    let start = ui.cursor().left();
                    self.export_progress(ui);
                    self.delivery_progress(ui);
                    self.preview_build_progress(ui);
                    self.editable_build_progress(ui);
                    self.folder_sync_progress(ui);
                    if let Some(mut library) = self.library_host() {
                        library.people_progress_bar(ui);
                    }
                    self.file_op_progress(ui);
                    self.merge_hdr_progress(ui);
                    self.merge_pano_progress(ui);
                    self.sidecar_write_progress(ui);
                    self.messages_ui.work_ui(ui, &self.core.messages);
                    self.messages_ui.line_ui(
                        ui,
                        &mut self.core.messages,
                        ui.cursor().left() > start,
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 0.;
                        ui.add_enabled_ui(!self.core.activity.is_busy(), |ui| {
                            if toggles {
                                self.panel_toggle(ui, WorkspacePanel::Right);
                                ui.add_space(space::XXS);
                                self.panel_toggle(ui, WorkspacePanel::Filmstrip);
                                ui.add_space(space::L);
                            }
                            let setup = self.onboarding.visible;
                            // The setup assistant shows neither module as active.
                            let selected =
                                (!setup).then_some(if self.core.module == Module::Library {
                                    0
                                } else {
                                    1
                                });
                            let [library, develop] = segment_bar(
                                ui,
                                ["Library", "Develop"],
                                selected,
                                &TOP_BAR_SEGMENTS,
                            );
                            if develop.on_hover_text("Develop · D").clicked() {
                                self.onboarding.visible = false;
                                if self.core.module == Module::Library
                                    && let Some(id) = self
                                        .core
                                        .library
                                        .as_mut()
                                        .and_then(|library| library.selected_or_first())
                                {
                                    self.develop_catalog_photo(id);
                                } else {
                                    self.core.module = Module::Develop;
                                }
                            }
                            if library.on_hover_text("Library · G").clicked()
                                && self.flush_for_navigation()
                            {
                                self.onboarding.visible = false;
                                self.core.module = Module::Library;
                            }
                        });
                    });
                });
            });
    }

    /// A RAW in the Library's Loupe: loaded as the document, as Develop
    /// does, and drawn by Develop's viewport without its tools, so it zooms
    /// the same way and D shows it in Develop at once.
    fn loupe_viewport(&mut self, ui: &mut egui::Ui, id: PhotoId) {
        // Loaded once each time the Loupe shows the photo: one that failed to
        // open, or whose predecessor failed to save, is tried again the next
        // time, not every frame.
        let failed = self.core.document.catalog_photo == Some(id)
            && self.core.document.full().is_none()
            && !self.core.document.loading();
        if (self.core.document.catalog_photo != Some(id) || failed)
            && self.core.loupe_tried() != Some(id)
        {
            self.core.set_loupe_tried(Some(id));
            let Some(path) = self
                .core
                .library
                .as_ref()
                .and_then(|l| l.photo(id))
                .map(|p| p.path.clone())
            else {
                return;
            };
            // Moving on keeps the zoom (`ViewState::next_document`).
            if !self.load_raw(path, Some(id)) {
                return;
            }
        }
        // Still the previous photo, e.g. it could not be saved: never show it
        // under this one's name.
        if self.core.document.catalog_photo != Some(id) {
            crate::app::shell::lights::light(ui.ctx(), ui.available_rect_before_wrap());
            ui.centered_and_justified(|ui| {
                ui.label(
                    egui::RichText::new(self.core.messages.line())
                        .color(theme::palette(ui.ctx()).tone(Tone::SECONDARY)),
                );
            });
            return;
        }
        // Develop's tools, Before view, clipping warning, a slider's Alt view and
        // preset preview stay in Develop.
        if self.view.tool() != Tool::None
            || self.view.compare.shows_before()
            || self.view.compare == crate::app::develop::before_after::Compare::CameraThumbnail
            || self.view.clipping != Default::default()
            || self.view.alt_view.is_some()
            || self.core.presets.preview.is_some()
        {
            self.view.set_tool(Tool::None);
            self.view.compare = Default::default();
            self.view.clipping.clear();
            self.view.alt_view = None;
            self.core.presets.preview = None;
            self.core.looks.hover = None;
            self.core.looks.menu_hover = None;
            self.schedule();
        }
        // On the photo's backdrop with Develop's margin, under the toolbar.
        let area = self.backdrop_stage(ui, ui.available_rect_before_wrap());
        let before = self.view.zoom;
        let response = ui
            .scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
                self.viewport_ui(ui)
            })
            .inner;
        let opened_from_copy = self.core.document.opened_from_copy();
        let zoom_changed = self.view.zoom.on != before.on;
        let now = ui.ctx().input(|i| i.time);
        let double = self.view.masking.spent.repeated_click(&response);
        // The faces found, placed through the edit as Develop places its tools'.
        let shown = self.view.shown_rect.filter(|_| !self.view.zoom.on);
        let image = self.core.document.full().cloned();
        let recipe = self.effective_recipe();
        let Some(mut library) = self.library_host() else {
            return;
        };
        if let (Some(rect), Some(image)) = (shown, &image) {
            let map = crate::develop::ViewMapping::new(image, &recipe);
            // Develop's image space is the camera's default crop, turned: the faces
            // show only where the preview they were found in has its shape.
            let aspect = map.frame().aspect();
            library.face_boxes(ui, id, area, rect, aspect, |p| {
                let [u, v] = map.to_view_in_front(p)?;
                Some(egui::pos2(
                    rect.left() + u * rect.width(),
                    rect.top() + v * rect.height(),
                ))
            });
        }
        library.loupe_overlay(ui.painter(), area);
        if opened_from_copy {
            crate::app::develop::viewport::editable_preview_badge(ui, area);
        }
        if zoom_changed {
            library.loupe_zoom_toggled(before, now);
        }
        // As in Lightroom, a double-click goes back to the grid; its first
        // click's zoom is undone.
        // egui counts a click soon after a double-click as a triple one, and
        // a spent press's release as a click, which this leaves out.
        // Use the viewport's response so modals, overlapping windows and
        // disabled UI keep their clicks instead of reaching the photo behind.
        if double && let Some(before) = library.loupe_double_click(now) {
            self.view.zoom = before;
        }
    }
    fn library_workspace(&mut self, ui: &mut egui::Ui, sidebar: crate::app::library::Action) {
        let ctx = ui.ctx().clone();
        // Export… and Export with Previous work in the Library too, on its selection.
        // Behind any dialog they don't; the chord is read from the key press itself.
        // Nor in the People view, which hides the photos they would act on.
        let people = self.core.library.as_ref().is_some_and(|l| l.people_open());
        if !self.command_modal()
            && !self.core.activity.is_busy()
            && !ctx.text_edit_focused()
            && !people
        {
            let keys = self.keys(&ctx);
            let export = keys.take_first(&[
                &bindings::LIBRARY_EXPORT,
                &bindings::LIBRARY_EXPORT_PREVIOUS,
            ]);
            match export {
                Some((1, _)) => self.export_with_previous(),
                Some(_) => self.open_export_dialog(),
                None => {}
            }
            // Lightroom's Sync Settings, from the active photo to the rest of the
            // selection.
            if keys.take(&bindings::LIBRARY_SYNC).is_some() {
                self.toggle_sync_scope();
            }
            // Lightroom's Paste Settings, here on every selected photo.
            if keys.take(&bindings::LIBRARY_PASTE).is_some() {
                self.paste_settings();
            }
            // Lightroom's Auto Settings, here on each selected photo; in Develop it
            // stays the open photo's.
            if keys.take(&bindings::LIBRARY_AUTO).is_some() {
                self.start_batch(crate::app::library::sync::BatchChange::AutoSettings);
            }
            // Lightroom's Rotate Left and Rotate Right, on each selected photo. The
            // frame's first press starts the batch; a later one is dropped, as a
            // press while a batch runs is.
            let turns = quarter_turns(
                &keys,
                &bindings::LIBRARY_ROTATE_LEFT,
                &bindings::LIBRARY_ROTATE_RIGHT,
            );
            if let Some(turn) = turns.first() {
                self.start_batch(crate::app::library::sync::BatchChange::Turn(*turn));
            }
            // Lightroom's Keyword Set keys, on what the Keywording panel edits.
            let slot = keys.take_first(&[
                &bindings::KEYWORD_SET_1,
                &bindings::KEYWORD_SET_2,
                &bindings::KEYWORD_SET_3,
                &bindings::KEYWORD_SET_4,
                &bindings::KEYWORD_SET_5,
                &bindings::KEYWORD_SET_6,
                &bindings::KEYWORD_SET_7,
                &bindings::KEYWORD_SET_8,
                &bindings::KEYWORD_SET_9,
            ]);
            let next = keys.take(&bindings::KEYWORD_SET_NEXT).is_some();
            let previous = keys.take(&bindings::KEYWORD_SET_PREVIOUS).is_some();
            if let Some(mut library) = self.library_host() {
                if let Some((slot, _)) = slot {
                    library.click_keyword_slot(slot);
                }
                if next || previous {
                    library.step_keyword_set(next);
                }
            }
            self.take_library_messages();
        }
        // The catalog's sidebar, drawn before the bar, asked for this.
        let mut action = sidebar;
        let filmstrip = self.panel_shown(WorkspacePanel::Filmstrip);
        if let Some(mut library) = self.library_host() {
            library.prepare(ui.ctx());
        }
        self.take_library_messages();
        // The right panel runs full window height, matching the left sidebar
        // and Develop; the status bar and filmstrip stay scoped to the middle
        // column.
        if self.panel_shown(WorkspacePanel::Right) {
            action.then(self.library_right_panel(ui));
        }
        if filmstrip {
            self.library_status_bar(ui);
            if let Some(mut library) = self.library_host() {
                action.then(library.library_filmstrip(ui));
                self.take_library_messages();
            }
        }
        // Resolve the Loupe's stored preview after the filmstrip may have
        // changed the selection, so a clicked cached RAW takes the preview
        // path instead of starting a live RAW load.
        self.loupe_stored_preview();
        let develops = self.core.library.as_ref().and_then(|l| l.loupe_develops());
        if develops != self.core.loupe_tried() {
            self.core.set_loupe_tried(None);
        }
        let chrome = self.core.chrome.shown(self.core.module);
        let area = egui::CentralPanel::default()
            .frame(egui::Frame::new())
            .show(ui, |ui| action.then(self.library_view(ui, chrome)));
        let area = area.response.rect;
        self.drop_area = Some(area);
        // A click in the view, drawn after the strip, shows there next frame.
        // A hidden strip has nothing to catch up on.
        if filmstrip
            && self
                .library_host_ref()
                .is_some_and(|l| l.filmstrip_behind())
        {
            crate::app::library::filmstrip::redraw(
                &ctx,
                "the view changed what the filmstrip shows",
            );
        }
        self.take_library_messages();
        self.library_action(action, &ctx);
    }
    /// Does what the Library's grid, filmstrip or sidebar asked, unless a
    /// file dialog or Sync is running.
    fn library_action(&mut self, action: crate::app::library::Action, ctx: &egui::Context) {
        if !self.core.activity.is_busy() {
            match action {
                crate::app::library::Action::Develop(id) => self.develop_catalog_photo(id),
                crate::app::library::Action::RelinkRoot(id) => {
                    self.catalog_dialog(CatalogDialog::Folder(FolderAction::RelinkRoot(id)), ctx)
                }
                crate::app::library::Action::RelinkFolder(root, logical) => self.catalog_dialog(
                    CatalogDialog::Folder(FolderAction::RelinkFolder(root, logical)),
                    ctx,
                ),
                crate::app::library::Action::AddFolder => {
                    self.catalog_dialog(CatalogDialog::Folder(FolderAction::Add), ctx)
                }
                crate::app::library::Action::ImportPhotos => self.request_import(),
                crate::app::library::Action::Backdrop(backdrop) => self.set_backdrop(backdrop),
                crate::app::library::Action::None => {}
            }
        }
    }
    /// The catalog's sidebar, on the left in both modules: its folders and
    /// collections, with Import… and Export… pinned at the foot.
    pub(super) fn library_left_panel(&mut self, ui: &mut egui::Ui) -> crate::app::library::Action {
        let palette = theme::palette(ui.ctx());
        let mut action = crate::app::library::Action::None;
        egui::Panel::left("library-sidebar")
            .default_size(260.)
            .min_size(LIBRARY_SIDEBAR_MIN)
            .max_size(500.)
            .frame(
                egui::Frame::new()
                    .fill(palette.tone(Tone::WINDOW))
                    .inner_margin(design::margin(inset::PANEL, 0.)),
            )
            .show(ui, |ui| {
                let busy = self.core.activity.is_busy();
                let _side = crate::app::ui::widgets::SectionSide::enter(ui, crate::app::ui::widgets::SectionGroup::LibraryLeft);
                // Import… and Export… above Preferences, shortcuts and Report
                // an Issue at the foot. Drawn first so Report an Issue stays
                // clickable while the rest of the sidebar is disabled.
                let mut import = false;
                let mut export = false;
                // The People view hides the photos chosen, as the menu bar's
                // Export… and its key know.
                let hidden = self.people_hides_photos();
                let can_export = match self.core.module {
                    Module::Library => !hidden,
                    // Match Develop's photo menu: wait until the full image is
                    // loaded so export_scope captures the open edit, not a
                    // catalog-only fallback.
                    Module::Develop => self.core.document.full().is_some(),
                };
                egui::Panel::bottom("library-export")
                    .frame(egui::Frame::new().inner_margin(egui::Margin {
                        left: 0,
                        right: 0,
                        top: 0,
                        bottom: space::M as i8,
                    }))
                    .show_separator_line(false)
                    .show(ui, |ui| {
                        if self.core.library.is_some() {
                            let (line_rect, _) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), space::HAIR),
                                egui::Sense::hover(),
                            );
                            ui.painter().line_segment(
                                [line_rect.left_center(), line_rect.right_center()],
                                egui::Stroke::new(space::HAIR, palette.tone(Tone::CARD)),
                            );
                            ui.add_space(space::M);
                            egui::Frame::new()
                                .inner_margin(design::margin(inset::SIDEBAR_ROWS, 0.))
                                .show(ui, |ui| {
                                    let width = ((ui.available_width() - space::S) / 2.).max(0.);
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = space::S;
                                        import = sidebar_footer_button(
                                            ui,
                                            "Import…",
                                            crate::app::ui::icons::Icon::Import,
                                            width,
                                            !busy,
                                        )
                                        .on_hover_text(if cfg!(target_os = "macos") {
                                            "Copy photos from a card or folder into the library · ⇧⌘I"
                                        } else {
                                            "Copy photos from a card or folder into the library · Ctrl+Shift+I"
                                        })
                                        .clicked();
                                        export = sidebar_footer_button(
                                            ui,
                                            "Export…",
                                            crate::app::ui::icons::Icon::Export,
                                            width,
                                            !busy && can_export,
                                        )
                                        .on_hover_text(if cfg!(target_os = "macos") {
                                            "Export the selected photos · ⇧⌘E"
                                        } else {
                                            "Export the selected photos · Ctrl+Shift+E"
                                        })
                                        .clicked();
                                    });
                                });
                            ui.add_space(space::S);
                        } else {
                            ui.add_space(space::M);
                        }
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.;
                            ui.add_enabled_ui(!busy, |ui| {
                                self.gear_button(ui);
                                ui.add_space(space::XS);
                                self.shortcuts_button(ui);
                            });
                            ui.add_space(space::XS);
                            self.report_issue_button(ui);
                        });
                    });
                // Drawn before the bar, which disables what follows it.
                if busy {
                    ui.disable();
                }
                // The title bar's part over the sidebar: the traffic lights and
                // the sidebar's toggle, then the catalog menu.
                let (row, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), BAR_HEIGHT),
                    egui::Sense::hover(),
                );
                crate::window_platform::titlebar::drag(ui, row.expand2(Vec2::new(8., 0.)));
                // The bar's separator line takes its bottom point, so the bar
                // centres its buttons above it; so does this row.
                let line = ui.visuals().widgets.noninteractive.bg_stroke.width.round();
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(row.with_max_y(row.bottom() - line))
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                    |ui| {
                        // Where the workspace bar puts it with the sidebar hidden,
                        // so it doesn't move when the sidebar is toggled.
                        ui.add_space(
                            inset::STAGE - inset::PANEL
                                + fastframe_titlebar::footprint(ui.ctx(), BAR_HEIGHT).left,
                        );
                        self.panel_toggle(ui, WorkspacePanel::Left);
                    },
                );
                ui.add_space(space::XS);
                egui::Frame::new()
                    .inner_margin(design::margin(inset::SIDEBAR_ROWS, 0.))
                    .show(ui, |ui| self.catalog_switcher(ui, Some(ui.available_width())));
                if import && !busy {
                    action.then(crate::app::library::Action::ImportPhotos);
                }
                if export && !busy && can_export {
                    self.open_export_dialog();
                }
                if let Some(mut library) = self.library_host() {
                    action.then(library.sidebar(ui));
                } else {
                    ui.add_space(space::L);
                    // On the catalog name's column.
                    egui::Frame::new()
                        .inner_margin(design::margin(inset::ADJUSTMENT_CONTENT, 0.))
                        .show(ui, |ui| {
                            ui.label(
                                egui::RichText::new(
                                    "Create a RAWmakase catalog or import a Lightroom catalog from the catalog menu above.",
                                )
                                .size(text::LABEL)
                                .color(palette.tone(Tone::SECONDARY)),
                            );
                        });
                }
            });
        action
    }
    /// The Library's view: the grid, the Loupe with its toolbar (unless the
    /// chrome is hidden) and minimap, Compare or Survey; the start screen without
    /// photos.
    pub(in crate::app) fn library_view(
        &mut self,
        ui: &mut egui::Ui,
        chrome: bool,
    ) -> crate::app::library::Action {
        // Before the toolbars, whose menu chooses this view's mode.
        self.show_magnifier_in_view();
        let library = self
            .core
            .library
            .as_ref()
            .filter(|l| !l.session.photos().is_empty());
        let loupe = library.is_some_and(|l| l.loupe_open());
        let compare = library.is_some_and(|l| l.compare_open());
        let grid = library.is_some_and(|l| {
            !(l.loupe_open() || l.compare_open() || l.survey_open() || l.people_open())
        });
        let survey = library.is_some_and(|l| l.survey_open());
        if loupe && chrome {
            self.library_loupe_toolbar(ui);
        }
        if compare && chrome {
            self.library_compare_toolbar(ui);
        }
        if grid && chrome {
            self.library_grid_toolbar(ui);
        }
        if survey && chrome {
            self.library_survey_toolbar(ui);
        }
        // A toolbar click may have just opened the Loupe from Grid, Compare or
        // Survey: resolve its stored-preview lookup before drawing the view.
        let now_loupe = self.core.library.as_ref().is_some_and(|l| l.loupe_open());
        if now_loupe && !loupe {
            self.loupe_stored_preview();
        }
        let loupe = now_loupe;
        let photo_area = ui.available_rect_before_wrap().shrink(PHOTO_MARGIN);
        let magnify = self.view.magnifier.on && self.magnifier_blocked().is_none();
        // A photo developed in the Loupe glides in `viewport_ui`, once a frame.
        if loupe
            && let Some(l) = self.core.library.as_ref()
            && l.loupe_develops().is_none()
        {
            let photo = l.selected();
            self.view.glide_pan(ui.ctx(), photo);
        }
        self.sync_library_ui();
        match (
            self.core.library.as_deref_mut(),
            self.library_ui.as_deref_mut(),
        ) {
            (Some(core), Some(lib_ui)) if !core.session.photos().is_empty() => {
                let mut l = crate::app::library::LibraryHost { core, ui: lib_ui };
                let magnifier = magnify.then_some(&mut self.view.magnifier);
                let action = l.grid(
                    ui,
                    &mut self.view.zoom,
                    chrome,
                    magnifier,
                    self.view.minimap.corner,
                    self.view.backdrop,
                );
                let opened_loupe_in_grid = !loupe && l.loupe_open();
                let develops = l.loupe_develops();
                self.take_library_messages();
                if opened_loupe_in_grid {
                    // Grid/Compare/Survey already consumed the panel this frame;
                    // repaint so the next frame resolves `loupe_stored_preview`
                    // and draws the Loupe cleanly at full height.
                    ui.ctx().request_repaint();
                } else if let Some(id) = develops {
                    self.loupe_viewport(ui, id);
                } else if loupe && self.view.zoom.on {
                    self.raster_minimap(ui, photo_area);
                }
                action
            }
            _ => {
                self.library_start(ui);
                crate::app::library::Action::None
            }
        }
    }
    /// The Loupe's toolbar, under the photo: the Library's view buttons, then the
    /// magnifier and the zoom slider on the right, as Develop's toolbar has them.
    pub(in crate::app) fn library_loupe_toolbar(&mut self, ui: &mut egui::Ui) {
        let palette = theme::palette(ui.ctx());
        // Framed and sized as Develop's toolbar, so both photo views' bars match.
        egui::Panel::bottom("library-loupe-toolbar")
            .frame(crate::app::develop::toolbar::photo_toolbar_frame(&palette))
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = space::M;
                ui.horizontal(|ui| {
                    if let Some(mut library) = self.library_host() {
                        library.view_buttons_sized(ui, egui::Vec2::new(40., 32.));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        self.zoom_controls(ui, 32.);
                    });
                });
            });
    }
    /// Compare's toolbar, under the photos: its own commands, then the
    /// magnifier's controls, which are the editor's, and Done on the right.
    pub(in crate::app) fn library_compare_toolbar(&mut self, ui: &mut egui::Ui) {
        // On the photo's backdrop, as the photos above it.
        let frame = egui::Frame::new()
            .fill(theme::palette(ui.ctx()).photo_backdrop())
            .inner_margin(inset::BAR);
        egui::Panel::bottom("library-compare-toolbar")
            .frame(frame)
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if let Some(mut library) = self.library_host() {
                        library.compare_toolbar_start(ui);
                    }
                    ui.add_space(space::L);
                    self.toolbar_magnifier(ui);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if let Some(mut library) = self.library_host() {
                            library.compare_toolbar_end(ui);
                        }
                    });
                });
            });
    }
    /// The magnifier's controls on the Library's bars, beside what comes
    /// before them; they are laid out right to left, as on the Loupe's
    /// toolbar.
    fn toolbar_magnifier(&mut self, ui: &mut egui::Ui) {
        let height = ui.spacing().interact_size.y;
        let width = crate::app::view::magnifier::CONTROLS_WIDTH;
        ui.allocate_ui_with_layout(
            egui::vec2(width, height),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| self.magnifier_controls(ui, true, height),
        );
    }
    /// The grid's toolbar, under it: the view buttons, sort, cell style and
    /// count on the left, then the magnifier's controls, and the thumbnails'
    /// size on the right.
    pub(in crate::app) fn library_grid_toolbar(&mut self, ui: &mut egui::Ui) {
        // On the photo's backdrop, as the grid above it.
        egui::Panel::bottom("library-grid-toolbar")
            .frame(egui::Frame::new().fill(theme::palette(ui.ctx()).photo_backdrop()))
            .show_separator_line(false)
            .show(ui, |ui| {
                egui::Frame::new()
                    .fill(theme::palette(ui.ctx()).tone(Tone::FIELD))
                    .inner_margin(inset::BAR)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            if let Some(mut library) = self.library_host() {
                                library.grid_toolbar_start(ui);
                            }
                            ui.add_space(space::L);
                            self.toolbar_magnifier(ui);
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if let Some(mut library) = self.library_host() {
                                        library.grid_toolbar_end(ui);
                                    }
                                },
                            );
                        });
                    });
            });
    }
    /// Survey's toolbar, under the photos: the view buttons and the count on
    /// the left, then the magnifier's controls, and Done on the right.
    pub(in crate::app) fn library_survey_toolbar(&mut self, ui: &mut egui::Ui) {
        // On the photo's backdrop, as the photos above it.
        let frame = egui::Frame::new()
            .fill(theme::palette(ui.ctx()).photo_backdrop())
            .inner_margin(inset::BAR);
        egui::Panel::bottom("library-survey-toolbar")
            .frame(frame)
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if let Some(mut library) = self.library_host() {
                        library.survey_toolbar_start(ui);
                    }
                    ui.add_space(space::L);
                    self.toolbar_magnifier(ui);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if let Some(mut library) = self.library_host() {
                            library.survey_toolbar_end(ui);
                        }
                    });
                });
            });
    }
    /// Zoomed in on a photo the Library's Loupe shows itself (a JPEG, TIFF or PNG
    /// without an edit, or an offline RAW's 1:1 preview), the minimap over it.
    fn raster_minimap(&mut self, ui: &egui::Ui, area: egui::Rect) {
        let Some((photo, Some(shown))) = self.library_host_ref().and_then(|l| l.loupe_minimap())
        else {
            return;
        };
        if let Some(at) = self.minimap_ui(ui, area, photo, shown).1 {
            self.library_inspect(at);
        }
    }
    /// A point chosen on the minimap of a photo the Loupe shows itself: zoomed
    /// in there.
    pub(in crate::app) fn library_inspect(&mut self, at: [f32; 2]) {
        let photo = self.core.library.as_ref().and_then(|l| l.selected());
        self.view.glide_to(at, photo);
    }
    /// The Library's right panel: the active photo's Quick Develop, info and
    /// metadata. It has no Navigator: the Loupe's toolbar zooms, and its minimap
    /// shows where.
    fn library_right_panel(&mut self, ui: &mut egui::Ui) -> crate::app::library::Action {
        let mut action = crate::app::library::Action::None;
        // Dark as Develop's right panels and the catalog's sidebar.
        let fill = theme::palette(ui.ctx()).tone(Tone::WINDOW);
        // Its controls act on the photos selected, which the People view hides: drawn
        // off there, as the menu bar's items are.
        let hidden = self.people_hides_photos();
        egui::Panel::right("library-info")
            .default_size(270.)
            .min_size(LIBRARY_INFO_MIN)
            .max_size(420.)
            .frame(egui::Frame::side_top_panel(ui.style()).fill(fill))
            .show(ui, |ui| {
                if hidden {
                    ui.disable();
                }
                let _side = crate::app::ui::widgets::SectionSide::enter(
                    ui,
                    crate::app::ui::widgets::SectionGroup::LibraryRight,
                );
                // Sync Settings at the foot, as in Lightroom: the active photo's
                // settings onto the rest of the selection.
                let mut sync = false;
                let mut paste = false;
                let mut anchor = None;
                if self.core.library.is_some() {
                    let pasted = self.paste_target_count();
                    let can_paste = self.core.clipboard.is_some() && pasted > 0;
                    egui::Panel::bottom("library-sync")
                        .frame(egui::Frame::new().inner_margin(design::margin(0., space::M)))
                        .show_separator_line(false)
                        .show(ui, |ui| {
                            let layout = egui::Layout::right_to_left(egui::Align::Center);
                            ui.with_layout(layout, |ui| {
                                let button = crate::app::ui::widgets::action_button(
                                    ui,
                                    "Sync Settings…",
                                    None,
                                    true,
                                )
                                .on_hover_text(sync_hover());
                                sync = button.clicked();
                                anchor = Some(button.rect);
                                // How many photos it writes is in its hover
                                // tip, beside the selection's own count.
                                paste = crate::app::ui::widgets::secondary_action_button(
                                    ui, "Paste", can_paste,
                                )
                                .on_hover_text(paste_hover(self.core.clipboard.is_some(), pasted))
                                .clicked();
                            });
                        });
                }
                if let Some(anchor) = anchor {
                    self.sync_scope_anchor(anchor);
                }
                if sync {
                    self.toggle_sync_scope();
                }
                if paste {
                    self.paste_settings();
                }
                // Quick Develop's Saved Preset, Auto Settings and Auto Negative Levels, on
                // the selection.
                let count = self.batch_target_count();
                self.sync_library_ui();
                let presets = &mut self.core.presets;
                let mut quick = None;
                if let (Some(core), Some(lib_ui)) = (
                    self.core.library.as_deref_mut(),
                    self.library_ui.as_deref_mut(),
                ) {
                    let mut library = crate::app::library::LibraryHost { core, ui: lib_ui };
                    action.then(library.info_panel(ui, |ui| {
                        quick = crate::app::library::batch::quick_develop(ui, presets, count)
                    }));
                }
                self.take_library_messages();
                if let Some(request) = quick {
                    self.quick_develop_request(request);
                }
            });
        action
    }
    fn library_status_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("library-status")
            .exact_size(STATUS_HEIGHT)
            .frame(status_frame(ui))
            .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                status_text(
                    ui,
                    self.core.messages.quiet_line(),
                    self.core.messages.quiet_detail(),
                    None,
                );
                    if let Some(library) = &mut self.core.library
                        && library.offer_previous_import
                        && ui.small_button("Show").clicked()
                    {
                        library.show_previous_import();
                    }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let toggle = ui
                        .checkbox(
                            &mut self.core.session.auto_advance,
                            egui::RichText::new("Auto Advance").small(),
                        )
                        .on_hover_text(
                            "Photo > Auto Advance: a rating, flag or label moves on to the next photo",
                        );
                    if toggle.changed() {
                        let _ = self.save_session();
                    }
                    if let Some(library) = self.library_host_ref() {
                        if library.preview_progress_active() {
                            library.preview_progress(ui);
                        }
                        if library.availability.checking()
                            && library.availability.checking_progress().is_none()
                        {
                            // Reveal folder-check progress once the scan passes the slow threshold.
                            ui.ctx()
                                .request_repaint_after(std::time::Duration::from_millis(250));
                        }
                    }
                });
            });
        });
    }

    /// Develop's zoom keys, shared with the Library's Loupe: Cmd+= and Cmd+-
    /// step through the zoom levels, Z toggles Fit and the last zoom. F is not
    /// here: it hides the chrome (see `chrome`), as Lightroom's does.
    pub(in crate::app) fn zoom_keys(&mut self, ctx: &egui::Context) {
        let keys = self.keys(ctx);
        // Each key with the modifiers held for it, which a quick shortcut
        // can release in the same frame.
        for press in keys.presses() {
            // Cmd+0 (and Lightroom's Cmd+Option+0): 100%; Cmd+1 fits. The
            // number row goes by its place (`key_match`).
            if keys.is(&press, &bindings::ZOOM_100) {
                self.set_zoom(1.)
            } else if keys.is(&press, &bindings::ZOOM_FIT) {
                self.set_zoom(0.)
            } else if keys.is(&press, &bindings::ZOOM_IN) {
                self.step_zoom(1)
            } else if keys.is(&press, &bindings::ZOOM_OUT) {
                self.step_zoom(-1)
            } else if keys.is(&press, &bindings::ZOOM) || self.space_zooms(&keys, &press) {
                // Once per press: a held Z must not flicker the zoom.
                self.toggle_zoom()
            } else if keys.is(&press, &bindings::MAGNIFIER) {
                self.toggle_magnifier()
            } else {
                continue;
            }
            keys.take_press(&press);
        }
    }
    /// Whether `press` is a tap of Space that toggles the zoom, as Z does: in
    /// the Library's Loupe, and in Develop while no tool is open. An open tool
    /// keeps Space, which pans while it is held.
    fn space_zooms(&self, keys: &FrameKeys, press: &crate::app::shell::keymap::Press) -> bool {
        keys.is_space(press) && (self.core.module == Module::Library || self.view.is(Tool::None))
    }
    pub(in crate::app) fn develop_shortcuts(&mut self, ctx: &egui::Context) {
        self.view.masking.expire_rename(ctx.cumulative_pass_nr());
        if !self.core.activity.is_busy() && self.keys(ctx).take(&bindings::SAVE_METADATA).is_some()
        {
            let ids = self.preview_command_scope();
            if !ids.is_empty() {
                self.save_metadata_to_files(ids);
            }
        }
        if !self.core.activity.is_busy() && !ctx.text_edit_focused() {
            self.zoom_keys(ctx);
            self.develop_delete_key(ctx);
            // Every key is read with the modifiers held for it, not the frame's,
            // which a quick shortcut can release before the frame ends. Each
            // read lets go of egui's lock before its command runs: a shortcut
            // that opens a photo uploads a texture, which waits for the lock.
            // A command collecting its input takes Escape before the tools do;
            // Enter is taken last, below.
            self.command_input_escape(ctx);
            use bindings as b;
            let (copy, paste, previous, treatment, reset, sync, match_exposures, auto_sync);
            let (new_preset, new_snapshot, auto, export, transfer);
            let mut targeted = None;
            // Lightroom's Copy After's Settings to Before (←), Copy Before's to
            // After (→) and Swap (↑), with Cmd+Option+Shift.
            {
                use crate::app::develop::before_after::Transfer;
                transfer = self
                    .keys(ctx)
                    .take_any(&[&b::COPY_TO_BEFORE, &b::COPY_TO_AFTER, &b::SWAP_BEFORE_AFTER])
                    .map(|(i, _)| {
                        [
                            Transfer::AfterToBefore,
                            Transfer::BeforeToAfter,
                            Transfer::Swap,
                        ][i]
                    });
            }
            if transfer.is_none() && !crate::app::ui::range_bar::has_focus(ctx) {
                use crate::app::shell::keymap::Mods;
                if let Some(mods) = self.keys(ctx).take(&b::NEXT) {
                    self.navigate_selecting(1, mods.contains(Mods::SHIFT));
                } else if let Some(mods) = self.keys(ctx).take(&b::PREVIOUS) {
                    self.navigate_selecting(-1, mods.contains(Mods::SHIFT));
                }
            }
            // As in Lightroom, Y: Before/After left and right; Option+Y top
            // and bottom; Shift+Y split. By what the key types:
            // egui-winit gives the key's place when Option types a character it
            // can't name (`key_match`).
            if let Some((i, _)) = self.keys(ctx).take_first(&[
                &b::BEFORE_AFTER_LEFT_RIGHT,
                &b::BEFORE_AFTER_TOP_BOTTOM,
                &b::BEFORE_AFTER_SPLIT,
            ]) {
                use crate::app::develop::before_after::{Axis, Compare};
                match i {
                    0 => self.toggle_side_by_side(Axis::LeftRight),
                    1 => self.toggle_side_by_side(Axis::TopBottom),
                    _ => {
                        self.set_compare(self.view.compare.toggled(Compare::Split(Axis::LeftRight)))
                    }
                }
            }
            copy = self.keys(ctx).take(&b::COPY_SETTINGS).is_some();
            paste = self.keys(ctx).take(&b::PASTE_SETTINGS).is_some();
            // Lightroom's Paste Settings from Previous. With Cmd held, macOS types
            // the letter Option would change.
            previous = self.keys(ctx).take(&b::PASTE_PREVIOUS).is_some();
            // Lightroom's Match Total Exposures.
            match_exposures = self.keys(ctx).take(&b::MATCH_EXPOSURES).is_some();
            // Lightroom's Auto Sync.
            auto_sync = self.keys(ctx).take(&b::AUTO_SYNC).is_some();
            // Lightroom's New Develop Preset.
            new_preset = self.keys(ctx).take(&b::NEW_PRESET).is_some();
            // Lightroom's New Snapshot.
            new_snapshot = self.keys(ctx).take(&b::NEW_SNAPSHOT).is_some();
            // Lightroom's Targeted Adjustment Tools: Cmd+Option+Shift and T (Tone
            // Curve), H, S, L (the Color Mixer's Hue, Saturation, Luminance) or G
            // (B&W).
            {
                use crate::develop::targeted::{HslChannel, Target};
                for (binding, target) in [
                    (&b::TARGETED_TONE_CURVE, Target::ToneCurve),
                    (&b::TARGETED_HUE, Target::Hsl(HslChannel::Hue)),
                    (&b::TARGETED_SATURATION, Target::Hsl(HslChannel::Saturation)),
                    (&b::TARGETED_LUMINANCE, Target::Hsl(HslChannel::Luminance)),
                    (&b::TARGETED_BLACK_WHITE, Target::BlackWhite),
                ] {
                    if self.keys(ctx).take(binding).is_some() {
                        targeted = Some(target);
                    }
                }
            }
            // Lightroom's Sync Settings.
            sync = self.keys(ctx).take(&b::DEVELOP_SYNC).is_some();
            reset = self.keys(ctx).take(&b::RESET).is_some();
            // Lightroom's Convert to Black & White.
            // Once per press: holding V does not flip it back and forth. With the
            // key's own modifiers: Shift+Cmd+V released in the same frame pastes.
            treatment = self.keys(ctx).take(&b::TOGGLE_BLACK_WHITE).is_some();
            // Lightroom's Auto Settings.
            auto = self.keys(ctx).take(&b::DEVELOP_AUTO).is_some();
            // Shift+Cmd+E exports, Option+Shift+Cmd+E exports with the previous
            // choices.
            export = self
                .keys(ctx)
                .take_first(&[&b::DEVELOP_EXPORT, &b::DEVELOP_EXPORT_PREVIOUS])
                .map(|(i, _)| i == 1);
            // Lightroom's Select All, as in the Library grid: every photo in
            // the filmstrip joins the selection so Sync reaches them all.
            let select_all = self.keys(ctx).take(&b::DEVELOP_SELECT_ALL).is_some();
            // Lightroom's Select None, as in the Library grid.
            let select_none = self.keys(ctx).take(&b::DEVELOP_SELECT_NONE).is_some();
            // Lightroom's Select Flagged Photos, as in the Library grid.
            let select_flagged = self.keys(ctx).take(&b::DEVELOP_SELECT_FLAGGED).is_some();
            // Cmd+Z / Cmd+Shift+Z on macOS, Ctrl+Z / Ctrl+Shift+Z or Ctrl+Y elsewhere.
            match self
                .keys(ctx)
                .take_first(&[&b::DEVELOP_UNDO, &b::DEVELOP_REDO])
            {
                Some((0, _)) => self.undo(),
                Some(_) => self.redo(),
                None => {}
            }
            if self.keys(ctx).take(&b::DEVELOP_REDO_Y).is_some() {
                self.redo();
            }
            // C, or R without Shift (Shift+R is Reference View, below). C with
            // its own modifiers, as Shift+Cmd+C released in the same frame copies.
            if self.keys(ctx).take(&b::CROP).is_some() {
                self.view.toggle(Tool::Crop);
            }
            if self.keys(ctx).take(&b::REFERENCE_VIEW).is_some() {
                self.toggle_reference_view();
            }
            // Lightroom's I: the photo info overlay, Info 1, Info 2 or off.
            // Once per press: a held I must not flicker through them.
            if self.keys(ctx).take(&b::DEVELOP_INFO).is_some()
                && let Some(mut library) = self.library_host()
            {
                library.cycle_loupe_info();
            }
            // Shift+J makes a color range mask, below.
            if self.keys(ctx).take(&b::CLIPPING).is_some() {
                self.view.toggle_clipping_both();
            }
            // Develop right-rail Edit categories (Option+1..5, Option+Up/Down)
            // and direct tab commands (Presets, Looks, History).
            {
                use crate::app::shell::panels::{DevelopTab, EditCategory};
                for (binding, category) in [
                    (&b::DEVELOP_CATEGORY_BASIC, EditCategory::Basic),
                    (&b::DEVELOP_CATEGORY_COLOR, EditCategory::Color),
                    (&b::DEVELOP_CATEGORY_DETAIL, EditCategory::Detail),
                    (&b::DEVELOP_CATEGORY_OPTICS, EditCategory::Optics),
                    (&b::DEVELOP_CATEGORY_EFFECTS, EditCategory::Effects),
                ] {
                    if self.keys(ctx).take(binding).is_some() {
                        self.show_develop_edit_category(category);
                    }
                }
                if self.keys(ctx).take(&b::DEVELOP_CATEGORY_PREV).is_some() {
                    let prev = self.core.panels.edit_category.prev();
                    self.show_develop_edit_category(prev);
                } else if self.keys(ctx).take(&b::DEVELOP_CATEGORY_NEXT).is_some() {
                    let next = self.core.panels.edit_category.next();
                    self.show_develop_edit_category(next);
                }
                for (binding, tab) in [
                    (&b::DEVELOP_PRESETS, DevelopTab::Presets),
                    (&b::DEVELOP_LOOKS, DevelopTab::Looks),
                    (&b::DEVELOP_HISTORY, DevelopTab::History),
                ] {
                    if self.keys(ctx).take(binding).is_some() {
                        self.set_develop_tab(tab);
                        self.open_develop_tabs();
                    }
                }
            }
            if self.keys(ctx).take(&b::SLIDER_KEYS).is_some() {
                self.toggle_slider_keys();
            }
            if self.keys(ctx).take(&b::HISTOGRAM).is_some() {
                self.toggle_histogram();
            }
            if self.keys(ctx).take(&b::VECTORSCOPE).is_some() {
                self.toggle_vectorscope();
            }
            if self.keys(ctx).take(&b::VECTORSCOPE_SAMPLE_POINTS).is_some() {
                self.sample_points_command();
            }
            if self.keys(ctx).take(&b::CAMERA_THUMBNAIL).is_some() {
                self.toggle_camera_thumbnail();
            } else if self.keys(ctx).take(&b::BEFORE_ONLY).is_some() {
                let view = self
                    .view
                    .compare
                    .toggled(crate::app::develop::before_after::Compare::BeforeOnly);
                self.set_compare(view);
            }
            if (self.view.is(Tool::Crop) && self.keys(ctx).take(&b::FINISH_CROP).is_some())
                || (self.view.is(Tool::Guided) && self.keys(ctx).take(&b::FINISH_GUIDED).is_some())
            {
                self.view.set_tool(Tool::None);
            }
            if self.keys(ctx).take(&b::WHITE_BALANCE).is_some() {
                self.view.toggle(Tool::WhiteBalance);
            }
            if self.keys(ctx).take(&b::REMOVE).is_some() {
                self.view.toggle(Tool::Remove);
            }
            if self.keys(ctx).take(&b::MASK).is_some() {
                self.toggle_masking();
            }
            if self.keys(ctx).take(&b::GUIDED_UPRIGHT).is_some() {
                self.toggle_guided_tool();
            }
            // egui lets go of a text field on Escape before this runs; a mask's
            // name field still takes that Escape to keep the old name.
            // Masking takes Escape itself, step by step (`mask_keys`): stop
            // aiming, drop the mask not yet drawn, then close. `CLOSE_MASKING`
            // closes it at once, leaving nothing; it has no key by default.
            if !self.view.masking.is_renaming() {
                if !self.view.is(Tool::Mask) {
                    if self.keys(ctx).take(&b::CLOSE_TOOL).is_some() {
                        // AI Retouch's Escape forgets the area painted first.
                        if self.view.is(Tool::AiRetouch) && !self.ai_remove.draft.is_empty() {
                            self.clear_ai_draft();
                        } else if self.places_sample_points() {
                            // With no tool open, the points are what takes the
                            // photo's clicks: Escape puts them away.
                            self.toggle_sample_points();
                        } else {
                            self.view.set_tool(Tool::None);
                        }
                    }
                } else if self.keys(ctx).take(&b::CLOSE_MASKING).is_some() {
                    self.close_masking();
                }
            }
            // The tools' keys read which tool is open now.
            self.keys(ctx);
            if self.view.is(Tool::Crop) {
                self.crop_keys(ctx);
            }
            if self.view.retouching() {
                self.retouch_keys(ctx);
            }
            if self.view.is(Tool::RedEye) {
                self.red_eye_keys(ctx);
            }
            if self.view.is(Tool::Mask) {
                self.mask_keys(ctx);
            }
            if self.view.is(Tool::Guided) {
                self.guided_keys(ctx);
            }
            // New masks: K brush, M linear, Shift+M radial, Shift+J color range,
            // plus unbound-by-default luminance range, entire image and AI
            // selection masks.
            {
                use crate::app::develop::tools::mask_tool::Kind;
                use crate::app::develop::tools::subject_mask::Feature;
                let kind = if self.keys(ctx).take(&b::NEW_BRUSH_MASK).is_some() {
                    Some(Kind::Brush)
                } else if let Some((i, _)) = self
                    .keys(ctx)
                    .take_first(&[&b::NEW_LINEAR_MASK, &b::NEW_RADIAL_MASK])
                {
                    Some(if i == 1 { Kind::Radial } else { Kind::Linear })
                } else if self.keys(ctx).take(&b::NEW_COLOR_RANGE_MASK).is_some() {
                    Some(Kind::Color)
                } else if self.keys(ctx).take(&b::NEW_LUMINANCE_RANGE_MASK).is_some() {
                    Some(Kind::Luminance)
                } else if self.keys(ctx).take(&b::NEW_ENTIRE_IMAGE_MASK).is_some() {
                    Some(Kind::EntireImage)
                } else {
                    None
                };
                if let Some(kind) = kind {
                    self.create_mask(kind, None);
                } else if let Some((i, _)) = self.keys(ctx).take_first(&[
                    &b::NEW_OBJECT_MASK,
                    &b::NEW_SUBJECT_MASK,
                    &b::NEW_SKY_MASK,
                    &b::NEW_BACKGROUND_MASK,
                ]) {
                    let feature = [
                        Feature::Object,
                        Feature::Subject,
                        Feature::Sky,
                        Feature::Background,
                    ][i];
                    self.request_feature_selection(feature);
                }
            }
            // The commands with no key by default that the user gave one, as
            // automation runs them.
            for binding in b::DEVELOP_ACTIONS {
                if self.keys(ctx).take(binding).is_some()
                    && let Some(action) =
                        crate::app::shell::commands::Action::parse(binding.command)
                    && let Err(error) = self.execute_action(action, None)
                {
                    self.core.messages.warn(error.message);
                }
            }
            // Select All takes the filmstrip's shown photos, so a following Sync
            // reaches them all; the open photo stays active.
            if select_all {
                let open = self.core.document.catalog_photo;
                if let Some(mut library) = self.library_host() {
                    library.develop_select_all(open);
                }
            }
            if select_flagged {
                let open = self.core.document.catalog_photo;
                if let Some(mut library) = self.library_host() {
                    library.develop_select_flagged(open);
                }
            }
            if select_none && let Some(library) = &mut self.core.library {
                library.select(None);
            }
            // As in Lightroom, Shift+Cmd+C opens Copy Settings. Not while a folder is
            // being picked: the folder question that follows would replace it.
            if copy && !self.core.activity.is_busy() {
                self.open_copy_dialog(crate::app::develop::settings_transfer::Transfer::Copy);
            }
            if match_exposures && !self.sync_targets().is_empty() && !self.core.activity.is_busy() {
                self.start_sync(crate::app::library::sync::BatchChange::MatchTotalExposures);
            }
            if auto_sync {
                self.toggle_auto_sync();
            }
            if new_preset && !self.core.activity.is_busy() {
                self.open_copy_dialog(crate::app::develop::settings_transfer::Transfer::NewPreset);
            }
            // Not with a menu open, as Delete: a snapshot's menu acts on the list.
            if new_snapshot && !egui::Popup::is_any_open(ctx) {
                self.new_snapshot();
            }
            if sync {
                self.toggle_sync_scope();
            }
            if reset {
                self.reset_settings();
            }
            if let Some(target) = targeted {
                self.toggle_targeted(target);
            }
            if auto && !self.auto_in_effect() {
                self.start_auto(crate::app::worker::AutoKind::Settings);
            }
            if treatment {
                self.toggle_treatment();
            }
            match export {
                Some(true) => self.export_with_previous(),
                Some(false) => self.open_export_dialog(),
                None => {}
            }
            if paste {
                self.paste_settings();
            }
            if previous {
                self.paste_previous();
            }
            if let Some(transfer) = transfer {
                self.transfer(transfer);
            }
            // After every key that may take up a tool or open another photo.
            self.command_input_enter(ctx);
        }
    }

    /// Open-photo save failure to show in the status line once its own banner
    /// is not currently shown in the top bar (ignoring unrelated departed-photo
    /// failure banners on `Topic::Save`).
    pub(in crate::app) fn status_save_error(&self) -> Option<&str> {
        self.core
            .document
            .edit
            .save_state()
            .message()
            .filter(|err| {
                let banner = format!("Edits not saved: {err}");
                self.core
                    .messages
                    .shown_entry()
                    .is_none_or(|e| e.text != banner)
            })
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("status")
            .exact_size(STATUS_HEIGHT)
            .frame(status_frame(ui))
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    let display = format!(
                        "Display: {}",
                        crate::app::preferences::monitor::describe(
                            &self.view.monitor,
                            self.view.system_display.display()
                        )
                    );
                    // A save's failure stays said here once dismissed from the bar.
                    let save_error = self.status_save_error();
                    status_text(
                        ui,
                        save_error.unwrap_or(self.core.messages.quiet_line()),
                        self.core.messages.quiet_detail(),
                        Some(&display),
                    );
                    if !self.preview.status.is_empty() {
                        ui.separator();
                        ui.small(&self.preview.status);
                    }
                    // Slider Keys, while it is on in Develop.
                    if self.view.slider_keys.on && self.core.module == Module::Develop {
                        ui.separator();
                        ui.small("Slider Keys On")
                            .on_hover_text("Hold a slider's key and press the arrows · Shift+K");
                    }
                    if self.core.document.opened_from_copy() {
                        ui.separator();
                        ui.small(crate::app::worker::OpenedFrom::EDITABLE_PREVIEW)
                            .on_hover_text(crate::app::worker::OpenedFrom::EDITABLE_PREVIEW_DETAIL);
                    }
                    self.preview_progress(ui);
                    if !self.core.document.lightroom_notice.is_empty() {
                        ui.separator();
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(
                                    self.core
                                        .document
                                        .lightroom_notice
                                        .lines()
                                        .next()
                                        .unwrap_or(""),
                                )
                                .small(),
                            )
                            .truncate(),
                        )
                        .on_hover_text(&self.core.document.lightroom_notice);
                    }
                    if self.core.document.edit.save_state().is_protected() {
                        ui.separator();
                        ui.colored_label(
                        Color32::YELLOW,
                        egui::RichText::new(
                            "Saved edits protected; editing is temporary. Export or save a preset.",
                        )
                        .small(),
                    );
                    }
                });
            });
    }

    /// Library preview progress, right-aligned inside an existing status row
    /// so its appearance never changes the layout.
    fn preview_progress(&self, ui: &mut egui::Ui) {
        if let Some(library) = self.library_host_ref() {
            if library.preview_progress_active() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    library.preview_progress(ui);
                });
            }
            if library.availability.checking() && library.availability.checking_progress().is_none()
            {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(250));
            }
        }
    }
    /// The Library's filmstrip, the same panel as in the Library, with the
    /// photo open here highlighted.
    fn filmstrip(&mut self, ui: &mut egui::Ui) {
        let sync_targets = self.sync_target_count();
        let sync_blocked = self.sync_now_blocked(sync_targets, &self.sync_groups());
        let buttons = crate::app::develop::settings_transfer::TransferButtons {
            can_copy: !self.core.activity.is_busy(),
            can_paste: self.core.clipboard.is_some(),
            paste_targets: self.paste_target_count(),
            auto_sync: self.core.session.auto_sync,
            sync_targets,
            sync_blocked,
            scope_open: self.sync_scope.open,
            syncing: self.auto_sync_slow(),
        };
        // The indicator shows once a batch has run for a while.
        if self.auto_sync_busy() && !buttons.syncing {
            ui.ctx()
                .request_repaint_after(crate::app::develop::auto_sync::SLOW);
        }
        let current = self.core.document.catalog_photo;
        let modifiers = ui.input(|i| i.modifiers);
        let mut strip_outcome = None;
        if let Some(mut library) = self.library_host() {
            let strip = library.filmstrip_panel(
                ui,
                current,
                crate::app::library::Module::Develop,
                Some(buttons),
            );
            let selected = matches!(
                strip.pick,
                Some(crate::app::library::Pick::Show(id))
                    if library.develop_select(id, current, modifiers)
            );
            strip_outcome = Some((strip, selected));
        }
        self.filmstrip_magnifier_ui(ui);

        if let Some((strip, selected)) = strip_outcome {
            if let Some(anchor) = strip.scope_anchor {
                self.sync_scope_anchor(anchor);
            }
            if let Some(click) = strip.transfer {
                self.transfer_clicked(click);
                return;
            }
            // Cmd and Shift select, as in the Library, for Sync; otherwise a click
            // and Open in Develop show the photo.
            if selected {
                return;
            }
            if let Some(crate::app::library::Pick::Reference(id)) = strip.pick {
                self.set_reference(id);
                return;
            }
            if let Some(
                crate::app::library::Pick::Show(id) | crate::app::library::Pick::Develop(id),
            ) = strip.pick
                && Some(id) != current
                && !self.core.activity.is_busy()
            {
                self.develop_catalog_photo(id);
            }
        }
    }

    fn develop_side_panels(&mut self, ui: &mut egui::Ui) {
        // From the window's right edge: the slim rail, then the single right
        // panel holding the pinned scopes over either Edit sliders, the open
        // tool drawer, or Presets / Looks / History.
        // Activating a drawer tool via shortcut or command folds Presets /
        // Looks / History when the right panel is visible, just as clicking a
        // tool on the rail does, without wiping Tab restore while hidden.
        if self.panel_shown(WorkspacePanel::Right)
            && crate::app::develop::panels::inspector::has_drawer(self.view.tool())
            && self.panel_shown(WorkspacePanel::Presets)
        {
            self.fold_develop_tabs();
        }
        let show_tabs = self.develop_rail_edge(ui);
        let adjustments =
            self.panel_shown(WorkspacePanel::Right) && self.develop_adjustments_shown();
        self.cleanup_hidden_develop_tabs(show_tabs);
        if self.panel_shown(WorkspacePanel::Right) && (adjustments || show_tabs) {
            self.develop_right_panel(ui, show_tabs);
        }
    }
    pub(in crate::app) fn mask_list_can_float(&self) -> bool {
        self.core.lights == Lights::On
            && self.view.is(Tool::Mask)
            && self.view.compare == crate::app::develop::before_after::Compare::Off
            && self.panel_shown(WorkspacePanel::Right)
            && self.develop_adjustments_shown()
            && self.core.document.full().is_some()
            && !self.core.document.edit.recipe().masks.is_empty()
            && self.view.masking.palette_fits
    }

    fn develop_photo(&mut self, ui: &mut egui::Ui) {
        // The photo's backdrop reaches the panels around it, leaving the
        // photo a margin of its own color while keeping that margin interactive
        // for the backdrop menu and Crop's turn drags.
        let area = egui::CentralPanel::default()
            .frame(egui::Frame::new())
            .show(ui, |ui| {
                let area = ui.max_rect().shrink(PHOTO_MARGIN);
                let palette_fits = Self::mask_palette_fits(area);
                if self.view.masking.palette_fits != palette_fits {
                    self.view.masking.palette_fits = palette_fits;
                    ui.ctx().request_repaint();
                }
                if self.egui_views.floating_masks {
                    if self.mask_list_can_float() {
                        self.mask_palette(ui, area);
                    } else {
                        if !palette_fits && self.view.is(Tool::Mask) {
                            self.view.masking.keep_rename_through_docking(ui.ctx());
                        }
                        self.egui_views.floating_masks = false;
                        ui.ctx().request_repaint();
                    }
                }
                let response = self.viewport_ui_in(ui, PHOTO_MARGIN);
                if self.core.document.opened_from_copy() {
                    crate::app::develop::viewport::editable_preview_badge(ui, area);
                }
                response
            })
            .response
            .rect;
        self.drop_area = Some(area);
    }
    /// The Histogram, and under it the vectorscope, each when shown, above the
    /// panels that scroll, so both stay in view while editing; neither has a
    /// header to fold or pin it. Develop has no Navigator: the toolbar's zoom
    /// slider and the minimap over the photo do its work. Both share one card of
    /// their well's tone, padded as the panels' contents are, at the panel
    /// headers' side margins; with the vectorscope shown, the card's bottom edge
    /// resizes it. A right-click anywhere on the card that no scope takes for
    /// its own menu offers Show Histogram and Show Vectorscope; with neither
    /// shown, an empty band where the card was offers them.
    pub(in crate::app) fn scope_cards(&mut self, ui: &mut egui::Ui, enabled: bool) {
        let histogram = self.view.histogram_shown;
        if !histogram {
            // The readout falls back on the HDR histogram's master where no HDR
            // preview shows, so it is still measured while the histogram hides.
            let _ = self.histogram_source();
        }
        if !histogram && !self.view.vectorscope.shown {
            self.hidden_scopes_band(ui);
            return;
        }
        let palette = theme::palette(ui.ctx());
        // A Ui that senses clicks takes them beneath its contents, so the
        // histogram's and the vectorscope's own menus still win over them.
        let area = egui::UiBuilder::new().sense(egui::Sense::click());
        let scoped = ui.scope_builder(area, |ui| {
            egui::Frame::new()
                .fill(palette.tone(Tone::WELL))
                .corner_radius(design::radius::CARD)
                // Its graph lines up with the sections' contents below.
                .inner_margin(design::margin(design::inset::ADJUSTMENT_CONTENT, space::M))
                .outer_margin(egui::Margin {
                    left: 0,
                    right: 0,
                    top: space::S as i8,
                    bottom: 0,
                })
                .show(ui, |ui| {
                    let axis = histogram
                        .then(|| ui.add_enabled_ui(enabled, |ui| self.histogram_ui(ui)).inner)
                        .flatten();
                    self.view.vectorscope.shown.then(|| {
                        if histogram {
                            // Clear of the histogram's EXIF line so it reads
                            // as the histogram's caption and balances the gap
                            // below the card to the first section header.
                            ui.add_space(space::XL);
                        }
                        ui.add_enabled_ui(enabled, |ui| {
                            let (side, widest, marks) = self.vectorscope_ui(ui);
                            // The sample points' brightness under the
                            // histogram, drawn after the scope so they come
                            // from the colors it marked in this frame, and
                            // disabled with it.
                            if let Some(axis) = axis {
                                crate::app::develop::panels::vectorscope_panel::brightness_ticks(
                                    ui, axis, marks,
                                );
                            }
                            (side, widest)
                        })
                        .inner
                    })
                })
        });
        crate::app::ui::widgets::context_menu(&scoped.response, |ui| {
            crate::app::ui::widgets::menu_width(ui, 200.);
            self.scope_menu_items(ui);
        });
        let card = scoped.inner;
        if let Some((side, widest)) = card.inner {
            // The card's outer margin is only above it, so its response ends at
            // the card's painted bottom edge.
            self.vectorscope_resize_grip(ui, card.response.rect, side, widest);
        }
    }
    /// What is left of the scope card while both scopes hide: an empty band
    /// where its top was. Nothing is drawn, but a right-click there shows the
    /// scopes again, as it hid them, and a pointer that rests there is told so:
    /// Linux and Windows have no View menu to show them from.
    fn hidden_scopes_band(&mut self, ui: &mut egui::Ui) {
        let (_, response) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), space::S + design::size::ROW),
            egui::Sense::click(),
        );
        let response = response.on_hover_text("Right-click to show the histogram or vectorscope");
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "Hidden scopes")
        });
        crate::app::ui::widgets::context_menu(&response, |ui| {
            crate::app::ui::widgets::menu_width(ui, 200.);
            self.scope_menu_items(ui);
        });
    }
    pub(in crate::app) fn develop_right_panel(&mut self, ui: &mut egui::Ui, show_tabs: bool) {
        // Dark as the catalog's sidebar, around the lighter photo.
        let fill = theme::palette(ui.ctx()).tone(Tone::WINDOW);
        egui::Panel::right("adjustments")
            .default_size(ADJUSTMENTS_DEFAULT)
            .min_size(ADJUSTMENTS_MIN)
            .max_size(400.)
            .frame(egui::Frame::side_top_panel(ui.style()).fill(fill))
            .show(ui, |ui| {
                let enabled =
                    self.core.document.full().is_some() && !self.view.compare.before_only();
                self.scope_cards(ui, enabled);
                if show_tabs {
                    self.develop_tray_pane(ui);
                    return;
                }
                if crate::app::develop::panels::inspector::has_drawer(self.view.tool()) {
                    let _side = crate::app::ui::widgets::SectionSide::enter(
                        ui,
                        crate::app::ui::widgets::SectionGroup::DevelopRight,
                    );
                    // The drawers' labels are short: their controls take the room.
                    let _labels = crate::app::ui::widgets::LabelColumn::enter(
                        ui,
                        crate::app::develop::panels::inspector::DRAWER_LABEL_COLUMN,
                    );
                    if crate::app::develop::panels::inspector::drawer_scrolls_itself(
                        self.view.tool(),
                    ) {
                        ui.add_enabled_ui(enabled, |ui| {
                            self.with_peek(ui, |e, ui| e.tool_drawer(ui))
                        });
                    } else {
                        egui::ScrollArea::vertical()
                            .id_salt("tool-drawer")
                            .show(ui, |ui| {
                                ui.add_enabled_ui(enabled, |ui| {
                                    self.with_peek(ui, |e, ui| e.tool_drawer(ui))
                                });
                            });
                    }
                } else {
                    let cat = self.core.panels.edit_category;
                    let siblings: Vec<&str> = crate::model::panels::EditSection::ALL
                        .into_iter()
                        .filter(|s| s.category() == cat)
                        .map(crate::model::panels::EditSection::section_key)
                        .collect();
                    let _side = crate::app::ui::widgets::SectionSide::enter_scoped(
                        ui,
                        crate::app::ui::widgets::SectionGroup::DevelopRight,
                        cat.label(),
                        &siblings,
                    );
                    egui::ScrollArea::vertical()
                        .id_salt(("adjustments-scroll", cat))
                        .show(ui, |ui| {
                            ui.add_enabled_ui(enabled, |ui| {
                                self.with_peek(ui, |e, ui| e.controls(ui))
                            });
                        });
                }
            });
    }

    /// Whether quitting now would cut off work or could lose an edit: an export, Sync
    /// Settings, a folder change or a control output running, or an edit, Copy Name
    /// or metadata field not saved yet, pending, being saved or failed. A quit the
    /// close guard doesn't see (the Dock, logging out) then closes the window
    /// instead, so the guard saves first and asks if that fails: an earlier save
    /// succeeding says nothing of the next.
    pub(in crate::app) fn quitting_would_cut_off_work(&self) -> bool {
        self.closing_waits_for().is_some()
            || self.core.document.edit.save_state().needs_save()
            || self.core.autosave.busy()
            || self.core.autosave.has_failed()
            || self.library_host_ref().is_some_and(|l| l.has_drafts())
    }
    /// Saves the open edit once due, or wakes the app when it will be.
    fn save_when_due(&mut self, _ctx: &egui::Context) {
        self.save_when_due_at(self.now());
    }
    fn save_when_due_at(&mut self, now: std::time::Instant) {
        self.autosave_at(now);
        // For a quit the close guard doesn't see (the Dock, logging out).
        // Ask before quitting sends a Dock quit or a logout through the close
        // guard too, so it asks, and never past a question already open.
        crate::window_platform::quit::set_work_pending(
            self.quitting_would_cut_off_work() || self.core.close.confirm_quit(),
        );
    }
    /// Keep editing, in the pending work's window: the close is given up, and
    /// the next one asks again if Ask before quitting is on.
    pub(in crate::app) fn keep_editing(&mut self) {
        self.core.close.keep_editing();
    }

    /// Whether an import is what closing waits for, before anything else.
    fn only_importing(&self) -> bool {
        self.core.activity.is_importing()
            && self.closing_waits_for().as_deref() == Some(FILE_CHANGE)
    }

    /// Evaluates a host window-close event (`CloseRequested`) through the close
    /// guard, returning whether the host should allow closing or defer with a
    /// confirmation modal.
    pub(in crate::app) fn on_close_requested(
        &mut self,
        now: Instant,
    ) -> crate::app::shell::close::QuitDecision {
        use crate::app::shell::close::{CloseDecision, CloseOutcome, PendingModal, QuitDecision};
        match self.core.close.on_close_requested() {
            // Ask before quitting, when chosen: before the guard below saves anything.
            CloseDecision::AskQuit => QuitDecision::Defer(PendingModal::ConfirmQuit),
            CloseDecision::Evaluate { anyway } => {
                let until = now + crate::app::shell::exit::DEADLINE;
                // A file operation stops after the photo under way; closing
                // waits for it, or goes anyway, saving nothing while it holds
                // the catalog (the open edit was saved before it began, and the
                // journal leaves what it cut short to recovery). An import
                // stops and is waited for the same way, but photos are edited
                // while it runs: closing anyway saves the open edit.
                self.file_ops.stop();
                let outcome = if !anyway && self.closing_waits_for().is_some() {
                    CloseOutcome::WaitingForWork
                } else if anyway && self.core.activity.is_changing_files() {
                    CloseOutcome::Ready
                } else {
                    match self.flush_by(until) {
                        Flushed::Saved => CloseOutcome::Ready,
                        // Asked again once the import ends, it would only wait for
                        // that: the edit can be given up now instead.
                        Flushed::Late if anyway && self.only_importing() => {
                            CloseOutcome::SaveFailed
                        }
                        Flushed::Late => CloseOutcome::SaveLate,
                        Flushed::Failed => CloseOutcome::SaveFailed,
                    }
                };
                self.core.close.evaluate_decision(outcome, until)
            }
        }
    }

    /// Evaluates a host application-quit event (`QuitRequested`, such as Dock
    /// quit, Cmd+Q, or logout) through the same close guard as
    /// [`Self::on_close_requested`].
    #[allow(dead_code)]
    pub(in crate::app) fn on_quit_requested(
        &mut self,
        now: Instant,
    ) -> crate::app::shell::close::QuitDecision {
        self.on_close_requested(now)
    }

    /// Records the user's answer to `"Quit RAWmakase?"`, returning
    /// [`crate::app::shell::close::QuitDecision::ExitNow`] when the host should
    /// now close the window.
    pub(in crate::app) fn answer_quit_prompt(
        &mut self,
        quit: bool,
    ) -> Option<crate::app::shell::close::QuitDecision> {
        self.core
            .close
            .answer_quit(quit)
            .then_some(crate::app::shell::close::QuitDecision::ExitNow)
    }

    /// Cancels blocking work for the `"Close anyway"` / `"Cancel it and close"`
    /// / `"Stop sending and close"` modal action and tells the host to close.
    pub(in crate::app) fn close_anyway_from_pending_work(
        &mut self,
    ) -> crate::app::shell::close::QuitDecision {
        let waits_for = self.closing_waits_for();
        self.core.automation.cancel_outputs();
        self.cancel_merge_hdr();
        self.cancel_merge_pano();
        self.stop_all_deliveries();
        if let Some(library) = &mut self.core.library {
            library.cancel_sidecar_save();
        }
        // Only when it is Auto Sync that closing goes without: the
        // steps not written yet then stay on the open photo alone.
        // Behind other work, they are still written before closing.
        if waits_for.as_deref() == Some(AUTO_SYNC) {
            self.abandon_auto_sync();
        }
        self.core.close.request_close_anyway();
        crate::app::shell::close::QuitDecision::ExitNow
    }

    /// Drops unsaved edits and library drafts for the `"Close without saving"`
    /// modal action and tells the host to close.
    pub(in crate::app) fn close_without_saving_from_pending_work(
        &mut self,
    ) -> crate::app::shell::close::QuitDecision {
        self.core.document.edit.forget_unsaved_changes();
        self.core.autosave.abandon_unsaved();
        if let Some(mut library) = self.library_host() {
            library.discard_drafts();
        }
        self.core.close.close_without_saving();
        if self.only_importing() {
            // Asked for already, for the import.
            self.core.close.request_close_anyway();
        }
        crate::app::shell::close::QuitDecision::ExitNow
    }

    /// Polls whether the editor core wants the host to close the window now
    /// (for example after Restart to Update finished staging, File ▸ Close, or
    /// once blocking work and autosave finished while waiting to close).
    pub(in crate::app) fn poll_quit_decision(
        &mut self,
    ) -> Option<crate::app::shell::close::QuitDecision> {
        if self.core.close.take_host_close_request() {
            return Some(crate::app::shell::close::QuitDecision::ExitNow);
        }
        if self.core.close.is_waiting_for_work()
            && self.closing_waits_for().is_none()
            && !self.core.autosave.busy()
        {
            self.core.close.finish_waiting_for_work();
            return Some(crate::app::shell::close::QuitDecision::ExitNow);
        }
        // Close anyway during an import, whose save was late or failed and has
        // gone through since: nothing but the import is left, gone without.
        if self.core.close.is_confirming_work()
            && !self.core.close.is_waiting_for_work()
            && self.only_importing()
            && !self.core.autosave.busy()
            && !self.core.autosave.has_failed()
            && !self.core.document.edit.save_state().needs_save()
            && !self.library_host_ref().is_some_and(|l| l.has_drafts())
        {
            self.core.close.request_close_anyway();
            return Some(crate::app::shell::close::QuitDecision::ExitNow);
        }
        None
    }

    /// Translates any pending [`Self::poll_quit_decision`] into egui viewport
    /// commands.
    pub(in crate::app) fn apply_pending_quit_decision(&mut self, ctx: &egui::Context) {
        if let Some(decision) = self.poll_quit_decision() {
            apply_quit_decision(ctx, decision);
        }
    }

    pub(in crate::app) fn pending_work(&mut self, ctx: &egui::Context) {
        use crate::app::shell::close::PendingModal;
        // After this pass's edits, which `background` ran before.
        self.save_when_due(ctx);
        let closing = ctx.input(|i| i.viewport().close_requested());
        if closing {
            let decision = self.on_close_requested(Instant::now());
            apply_quit_decision(ctx, decision);
        }
        if self.core.close.pending_modal() == Some(PendingModal::ConfirmQuit)
            && let Some(quit) = crate::app::ui::widgets::confirm_modal(
                ctx,
                "confirm-quit",
                "Quit RAWmakase?",
                "Edits are saved before it closes.",
                true,
                &[("Cancel", false), ("Quit", true)],
                false,
            )
            && let Some(decision) = self.answer_quit_prompt(quit)
        {
            apply_quit_decision(ctx, decision);
        }
        self.apply_pending_quit_decision(ctx);
        if self.core.close.pending_modal() == Some(PendingModal::PendingWork) {
            // Close anyway during an import saves the open edit, which can fail or
            // take too long: then that is what is in the way, not the import.
            let waits_for = self.closing_waits_for();
            let unsaved = self.only_importing() && !self.core.close.is_waiting_for_work();
            let waits_for = waits_for.filter(|_| !unsaved);
            egui::Window::new("Work still pending").show(ctx, |ui| {
                ui.label(if let Some(work) = &waits_for {
                    format!("Wait for {work} to finish before closing.")
                } else if self.core.autosave.busy() {
                    "Edits are still being saved: the catalog is not answering. Wait, or \
                     close without saving."
                        .into()
                } else {
                    "Edits could not be saved. Retry or save a preset before closing.".into()
                });
                if ui.button("Keep editing").clicked() {
                    self.keep_editing();
                }
                // What only runs without its own way to stop it: closing anyway
                // must stay possible should it stall on a network share.
                let anyway = match waits_for.as_deref() {
                    Some(OUTPUT | MERGE_HDR | MERGE_PANO | SIDECAR_SAVE) => {
                        Some("Cancel it and close")
                    }
                    Some(FOLDER_CHANGE | FILE_CHANGE | AUTO_SYNC) => Some("Close anyway"),
                    Some(SENDING) => Some("Stop sending and close"),
                    _ => None,
                };
                if let Some(label) = anyway
                    && ui.button(label).clicked()
                {
                    let decision = self.close_anyway_from_pending_work();
                    apply_quit_decision(ctx, decision);
                }
                if waits_for.is_none() && ui.button("Close without saving").clicked() {
                    let decision = self.close_without_saving_from_pending_work();
                    apply_quit_decision(ctx, decision);
                }
            });
        }
        if ctx.input(|i| !i.raw.hovered_files.is_empty())
            && !self.core.activity.is_busy()
            && !self.core.activity.is_importing()
        {
            let catalog = self
                .core
                .library
                .as_ref()
                .map(|l| l.session.catalog().location().name());
            let area = self.drop_area.unwrap_or_else(|| ctx.content_rect());
            drop_overlay(ctx, area, catalog.as_deref());
        }
        let dropped: Vec<std::path::PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_path_buf())
                .collect()
        });
        if !dropped.is_empty() {
            self.dropped(dropped);
        }
    }
}

impl Editor {
    /// Lightroom's Rotate Left, Rotate Right and Reset Crop in Develop: the Crop
    /// panel's buttons, each press in order a History step of its own. Run as
    /// [`Editor::develop_key_steps`] runs, last in the frame and outside its edit
    /// frame, on the photo the frame ends on once it is ready. Not while a drag,
    /// wheel scroll or dial turn is under way: a crop drag sets the crop from
    /// where it started.
    fn develop_rotate_keys(&mut self, ctx: &egui::Context) {
        use crate::model::orientation::QuarterTurn;
        use bindings as b;
        let held =
            ctx.input(|i| i.pointer.any_down()) || self.core.document.edit.history().in_gesture();
        if held || !self.basic_keys_ready(ctx) {
            return;
        }
        let keys = self.keys(ctx);
        // A turn, or `None` for a Reset.
        let mut edits = Vec::new();
        for press in keys.presses() {
            let edit = if keys.is(&press, &b::ROTATE_LEFT) {
                Some(QuarterTurn::Left)
            } else if keys.is(&press, &b::ROTATE_RIGHT) {
                Some(QuarterTurn::Right)
            } else if keys.is(&press, &b::RESET_CROP) {
                None
            } else {
                continue;
            };
            keys.take_press(&press);
            edits.push(edit);
        }
        for edit in edits {
            self.change_edit(None, |r| match edit {
                Some(turn) => crate::model::orientation::turn(r, turn),
                None => crate::model::orientation::reset_crop(r),
            });
        }
    }
}

/// The frame's presses of `left` and `right`, taken, as the quarter turns they ask
/// for in the order they came.
fn quarter_turns(
    keys: &FrameKeys,
    left: &crate::app::shell::keymap::Binding,
    right: &crate::app::shell::keymap::Binding,
) -> Vec<crate::model::orientation::QuarterTurn> {
    use crate::model::orientation::QuarterTurn;
    let mut turns = Vec::new();
    for press in keys.presses() {
        let turn = if keys.is(&press, left) {
            QuarterTurn::Left
        } else if keys.is(&press, right) {
            QuarterTurn::Right
        } else {
            continue;
        };
        keys.take_press(&press);
        turns.push(turn);
    }
    turns
}

/// egui-winit reads Cmd+C, Cmd+V and Cmd+X with any other modifier as the
/// clipboard's Copy, Paste and Cut and drops the key, so Shift+Cmd+C (Copy
/// Settings), Shift+Cmd+V (Paste Settings), Option+Cmd+V (Paste from Previous)
/// and a user's Cmd+Alt+X never reach the shortcuts. Their keys go back in
/// after the clipboard events, which text fields still take. With no text on
/// the system clipboard (an image, a file, nothing) there is no Paste: the
/// key comes through as a key.
pub(in crate::app) fn clipboard_shortcut_keys(ctx: &egui::Context, input: &mut egui::RawInput) {
    clipboard_shortcut_keys_on(ctx, input, crate::app::shell::keymap::rules::Os::CURRENT);
}
/// [`clipboard_shortcut_keys`] as on `os`. On Windows a Cut with Shift may
/// have come from Ctrl+Shift+Delete, which egui-winit sends as the same Cut, so
/// only a Cut without Shift is X there (see
/// [`crate::app::shell::keymap::rules::windows_clipboard`]).
fn clipboard_shortcut_keys_on(
    ctx: &egui::Context,
    input: &mut egui::RawInput,
    os: crate::app::shell::keymap::rules::Os,
) {
    use crate::app::shell::keymap::rules::Os;
    let mut modifiers = ctx.input(|i| i.modifiers);
    let mut events = Vec::with_capacity(input.events.len());
    for event in input.events.drain(..) {
        let key = match &event {
            egui::Event::ModifiersChanged(changed) => {
                modifiers = *changed;
                None
            }
            egui::Event::Copy => Some(egui::Key::C),
            egui::Event::Paste(_) => Some(egui::Key::V),
            egui::Event::Cut if os != Os::Windows || !modifiers.shift => Some(egui::Key::X),
            _ => None,
        };
        events.push(event);
        if let Some(key) = key
            && modifiers.command
            && (modifiers.shift || modifiers.alt)
        {
            events.push(egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            });
        }
    }
    input.events = events;
}
/// What dropping files onto the window does, shown while they are dragged
/// over it: the main `area` becomes the drop zone, drawn over whatever it
/// showed; the side panels stay as they are.
fn drop_overlay(ctx: &egui::Context, area: egui::Rect, catalog: Option<&str>) {
    let palette = theme::palette(ctx);
    let painter = ctx
        .layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("drop-overlay"),
        ))
        .with_clip_rect(area);
    painter.rect_filled(area, 0., palette.tone(Tone::WINDOW));
    // A dashed outline inset from the area's edges.
    let zone = area.shrink(16.);
    let stroke = egui::Stroke::new(1.5, palette.accent());
    for (from, to) in [
        (zone.left_top(), zone.right_top()),
        (zone.right_top(), zone.right_bottom()),
        (zone.right_bottom(), zone.left_bottom()),
        (zone.left_bottom(), zone.left_top()),
    ] {
        painter.extend(egui::Shape::dashed_line(&[from, to], stroke, 8., 6.));
    }
    let (title, detail) = match catalog {
        Some(name) => (
            format!("Drop to add to {name}"),
            "Folders come with their subfolders. Photos stay where they are.",
        ),
        None => (
            "Drop a catalog to open it".to_string(),
            "RAWmakase catalogs end in .rawmakase.",
        ),
    };
    let c = zone.center();
    painter.circle_filled(
        c - Vec2::new(0., 44.),
        34.,
        palette.accent().gamma_multiply(0.18),
    );
    crate::app::ui::icons::paint_at(
        &painter,
        crate::app::ui::icons::Icon::FolderPlus,
        c - Vec2::new(0., 44.),
        30.,
        palette.accent(),
    );
    painter.text(
        c + Vec2::new(0., 16.),
        egui::Align2::CENTER_CENTER,
        title,
        egui::FontId::proportional(text::HERO),
        palette.tone(Tone::STRONG),
    );
    painter.text(
        c + Vec2::new(0., 44.),
        egui::Align2::CENTER_CENTER,
        detail,
        egui::FontId::proportional(text::BODY),
        palette.tone(Tone::SECONDARY),
    );
}

/// Open Recent's rows, and the catalog clicked. Each row is its catalog's
/// wherever it is in the list, so a click begun on one catalog never opens
/// another that took its place.
pub(in crate::app) fn recent_rows(
    ui: &mut egui::Ui,
    recent: &[crate::app::preferences::recent_catalogs::RecentCatalog],
) -> Option<std::path::PathBuf> {
    let mut chosen = None;
    for catalog in recent {
        let id = ui.id().with(&catalog.path);
        let (rect, _) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), MENU_ROW),
            egui::Sense::hover(),
        );
        let response = ui.interact(rect, id, egui::Sense::click());
        let icon = crate::app::ui::icons::Icon::Folder;
        if finish_menu_row(ui, response, icon, &catalog.label, true)
            .on_hover_text(crate::app::ui::widgets::pretty_path(&catalog.path))
            .clicked()
        {
            chosen = Some(catalog.path.clone());
        }
    }
    chosen
}
/// The height of a [`menu_row`].
const MENU_ROW: f32 = 26.;
/// A row of a menu: an icon in its column, then the label; the whole row
/// highlights and takes the click.
fn menu_row(
    ui: &mut egui::Ui,
    icon: crate::app::ui::icons::Icon,
    label: &str,
    enabled: bool,
) -> egui::Response {
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let size = Vec2::new(ui.available_width(), MENU_ROW);
    let (_, response) = ui.allocate_exact_size(size, sense);
    finish_menu_row(ui, response, icon, label, enabled)
}
/// Names and paints the [`menu_row`] `response` is for.
fn finish_menu_row(
    ui: &egui::Ui,
    response: egui::Response,
    icon: crate::app::ui::icons::Icon,
    label: &str,
    enabled: bool,
) -> egui::Response {
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    let lit = response.hovered();
    paint_menu_row(ui, response.rect, icon, label, enabled, lit, 0.);
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}
/// A [`menu_row`] that opens `add` as a submenu, with a chevron at its end;
/// it stays highlighted while the submenu is open.
fn submenu_row(
    ui: &mut egui::Ui,
    icon: crate::app::ui::icons::Icon,
    label: &str,
    enabled: bool,
    add: impl FnOnce(&mut egui::Ui),
) {
    const CHEVRON: f32 = 12.;
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), MENU_ROW), sense);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    let open = enabled
        && egui::containers::menu::SubMenu::new()
            .show(ui, &response, add)
            .is_some();
    let lit = open || response.hovered();
    paint_menu_row(ui, rect, icon, label, enabled, lit, CHEVRON + space::S);
    crate::app::ui::icons::paint_at(
        ui.painter(),
        crate::app::ui::icons::Icon::ChevronRight,
        egui::pos2(rect.right() - space::L - CHEVRON / 2., rect.center().y),
        CHEVRON,
        theme::palette(ui.ctx()).tone(if enabled {
            Tone::SECONDARY
        } else {
            Tone::OUTLINE_STRONG
        }),
    );
}
/// Paints a [`menu_row`] in `rect`, its label cut short with an ellipsis where
/// it would reach the row's last `trailing` points.
fn paint_menu_row(
    ui: &egui::Ui,
    rect: Rect,
    icon: crate::app::ui::icons::Icon,
    label: &str,
    enabled: bool,
    lit: bool,
    trailing: f32,
) {
    let palette = theme::palette(ui.ctx());
    let hovered = enabled && lit;
    if hovered {
        ui.painter().rect_filled(
            rect.shrink2(Vec2::new(4., 1.)),
            5.,
            palette.tone(Tone::OUTLINE),
        );
    }
    let color = match (enabled, hovered) {
        (false, _) => palette.tone(Tone::DISABLED),
        (true, true) => palette.tone(Tone::BRIGHT),
        (true, false) => palette.tone(Tone::SOFT),
    };
    let y = rect.center().y;
    crate::app::ui::icons::paint_at(
        ui.painter(),
        icon,
        egui::pos2(rect.left() + 20., y),
        15.,
        if enabled {
            palette.tone(Tone::SECONDARY)
        } else {
            palette.tone(Tone::OUTLINE_STRONG)
        },
    );
    let mut job = egui::text::LayoutJob::simple_singleline(
        label.to_owned(),
        egui::FontId::proportional(text::BODY),
        color,
    );
    job.wrap =
        egui::text::TextWrapping::truncate_at_width(rect.width() - 40. - space::L - trailing);
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        egui::pos2(rect.left() + 40., y - galley.size().y / 2.),
        galley,
        color,
    );
}
/// A quiet full-width-split button in the catalog sidebar's footer
/// (`Import…` and `Export…`): icon and label centred together.
fn sidebar_footer_button(
    ui: &mut egui::Ui,
    label: &str,
    icon: crate::app::ui::icons::Icon,
    width: f32,
    enabled: bool,
) -> egui::Response {
    let palette = theme::palette(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(width, size::FIELD),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    let hovered = enabled && response.hovered();
    let pressed = enabled && response.is_pointer_button_down_on();
    let (fill, stroke, ink) = if !enabled {
        (Tone::BAR, Tone::CARD, Tone::DISABLED)
    } else if pressed {
        (Tone::HOVER, Tone::PRESSED, Tone::STRONG)
    } else if hovered {
        (Tone::RAISED, Tone::PRESSED, Tone::STRONG)
    } else {
        (Tone::CARD, Tone::OUTLINE, Tone::TEXT)
    };
    ui.painter().rect(
        rect,
        radius::CONTROL,
        palette.tone(fill),
        egui::Stroke::new(space::HAIR, palette.tone(stroke)),
        egui::StrokeKind::Inside,
    );
    let color = palette.tone(ink);
    let galley =
        ui.painter()
            .layout_no_wrap(label.into(), egui::FontId::proportional(text::LABEL), color);
    let icon_size = 13.;
    let gap = space::XS;
    let content = icon_size + gap + galley.size().x;
    let left = rect.center().x - content / 2.;
    crate::app::ui::icons::paint_at(
        ui.painter(),
        icon,
        Pos2::new(left + icon_size / 2., rect.center().y),
        icon_size,
        color,
    );
    ui.painter().galley(
        Pos2::new(
            left + icon_size + gap,
            rect.center().y - galley.size().y / 2.,
        ),
        galley,
        color,
    );
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}
/// A hairline between a menu's groups.
fn menu_separator(ui: &mut egui::Ui) {
    ui.add_space(space::XS);
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.), egui::Sense::hover());
    ui.painter().rect_filled(
        rect.shrink2(Vec2::new(10., 0.)),
        0.,
        theme::palette(ui.ctx()).tone(Tone::OUTLINE),
    );
    ui.add_space(space::XS);
}

/// The photo's backdrop around it in Develop and the Library's views.
pub(in crate::app) const PHOTO_MARGIN: f32 = inset::STAGE;

/// The status line's height, its text centred in it.
const STATUS_HEIGHT: f32 = 26.;
/// The status line's frame: the panels' fill, inset at the sides by the
/// stage's inset, so its text lines up with the photo in every module.
fn status_frame(ui: &egui::Ui) -> egui::Frame {
    egui::Frame::side_top_panel(ui.style()).inner_margin(design::margin(inset::STAGE, 0.))
}

/// The side panels' narrowest widths, no less than their contents need: a
/// panel dragged narrower is painted only that wide but laid out as wide as
/// its contents, leaving a strip of the window's black between. Every side
/// panel fits down to 224 points.
#[cfg(test)]
pub(in crate::app) const PRESETS_MIN: f32 = 224.;
pub(in crate::app) const ADJUSTMENTS_MIN: f32 = 224.;
/// The single right panel's width until the user drags it.
pub(in crate::app) const ADJUSTMENTS_DEFAULT: f32 = 330.;
pub(in crate::app) const LIBRARY_SIDEBAR_MIN: f32 = 224.;
pub(in crate::app) const LIBRARY_INFO_MIN: f32 = 224.;

/// The workspace bar's height; on macOS the traffic lights sit on its centre.
pub(in crate::app) const BAR_HEIGHT: f32 = 44.;

/// With the chrome hidden the window has no bar to drag by. This keeps a grab
/// beside the traffic lights, the size of their inset, so the window still
/// moves while almost all of the photo stays its own. Drawn after the photo,
/// whose view takes every click in its area, so the corner is the window's.
fn title_bar_pad(ui: &mut egui::Ui) {
    let corner = ui.max_rect().min;
    let width = fastframe_titlebar::footprint(ui.ctx(), BAR_HEIGHT).left + 24.;
    crate::window_platform::titlebar::drag(
        ui,
        egui::Rect::from_min_size(corner, egui::Vec2::new(width, BAR_HEIGHT)),
    );
}
/// A status line showing `text`, with `detail` (a Library summary's items)
/// or else `hover` on hover.
fn status_text(ui: &mut egui::Ui, text: &str, detail: Option<&str>, hover: Option<&str>) {
    let shown = ui.small(text);
    if let Some(hover) = detail.or(hover) {
        shown.on_hover_text(hover);
    }
}

/// Whether the Library's layout (thumbnail size, search) may still be changing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum LayoutEdit {
    /// A drag or typing is under way: kept once it ends.
    Changing,
    Settled,
}

/// How long a window reopened maximized waits for the window manager to maximize
/// it before its state is saved again: until then it shows unmaximized on X11.
const MAXIMIZE_GRACE: f64 = 2.;

/// Reopening the window maximized, as it was left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) enum RestoreMaximized {
    /// The window manager is to be asked on the first frame.
    Pending,
    /// Asked; the window's state is kept until it is maximized or `until` (egui
    /// time) passes, so the frames before don't save it unmaximized.
    Asked {
        until: f64,
    },
    Done,
}

/// Captures a [`crate::app::shell::host::HostState`] snapshot from an egui context.
pub(in crate::app) fn host_state_from_ctx(
    ctx: &egui::Context,
    visible: bool,
) -> crate::app::shell::host::HostState {
    let (focused, pointer_down, closing) = ctx.input(|i| {
        (
            i.raw.focused,
            // Keep pointer-held gestures alive until after this pass's widgets
            // process pointer-up (and any same-frame Escape or final drag delta).
            // `Editor::draw` ticks gestures again at the end of the pass with the
            // actual `primary_down()` state.
            i.pointer.primary_down() || i.pointer.primary_released(),
            i.viewport().close_requested(),
        )
    });
    crate::app::shell::host::HostState {
        now: std::time::Instant::now(),
        visible,
        focused,
        pointer_down,
        text_focused: ctx.text_edit_focused(),
        closing,
    }
}

/// Applies a [`crate::app::shell::host::TickSchedule`] returned by [`Editor::tick`]
/// to an egui context. `immediate: true` schedules the next display frame (never
/// spinning synchronously).
pub(in crate::app) fn apply_tick_schedule(
    ctx: &egui::Context,
    schedule: crate::app::shell::host::TickSchedule,
) {
    if schedule.immediate {
        ctx.request_repaint();
    } else if let Some(after) = schedule.next_deadline {
        ctx.request_repaint_after(after);
    }
}

/// Translates a core [`crate::app::shell::close::QuitDecision`] into egui
/// viewport commands.
fn apply_quit_decision(ctx: &egui::Context, decision: crate::app::shell::close::QuitDecision) {
    match decision {
        crate::app::shell::close::QuitDecision::Allow => {}
        crate::app::shell::close::QuitDecision::Defer(_) => refuse_close(ctx),
        crate::app::shell::close::QuitDecision::ExitNow => {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

/// Keeps the window open for the "Work still pending" question, and shows it: Quit
/// from the app menu (Cmd-Q) reaches a minimized window, where the question would
/// stay hidden until the window was restored. Quit from the Dock reaches it too while
/// work is pending (`window_platform::quit`).
fn refuse_close(ctx: &egui::Context) {
    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
    if ctx.input(|i| i.viewport().minimized == Some(true)) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }
}

/// The Library's Paste button's hover text: its keys, or why it is off.
fn paste_hover(copied: bool, targets: usize) -> String {
    let keys = if cfg!(target_os = "macos") {
        "⇧⌘V"
    } else {
        "Ctrl+Shift+V"
    };
    match (copied, targets) {
        (false, _) => "Copy settings in Develop first".into(),
        (true, 0) => "Select the photos to paste to".into(),
        (true, 1) => format!("Paste settings · {keys}"),
        (true, n) => format!("Paste settings to {n} photos · {keys}"),
    }
}
/// The Library's Sync Settings… button's hover text: its keys.
fn sync_hover() -> String {
    let keys = if cfg!(target_os = "macos") {
        "⇧⌘S"
    } else {
        "Ctrl+Shift+S"
    };
    format!("Sync Scope · {keys}")
}

#[cfg(test)]
mod tests {
    use super::refuse_close;
    use eframe::egui::{self, ViewportCommand, ViewportId, ViewportInfo};

    fn commands(minimized: bool) -> Vec<ViewportCommand> {
        let ctx = egui::Context::default();
        let mut input = egui::RawInput::default();
        input.viewports.insert(
            ViewportId::ROOT,
            ViewportInfo {
                minimized: Some(minimized),
                ..Default::default()
            },
        );
        let mut output = ctx.run_ui(input, |ui| refuse_close(ui.ctx()));
        output.textures_delta.clear();
        // egui sets the theme on a first frame; only the window commands matter here.
        output.viewport_output[&ViewportId::ROOT]
            .commands
            .iter()
            .filter(|c| !matches!(c, ViewportCommand::SetTheme(_)))
            .cloned()
            .collect()
    }

    #[test]
    fn a_refused_close_shows_a_minimized_window_for_its_question() {
        assert_eq!(
            commands(true),
            [
                ViewportCommand::CancelClose,
                ViewportCommand::Minimized(false),
                ViewportCommand::Focus
            ]
        );
        assert_eq!(commands(false), [ViewportCommand::CancelClose]);
    }

    #[test]
    fn an_unsaved_or_failed_edit_is_work_a_quit_would_cut_off() {
        let ctx = egui::Context::default();
        let mut editor = crate::app::Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        assert!(!editor.quitting_would_cut_off_work());
        // Not saved yet: its first save may fail, so the close guard saves it.
        editor.core.document.edit.save_state_mut().mark_changed();
        assert!(editor.quitting_would_cut_off_work());
        // Being saved in the background: the guard waits for the result.
        editor.core.document.edit.save_state_mut().saving();
        assert!(editor.quitting_would_cut_off_work());
        editor
            .core
            .document
            .edit
            .save_state_mut()
            .failed("disk full".into());
        assert!(editor.quitting_would_cut_off_work());
        editor.core.document.edit.save_state_mut().saved();
        assert!(!editor.quitting_would_cut_off_work());
    }

    #[test]
    fn tick_drains_schedule_and_advances_autosave_deadline_deterministically() {
        use crate::app::shell::host::HostState;
        use std::time::{Duration, Instant};

        let ctx = egui::Context::default();
        let mut editor = crate::app::Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        let t0 = Instant::now();
        editor.schedule_frame();
        editor
            .core
            .document
            .edit
            .save_state_mut()
            .mark_changed_at(t0);

        let first = editor.tick(HostState::occluded(t0 + Duration::from_millis(100)));
        assert!(first.immediate, "accumulated frame request should drain");
        let deadline = first
            .next_deadline
            .expect("pending autosave should report a next deadline");
        assert!(
            deadline >= Duration::from_millis(500) && deadline <= Duration::from_millis(520),
            "expected ~510ms remaining settle + margin, got {deadline:?}"
        );

        // Once settled past 600ms, tick no longer asks for a frame or autosave wait.
        let after = editor.tick(HostState::visible_at(t0 + Duration::from_millis(700)));
        assert!(!after.immediate);
        assert!(
            after.next_deadline.is_none()
                || after.next_deadline.unwrap() > Duration::from_millis(500),
            "unexpected deadline after settle: {after:?}"
        );
    }
}

/// Turns the window's full screen on, or off when it is on.
pub(in crate::app) fn toggle_fullscreen(ctx: &egui::Context) {
    let on = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!on));
}

#[cfg(test)]
#[path = "workspace_editor_tests.rs"]
mod editor_tests;

#[cfg(test)]
#[path = "keys_editor_tests.rs"]
mod keys_editor_tests;

// The keyboard pins build a small catalog for nearly every case, and on Windows
// they took the CI job past its hour. They drive the editor with egui's own key
// events, so they check the same dispatch on every platform, and run on Linux
// and macOS. Windows' own key handling keeps tests that run there
// (`keymap::rules`); the clipboard hook's test, gated here, checks Windows' Cut
// from the other platforms, as it takes the platform as an argument.
#[cfg(all(test, not(target_os = "windows")))]
#[path = "keymap_pins_harness.rs"]
mod keymap_pins_harness;

#[cfg(all(test, not(target_os = "windows")))]
#[path = "keymap_pins_editor_tests.rs"]
mod keymap_pins_editor_tests;

#[cfg(all(test, not(target_os = "windows")))]
#[path = "keymap_editor_tests.rs"]
mod keymap_editor_tests;

#[cfg(all(test, not(target_os = "windows")))]
#[path = "menu_pins_editor_tests.rs"]
mod menu_pins_editor_tests;
