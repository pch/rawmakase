//! Build Standard-Sized Previews orchestration and progress bar UI (worker and
//! queue state live in [`super::preview_build_worker`]).
use super::people::placing;
use super::preview_build_worker::Op;
#[cfg(test)]
use super::preview_build_worker::{
    Builder, Item, JPEG_LIMIT, Outcome, build_one, develop, identity, item_recipe, needs_full,
    render,
};
#[cfg(not(test))]
use super::preview_build_worker::{Builder, Item, Outcome};
pub(in crate::app) use super::preview_build_worker::{
    DISCARD_CHOICES, PreviewBuilds, Progress, Queued, STANDARD_SIZES, StandardPreviewSize,
    converts_a_negative, has_edit,
};
use crate::app::Editor;
use crate::app::library::compare::{Framing, OneToOne};
use crate::app::ui::design::{Tone, radius, text};
use crate::app::ui::theme;
use crate::app::ui::widgets::plural;
use crate::camera_data::Demosaic;
#[cfg(test)]
use crate::camera_data::Metadata;
#[cfg(test)]
use crate::catalog::preview_cache::PreviewCache;
use crate::catalog::preview_cache::PreviewKind;
use crate::catalog::{CatalogLocation, PhotoId};
#[cfg(test)]
use crate::develop::ExportBackend;
use crate::edits::EditRecord;
#[cfg(test)]
use crate::model::recipe::Recipe;
use crate::raw_defaults::DevelopDefaults;
#[cfg(test)]
use crate::session::DEFAULT_STANDARD_SIZE;

/// Computes the stored preview identity for `record`, folding in the resolved
/// extension filter cache tag whenever the stored recipe uses filters (working
/// offline without touching the original photo file on disk).
pub(in crate::app) fn preview_identity(
    record: &EditRecord,
    defaults: &DevelopDefaults,
    profiles: &str,
    demosaic: Demosaic,
    filters: &crate::app::extensions::filters::FilterHost,
    sdr_rendition: crate::model::hdr::SdrRenditionMode,
) -> String {
    let filter_tag = record
        .stored_recipe()
        .ok()
        .flatten()
        .filter(|r| r.has_filters())
        .map(|r| filters.resolve(&r).cache_key());
    crate::app::library::preview_build_worker::identity_with_options(
        record,
        defaults,
        profiles,
        demosaic,
        filter_tag,
        sdr_rendition,
    )
}
use eframe::egui::{self, Color32, Sense, Vec2};
#[cfg(test)]
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::mpsc::TryRecvError;
#[cfg(test)]
use std::sync::{Arc, Mutex, atomic::AtomicBool};

impl Editor {
    /// Build Standard-Sized Previews (or 1:1) for `ids`: each available RAW with
    /// its edit as the catalog has it now, the open photo's saved first. Offline
    /// photos and other files are skipped and counted; fresh previews are found
    /// by the worker and cost nothing.
    pub(in crate::app) fn build_previews(
        &mut self,
        ids: &[PhotoId],
        kind: PreviewKind,
    ) -> Result<Queued, String> {
        if self.core.library.is_none() {
            return Err("No catalog is open".into());
        }
        if (self
            .core
            .document
            .catalog_photo
            .is_some_and(|open| ids.contains(&open))
            || ids.iter().any(|&id| self.core.has_unsaved_autosave_for(id)))
            // Unsaved, the build would show the photo's edit as last saved.
            && !self.flush()
        {
            return Err(format!(
                "the open photo's edit could not be saved: {}",
                self.core.messages.line()
            ));
        }
        let (items, skipped) = self.build_items(ids, kind)?;
        let catalog = self
            .core
            .library
            .as_ref()
            .expect("checked above")
            .session
            .catalog()
            .location()
            .clone();
        let intent = items
            .iter()
            .map(|item| (item.photo, item.path.clone()))
            .collect();
        let builder = self.catalog_builder(&catalog);
        builder.maintain(Op::RecordIntent(catalog, intent, kind));
        let queued = builder.submit(items);
        Ok(Queued { queued, skipped })
    }

    /// The builder, for builds in `catalog`; those of another catalog are cancelled.
    fn catalog_builder(&mut self, catalog: &CatalogLocation) -> &Builder {
        let wake = self.core.wake.clone();
        let builds = &mut self.core.preview_builds;
        if builds.catalog.as_ref() != Some(catalog) {
            if let Some(builder) = &builds.builder {
                builder.cancel();
            }
            builds.catalog = Some(catalog.clone());
        }
        builds.builder(&wake)
    }

    /// What building `ids` would capture now: an item per known-online RAW or edited
    /// JPEG, PNG, TIFF, WebP, AVIF, HEIF or JPEG XL, and how many others were skipped.
    fn build_items(
        &self,
        ids: &[PhotoId],
        kind: PreviewKind,
    ) -> Result<(Vec<Item>, usize), String> {
        let Some(library) = &self.core.library else {
            return Err("No catalog is open".into());
        };
        let catalog = library.session.catalog().location().clone();
        let mut chosen = Vec::new();
        let mut skipped = 0;
        for &id in ids {
            match library.photo(id) {
                Some(photo) if library.export_refusal(id).is_none() => {
                    let name = format!(
                        "{}{}",
                        photo.filename,
                        crate::app::library::copy_suffix(photo)
                    );
                    chosen.push((id, name, photo.path.clone()));
                }
                Some(_) => skipped += 1,
                None => {}
            }
        }
        let photo_ids: Vec<PhotoId> = chosen.iter().map(|(id, ..)| *id).collect();
        let records = library
            .session
            .catalog()
            .photo_records(&photo_ids)
            .map_err(|e| format!("The catalog could not be read: {e:#}"))?;
        let edge = self.core.preview_builds.edge(kind);
        let mut items = Vec::with_capacity(chosen.len());
        let libraries = self.core.libraries.clone();
        for ((photo, name, path), record) in chosen.into_iter().zip(records) {
            let edited = has_edit(&record.edit);
            // A JPEG, PNG, TIFF, WebP, AVIF, HEIF or JPEG XL without an edit is its own
            // preview.
            if !edited && !crate::storage::is_raw(&path) {
                skipped += 1;
                continue;
            }
            let filters = match record.edit.stored_recipe() {
                Ok(Some(r)) if r.has_filters() => Some(self.core.extensions.filters.resolve(&r)),
                Ok(_) => None,
                Err(_) => {
                    skipped += 1;
                    continue;
                }
            };
            let filter_tag = filters.as_ref().map(|f| f.cache_key());
            let sdr_rendition = self.core.session.sdr_rendition;
            items.push(Item {
                catalog: catalog.clone(),
                photo,
                name,
                identity: crate::app::library::preview_build_worker::identity_with_options(
                    &record.edit,
                    self.core.raw_defaults(),
                    self.core.profile_library(),
                    self.core.session.demosaic,
                    filter_tag,
                    sdr_rendition,
                ),
                ticket: edited.then(|| library.edited_ticket(photo)).flatten(),
                record: record.edit,
                path,
                defaults: self.core.raw_defaults().clone(),
                demosaic: self.core.session.demosaic,
                decode_cache: self.core.libraries.decoded.clone(),
                libraries: libraries.clone(),
                kind,
                edge,
                asked: true,
                filters,
                sdr_rendition,
            });
        }
        Ok((items, skipped))
    }

    /// Edits of `ids` were saved: the photos whose previews were asked for, and
    /// are no longer fresh, are built again with their new edits.
    pub(in crate::app) fn refresh_previews(&mut self, ids: &[PhotoId]) {
        self.refresh(ids, false);
    }

    /// Develop left `ids`, each with an edit: the stale previews asked for
    /// are built again, as [`Self::refresh_previews`] does, and a Standard
    /// preview of each is built unasked when none is stored at its edit. The magnifier
    /// and Develop's stand-in then show the edit, not the camera's preview,
    /// of a photo that was just open.
    pub(in crate::app) fn refresh_left_previews(&mut self, ids: &[PhotoId]) {
        self.refresh(ids, true);
    }

    fn refresh(&mut self, ids: &[PhotoId], left: bool) {
        let Some(library) = &self.core.library else {
            return;
        };
        let catalog = library.session.catalog().location().clone();
        let mut items = Vec::new();
        for kind in PreviewKind::ALL {
            match self.build_items(ids, kind) {
                Ok((more, _)) => items.extend(more),
                Err(_) => return,
            }
        }
        if !items.is_empty() {
            self.catalog_builder(&catalog)
                .maintain(Op::Refresh { items, left });
        }
    }

    /// The photos `build_previews` acts on, as Export: the Library's selection,
    /// or in Develop the Filmstrip's when the open photo is part of it, else the
    /// open photo.
    pub(in crate::app) fn preview_command_scope(&self) -> Vec<PhotoId> {
        let open = self.core.document.catalog_photo;
        match &self.core.library {
            Some(l) if self.core.module == crate::app::Module::Library => l.selected_photos(),
            Some(l) => match open {
                Some(open) if l.is_selected(open) => l.selected_photos(),
                Some(open) => vec![open],
                None => Vec::new(),
            },
            None => Vec::new(),
        }
    }

    /// The thumbnail menu's Build Standard-Sized Previews.
    pub(in crate::app) fn build_previews_from_menu(&mut self, ids: &[PhotoId], kind: PreviewKind) {
        match self.build_previews(ids, kind) {
            Ok(queued) => self.core.messages.note(queued_message(queued)),
            Err(e) => self.core.messages.fail(format!("Previews not built: {e}")),
        }
    }

    /// Discard 1:1 Previews, or Standard and 1:1: the files' built previews of
    /// `kinds` and the photos' requests go, and their builds not yet started.
    pub(in crate::app) fn discard_previews(&mut self, ids: &[PhotoId], kinds: &[PreviewKind]) {
        let Some(library) = &self.core.library else {
            return;
        };
        let catalog = library.session.catalog().location().clone();
        let paths = ids
            .iter()
            .filter_map(|id| Some(library.photo(*id)?.path.clone()))
            .collect();
        let wake = self.core.wake.clone();
        let builder = self.core.preview_builds.builder(&wake);
        builder.drop_waiting(Some(ids), kinds);
        for kind in kinds {
            builder.cancel_running(Some(ids), *kind);
        }
        builder.maintain(Op::Discard(catalog, ids.to_vec(), paths, kinds.to_vec()));
        let which = if kinds == [PreviewKind::OneToOne] {
            "1:1 previews"
        } else {
            "previews"
        };
        self.core.messages.note(format!(
            "Discarded the {which} of {}",
            plural(ids.len(), "photo", "photos")
        ));
    }

    /// Photos whose file was found moved: their queued builds of the old
    /// file are dropped, and their requests follow the file.
    pub(in crate::app) fn move_preview_intents(
        &mut self,
        catalog: &CatalogLocation,
        moved: &[(PhotoId, PathBuf)],
    ) {
        if moved.is_empty() {
            return;
        }
        let ids: Vec<PhotoId> = moved.iter().map(|(id, _)| *id).collect();
        let wake = self.core.wake.clone();
        let builder = self.core.preview_builds.builder(&wake);
        builder.drop_waiting(Some(&ids), &PreviewKind::ALL);
        for kind in PreviewKind::ALL {
            builder.cancel_running(Some(&ids), kind);
        }
        builder.maintain(Op::MoveIntent(catalog.clone(), moved.to_vec()));
    }
    /// A photo leaving the catalog takes its requests along, so a later photo
    /// given its id starts without any, and its builds: one under way, asked
    /// for or not, stores nothing for a photo that is gone.
    pub(in crate::app) fn forget_preview_intent(&mut self, id: PhotoId) {
        let Some(library) = &self.core.library else {
            return;
        };
        let catalog = library.session.catalog().location().clone();
        let wake = self.core.wake.clone();
        let builder = self.core.preview_builds.builder(&wake);
        builder.drop_waiting(Some(&[id]), &PreviewKind::ALL);
        for kind in PreviewKind::ALL {
            builder.cancel_running(Some(&[id]), kind);
        }
        builder.maintain(Op::ForgetIntent(catalog, vec![id]));
    }

    /// Preferences' Clear Standard Previews and Clear 1:1 Previews; the
    /// builds of that kind not started go too.
    pub(in crate::app) fn clear_previews(&mut self, kind: PreviewKind) {
        let wake = self.core.wake.clone();
        let builder = self.core.preview_builds.builder(&wake);
        builder.drop_waiting(None, &[kind]);
        builder.cancel_running(None, kind);
        builder.maintain(Op::Clear(kind));
    }

    /// Automatically Discard 1:1 Previews, as Preferences sets it: run when the
    /// app starts and when the setting changes.
    pub(in crate::app) fn expire_previews(&mut self) {
        let expire = self
            .core
            .preview_builds
            .discard_one_to_one_after
            .map(|days| {
                Op::Expire(
                    PreviewKind::OneToOne,
                    std::time::Duration::from_secs(u64::from(days) * 86_400),
                )
            });
        let wake = self.core.wake.clone();
        self.core
            .preview_builds
            .builder(&wake)
            .replace_expiry(expire);
    }

    /// Takes finished builds, every frame. Another catalog cancels the builds of
    /// the last one, and their late results are dropped.
    pub(in crate::app) fn poll_preview_builds(&mut self) {
        let current = self
            .core
            .library
            .as_ref()
            .map(|l| l.session.catalog().location().clone());
        let builds = &mut self.core.preview_builds;
        if builds.catalog.is_some() && builds.catalog != current {
            if let Some(builder) = &builds.builder {
                builder.cancel();
            }
            builds.catalog = None;
        }
        let Some(builder) = &builds.builder else {
            return;
        };
        let mut finished = Vec::new();
        loop {
            match builder.try_recv() {
                Ok(done) => finished.push(done),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    // The worker is gone: nothing more will finish.
                    builds.builder = None;
                    builds.catalog = None;
                    self.core.messages.fail("Previews stopped being built");
                    break;
                }
            }
        }
        for done in finished {
            // Compare and the Loupe look their stored previews up again.
            if done.item.kind == PreviewKind::OneToOne
                && let Some(mut host) = self.library_host()
            {
                host.compare_one_to_one_built(done.item.photo);
                let touches_loupe = host.loupe_stored().is_none_or(|s| {
                    s.photo == done.item.photo
                        || s.path == done.item.path
                        || s.next_checked.as_ref().is_some_and(|(nid, npath, ..)| {
                            *nid == done.item.photo || *npath == done.item.path
                        })
                });
                if touches_loupe {
                    host.forget_loupe_stored();
                    if matches!(done.outcome, Outcome::Built(_)) {
                        host.ui.loupe_renew(&done.item.path);
                    }
                }
            }
            if done.item.kind == PreviewKind::Standard
                && matches!(done.outcome, Outcome::Built(_))
                && let Some(mut host) = self.library_host()
            {
                host.hover_lens_standard_built(done.item.photo);
                let touches_loupe = host.loupe_stored().is_none_or(|s| {
                    s.photo == done.item.photo
                        || s.path == done.item.path
                        || s.next_checked.as_ref().is_some_and(|(nid, npath, ..)| {
                            *nid == done.item.photo || *npath == done.item.path
                        })
                });
                if touches_loupe {
                    host.forget_loupe_stored();
                    host.ui.loupe_renew(&done.item.path);
                }
            }
            if let Outcome::Built(Some(thumbnail)) = done.outcome {
                self.show_built(&done.item, &thumbnail);
            }
        }
    }

    /// Shows a build in the grid while it is still the photo's latest: the
    /// texture ticket it was given is current, and the photo's edit is still the
    /// one it was built from.
    fn show_built(&mut self, item: &Item, thumbnail: &image::RgbImage) {
        let raw_defaults = self.core.raw_defaults().clone();
        let profile_library = self.core.profile_library().to_string();
        let demosaic = self.core.session.demosaic;
        let sdr_rendition = self.core.session.sdr_rendition;
        let filter_host = self.core.extensions.filters.clone();
        let Some(library) = &mut self.core.library else {
            return;
        };
        // A relinked folder reloads the Library, whose tickets start again: the
        // photo must still be the file built.
        if *library.session.catalog().location() != item.catalog
            || item.ticket.is_none()
            || library.edited_ticket(item.photo) != item.ticket
            || library.photo(item.photo).map(|p| &p.path) != Some(&item.path)
        {
            return;
        }
        let Ok(record) = library.session.catalog().edit_record(item.photo) else {
            return;
        };
        if preview_identity(
            &record,
            &raw_defaults,
            &profile_library,
            demosaic,
            &filter_host,
            sdr_rendition,
        ) == item.identity
        {
            library.show_built_preview(item.photo, thumbnail);
            let ctx = self.context.clone();
            if let Some(mut host) = self.library_host() {
                host.sync_textures(&ctx);
            }
        }
    }

    /// Compare zoomed in on a RAW or an edited photo: its 1:1 preview for
    /// its edit as it stands is looked up, and built once when it isn't
    /// there, as Lightroom renders one to zoom into. Outside the Library, or
    /// with Compare closed, Compare lets go of its 1:1 pixels.
    pub(in crate::app) fn compare_one_to_one(&mut self) {
        // Once the worker has discarded, cleared or expired 1:1 previews,
        // those Compare and the magnifier found stored are looked up again.
        // Compare reads no Standard preview, so only the magnifier looks up
        // again after Standard previews are dropped.
        let [one_to_one, standard] =
            self.core
                .preview_builds
                .builder
                .as_ref()
                .map_or([false; 2], |builder| {
                    [
                        builder.take_one_to_one_dropped(),
                        builder.take_standard_dropped(),
                    ]
                });
        if (one_to_one || standard)
            && let Some(mut host) = self.library_host()
        {
            if one_to_one {
                host.ui.forget_compare_one_to_one();
            }
            host.ui.hover_lens.forget_one_to_one();
            host.forget_loupe_stored();
            host.ui.forget_loupe_stored();
        }
        let in_compare = self.core.module == crate::app::Module::Library
            && self.core.library.as_ref().is_some_and(|l| l.compare_open());
        if !in_compare {
            if let Some(mut host) = self.library_host() {
                host.release_compare_zoom();
            }
            return;
        }
        let building = self
            .core
            .preview_builds
            .progress()
            .is_some_and(|p| p.running());
        let Some(wants) = self
            .library_host()
            .map(|mut h| h.compare_wants_one_to_one(building))
        else {
            return;
        };
        for (id, stamp) in wants {
            let found = match self.look_up_one_to_one(id, stamp) {
                None => continue,
                Some(Ok(found)) => found,
                Some(Err(found)) => {
                    // Unreadable, it can't be built: said once, not asked again.
                    self.core
                        .messages
                        .warn("Compare: the photo's edit could not be read");
                    if let Some(mut host) = self.library_host() {
                        host.set_compare_one_to_one(id, found, true);
                    }
                    continue;
                }
            };
            let asked = self
                .library_host()
                .is_some_and(|h| h.compare_asked(id, &found.path, &found.identity));
            // A build that fails is said in the top bar, as Build 1:1 Previews says it.
            let ask = !found.stored && !asked;
            if ask && let Err(e) = self.build_previews(&[id], PreviewKind::OneToOne) {
                self.core
                    .messages
                    .fail(format!("1:1 preview not built: {e}"));
            }
            if let Some(mut host) = self.library_host() {
                host.set_compare_one_to_one(id, found, ask);
            }
        }
        let building = self
            .core
            .preview_builds
            .progress()
            .is_some_and(|p| p.running());
        if let Some(host) = self.library_host() {
            host.ui.compare.building = building;
        }
    }

    /// The magnifier over Survey, the grid or the filmstrip: the 1:1 preview
    /// of the photo under it is looked up at its edit as it stands, once per
    /// edit, and never built (see `library::hover_lens`). Call after
    /// [`Self::compare_one_to_one`], which lets go of 1:1 previews the
    /// worker has dropped.
    pub(in crate::app) fn hover_one_to_one(&mut self) {
        let Some((id, stamp)) = self.library_host_ref().and_then(|h| h.hover_lens_wants()) else {
            return;
        };
        // An edit that can't be read has no 1:1 preview to find: a RAW's
        // camera preview stands in, upright and uncropped.
        let Some(Ok(found) | Err(found)) = self.look_up_one_to_one(id, stamp) else {
            return;
        };
        if let Some(mut host) = self.library_host() {
            host.set_hover_one_to_one(id, found);
        }
    }

    /// Track Eyes over a stored render in the Library's own views: the edit
    /// each render the views placed faces on is of is captured, as its build
    /// captured it, for its geometry to be worked out. A render whose photo's
    /// edit, raw defaults or file have changed since its view looked it up is
    /// left: the view looks up the new one.
    pub(in crate::app) fn place_faces(&mut self) {
        let Some(wants) = self.library_host().map(|mut h| h.placing_wants()) else {
            return;
        };
        if wants.is_empty() {
            return;
        }
        let Some(library) = self.core.library.as_ref() else {
            return;
        };
        let mut jobs = Vec::new();
        let mut unreadable = Vec::new();
        let mut stale = Vec::new();
        for wanted in wants {
            if !library
                .photo(wanted.photo)
                .is_some_and(|p| p.path == wanted.path)
            {
                continue;
            }
            let Ok(record) = library.session.catalog().edit_record(wanted.photo) else {
                unreadable.push(wanted);
                continue;
            };
            let now = preview_identity(
                &record,
                self.core.raw_defaults(),
                self.core.profile_library(),
                self.core.session.demosaic,
                &self.core.extensions.filters,
                self.core.session.sdr_rendition,
            );
            if now == wanted.identity {
                jobs.push(placing::Job {
                    wanted,
                    record,
                    defaults: self.core.raw_defaults().clone(),
                    libraries: self.core.libraries.clone(),
                });
            } else {
                stale.push(wanted.photo);
            }
        }
        if let Some(mut host) = self.library_host() {
            host.place_faces(jobs, unreadable, stale);
        }
    }

    /// What the preview cache holds of photo `id`'s 1:1 and Standard
    /// previews, at its edit as it stands (edit stamp `stamp`). It also says how that edit frames
    /// the photo and the photo's size, which a RAW's camera preview needs to
    /// stand in for the 1:1 preview. None when the photo isn't in the
    /// Library. `Err` when the photo's edit can't be read: its 1:1 preview
    /// can't be built or found, so the result has no identity and isn't
    /// stored.
    pub(in crate::app) fn look_up_one_to_one(
        &self,
        id: PhotoId,
        stamp: u64,
    ) -> Option<Result<OneToOne, OneToOne>> {
        let library = self.core.library.as_ref()?;
        let path = library.photo(id)?.path.clone();
        let record = library.session.catalog().edit_record(id);
        let identity = record.as_ref().map(|record| {
            preview_identity(
                record,
                self.core.raw_defaults(),
                self.core.profile_library(),
                self.core.session.demosaic,
                &self.core.extensions.filters,
                self.core.session.sdr_rendition,
            )
        });
        let info = library.session.catalog().photo_info(id).ok().flatten();
        let camera = info.as_ref().and_then(|info| info.camera.as_deref());
        let framing = record
            .as_ref()
            .ok()
            .and_then(|record| stand_in_framing(record, &path, self.core.raw_defaults(), camera));
        let dimensions = info
            .as_ref()
            .and_then(|info| info.dimensions)
            .map(|(w, h)| [w, h]);
        let found = |identity: String, [stored, standard]: [bool; 2]| OneToOne {
            stamp,
            path: path.clone(),
            identity,
            stored,
            standard,
            framing,
            dimensions,
        };
        let Ok(identity) = identity else {
            return Some(Err(found(String::new(), [false; 2])));
        };
        let cache = self.core.preview_builds.previews.open().ok();
        let kept = |kind| {
            cache
                .as_ref()
                .and_then(|cache| cache.sized_cached(&path, &identity, kind, 0).ok())
                .unwrap_or(false)
        };
        let kept = [kept(PreviewKind::OneToOne), kept(PreviewKind::Standard)];
        Some(Ok(found(identity, kept)))
    }

    /// "Building previews 12 / 150" over a bar, with a button that cancels; after
    /// a build that could not do everything, what it could not do, until clicked.
    pub(in crate::app) fn preview_build_progress(&mut self, ui: &mut egui::Ui) {
        let Some(progress) = self.core.preview_builds.progress() else {
            return;
        };
        let clicked = progress_bar(
            ui,
            &progress,
            ProgressText {
                running: "Building previews",
                failed: ("preview", "previews"),
                cancel: "Stop building previews",
                id: "cancel-preview-build",
            },
        );
        if let Some(builder) = &self.core.preview_builds.builder {
            match clicked {
                Some(Clicked::Cancel) => builder.cancel(),
                Some(Clicked::Dismiss) => builder.dismiss(),
                None => {}
            }
        }
    }
}

/// What a build's progress bar says.
pub(in crate::app) struct ProgressText {
    /// Before the count, "Building previews".
    pub running: &'static str,
    /// What could not be built, one and many.
    pub failed: (&'static str, &'static str),
    /// The Cancel button's hover.
    pub cancel: &'static str,
    /// The Cancel button's id.
    pub id: &'static str,
}

/// What was clicked on a build's progress bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Clicked {
    Cancel,
    /// The report of what could not be built, put away.
    Dismiss,
}

/// A build's progress in the top bar: "Building previews 12 / 150" over a bar,
/// with a button that cancels; after a build that could not do everything,
/// what it could not do, until clicked.
pub(in crate::app) fn progress_bar(
    ui: &mut egui::Ui,
    progress: &Progress,
    says: ProgressText,
) -> Option<Clicked> {
    let palette = theme::palette(ui.ctx());
    if !progress.running() {
        if progress.failed.is_empty() {
            return None;
        }
        let line = egui::RichText::new(format!(
            "{} could not be built",
            plural(progress.failed.len(), says.failed.0, says.failed.1)
        ))
        .size(text::SMALL)
        .color(Color32::from_rgb(230, 170, 100));
        let reasons = progress
            .failed
            .iter()
            .map(|(name, why)| format!("{name}: {why}"))
            .collect::<Vec<_>>()
            .join("\n");
        let dismissed = ui
            .add(egui::Button::new(line).frame(false))
            .on_hover_text(format!("{reasons}\n\nClick to dismiss"))
            .clicked();
        return dismissed.then_some(Clicked::Dismiss);
    }
    let (rect, _) = ui.allocate_exact_size(Vec2::new(190., 28.), Sense::hover());
    let painter = ui.painter();
    let current = (progress.done + 1).min(progress.total);
    painter.text(
        egui::pos2(rect.left(), rect.top() + 7.),
        egui::Align2::LEFT_CENTER,
        format!("{} {current} / {}", says.running, progress.total),
        egui::FontId::proportional(text::SMALL),
        palette.tone(Tone::SOFT),
    );
    let fraction = progress.done as f32 / progress.total.max(1) as f32;
    let bar = egui::Rect::from_min_size(
        egui::pos2(rect.left(), rect.top() + 17.),
        Vec2::new(rect.width() - 26., 4.),
    );
    painter.rect_filled(bar, radius::SMALL, palette.tone(Tone::OUTLINE));
    painter.rect_filled(
        egui::Rect::from_min_size(bar.min, Vec2::new(bar.width() * fraction.min(1.), 4.)),
        2.,
        Color32::from_rgb(110, 150, 190),
    );
    let close = egui::Rect::from_center_size(
        egui::pos2(rect.right() - 9., rect.center().y),
        Vec2::splat(18.),
    );
    let cancel = ui
        .interact(close, ui.id().with(says.id), Sense::click())
        .on_hover_text(says.cancel);
    let color = palette.tone(if cancel.hovered() {
        Tone::STRONG
    } else {
        Tone::SECONDARY
    });
    crate::app::ui::icons::paint_at(
        ui.painter(),
        crate::app::ui::icons::Icon::Close,
        close.center(),
        13.,
        color,
    );
    cancel.clicked().then_some(Clicked::Cancel)
}

/// "Building 12 previews · 3 skipped (offline, not editable, or an unedited
/// file that is its own preview)".
pub(in crate::app) fn queued_message(queued: Queued) -> String {
    let mut line = match queued.queued {
        0 => "No previews to build".to_string(),
        n => format!("Building {}", plural(n, "preview", "previews")),
    };
    if queued.skipped > 0 {
        line.push_str(&format!(
            " · {} skipped (offline, not editable, or an unedited file that is its own preview)",
            queued.skipped
        ));
    }
    line
}

/// Known camera brand prefixes, matching `raw_defaults::MAKES`, used to tell
/// when two camera names cannot be regional aliases of the same body (e.g.
/// "Canon EOS Rebel T8i" vs "Fujifilm X-T5") while still treating model-only
/// or same-brand names ("EOS 850D" vs "Canon EOS Rebel T8i") conservatively.
fn camera_brand(name: &str) -> Option<&'static str> {
    const BRANDS: [&str; 24] = [
        "apple",
        "canon",
        "dji",
        "epson",
        "fuji",
        "fujifilm",
        "google",
        "gopro",
        "hasselblad",
        "kodak",
        "leica",
        "mamiya",
        "minolta",
        "nikon",
        "olympus",
        "om",
        "panasonic",
        "pentax",
        "phase",
        "ricoh",
        "samsung",
        "sigma",
        "sony",
        "xiaomi",
    ];
    let first = name.split_whitespace().next()?.to_ascii_lowercase();
    let normalized = if first == "fuji" {
        "fujifilm"
    } else {
        first.as_str()
    };
    BRANDS.into_iter().find(|&b| b == normalized)
}

fn cameras_may_alias(a: &str, b: &str) -> bool {
    if crate::raw_defaults::same_name(a, b) {
        return true;
    }
    match (camera_brand(a), camera_brand(b)) {
        (Some(ba), Some(bb)) => ba == bb,
        _ => true,
    }
}

/// Whether `choice` is a preset that can alter a RAW's framing (crop, angle,
/// orientation, or perspective transform). Color/tone-only presets never alter
/// framing and therefore never withhold the camera-preview stand-in.
fn choice_may_frame(
    defaults: &crate::raw_defaults::DevelopDefaults,
    choice: &crate::raw_defaults::DefaultChoice,
) -> bool {
    let crate::raw_defaults::DefaultChoice::Preset { id, .. } = choice else {
        return false;
    };
    let Some(preset) = defaults.presets().iter().find(|p| p.id == *id) else {
        return true;
    };
    preset.settings.keys().any(|k| {
        k.starts_with("Crop")
            || k.starts_with("Perspective")
            || matches!(k.as_str(), "HasCrop" | "Orientation" | "StraightenAngle")
    })
}

/// Whether any framing-capable preset in `defaults` can apply to `camera`
/// (including regional aliases of the same body when catalog metadata cannot
/// rule them out).
fn raw_defaults_may_frame(
    defaults: &crate::raw_defaults::DevelopDefaults,
    camera: Option<&str>,
) -> bool {
    let settings = defaults.settings();
    if settings.apply_aspect_marker {
        return true;
    }
    let matches_camera = |rule_camera: &str| match camera.filter(|c| !c.trim().is_empty()) {
        Some(cam) => cameras_may_alias(rule_camera, cam),
        None => true,
    };
    let master_applies = match camera.filter(|c| !c.trim().is_empty()) {
        Some(cam) if settings.camera_overrides => settings.camera_choice(cam).is_none(),
        _ => true,
    };
    (master_applies && choice_may_frame(defaults, &settings.master))
        || (settings.camera_overrides
            && settings
                .cameras
                .iter()
                .any(|c| matches_camera(&c.camera) && choice_may_frame(defaults, &c.choice)))
        || settings
            .styles
            .iter()
            .any(|s| matches_camera(&s.camera) && choice_may_frame(defaults, &s.choice))
}

/// How the edit `record` of the photo at `path` frames it, for the camera's
/// preview to stand in for the 1:1 preview of a RAW ([`OneToOne::framing`]):
/// its saved edit's, or the raw defaults' when no applicable preset could crop
/// or turn it. None for a Lightroom edit or an applicable framing preset, whose
/// framing isn't worked out here, since resolving it needs the RAW's metadata,
/// nor for a saved edit that can't be read: the camera's preview doesn't stand
/// in then. A JPEG, TIFF or PNG's own file stands in the same way and is
/// framed by its saved edit; the raw defaults never frame it.
fn stand_in_framing(
    record: &crate::edits::EditRecord,
    path: &std::path::Path,
    defaults: &crate::raw_defaults::DevelopDefaults,
    camera: Option<&str>,
) -> Option<Framing> {
    let raw = crate::storage::is_raw(path);
    match record.saved(path) {
        Ok(Some(saved)) => Some(Framing::of(&saved.recipe)),
        Ok(None)
            if record.lightroom.is_none()
                && record.orientation.is_none()
                && !(raw && raw_defaults_may_frame(defaults, camera)) =>
        {
            Some(Framing::default())
        }
        Ok(None) | Err(_) => None,
    }
}

#[cfg(test)]
mod tests;
