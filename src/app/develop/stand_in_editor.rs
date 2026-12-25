//! `Editor` glue for Develop's stored Standard stand-in previews.
use crate::app::Editor;
use crate::app::develop::stand_in::{StandIn, Wanted};
use crate::app::image_buffer::PackedRgba;
use crate::catalog::PhotoId;
use eframe::egui;

impl Editor {
    /// What a catalog photo's stored preview would be named by now.
    fn stand_in_for(&self, photo: PhotoId) -> Option<Wanted> {
        let (path, record, identity) = self.edit_identity(photo)?;
        // A JPEG, TIFF or PNG without an edit is shown as its file is, and never
        // stored (see `build_items`).
        if !crate::storage::is_raw(&path) && !crate::app::library::preview_build::has_edit(&record)
        {
            return None;
        }
        Some(Wanted {
            photo,
            path,
            identity,
            monitor: self.view.display_profile(),
        })
    }
    /// A catalog photo's file, its edit record and the preview identity of
    /// that edit, whether or not a preview of it can be stored: a JPEG opened
    /// without an edit has none, but leaving it with one builds its preview.
    fn edit_identity(
        &self,
        photo: PhotoId,
    ) -> Option<(std::path::PathBuf, crate::edits::EditRecord, String)> {
        let library = self.core.library.as_ref()?;
        let path = library.photo(photo)?.path.clone();
        let record = library.session.catalog().edit_record(photo).ok()?;
        let identity = crate::app::library::preview_build::preview_identity(
            &record,
            self.core.raw_defaults(),
            self.core.profile_library(),
            self.core.session.demosaic,
            &self.core.extensions.filters,
            self.core.session.sdr_rendition,
        );
        Some((path, record, identity))
    }
    /// Asks for the stored preview of the photo load `load` opens, showing a
    /// prepared one at once, and prepares the neighbour's.
    pub(in crate::app) fn request_stand_ins(
        &mut self,
        load: u64,
        photo: PhotoId,
        neighbour: Option<PhotoId>,
    ) {
        // A preview asked for and left stale (its edit saved as the app quit or
        // the catalog closed) is built again once the photo is opened.
        self.refresh_previews(&[photo]);
        let opened = self
            .edit_identity(photo)
            .map(|(.., identity)| (photo, identity));
        self.core.stand_ins.set_opened(opened);
        let wanted = self.stand_in_for(photo);
        if let Some(wanted) = wanted
            && let Some(ready) = self.core.stand_ins.take_or_request(load, wanted)
        {
            self.show_stand_in(&self.context.clone(), ready.image);
        }
        if let Some(next) = neighbour.and_then(|n| self.stand_in_for(n)) {
            self.core.stand_ins.prepare_ahead(next);
        }
    }
    /// Whether the photo open, `photo`, is left with an edit other than the one
    /// it opened with, or was last left with; that edit is the one it is left
    /// with from now on.
    fn take_left_edited(&mut self, photo: PhotoId) -> bool {
        let Some((opened, identity)) = self.core.stand_ins.opened() else {
            return false;
        };
        if *opened != photo {
            return false;
        }
        let Some((.., now)) = self
            .edit_identity(photo)
            .filter(|(.., now)| now != identity)
        else {
            return false;
        };
        self.core.stand_ins.set_opened(Some((photo, now)));
        true
    }
    /// The photo open, `photo`, is left. One that `develop` leaves with an
    /// edit has its previews follow it and a Standard preview built when none
    /// is stored at that edit ([`Self::refresh_left_previews`]): edited
    /// before previews were built on leaving, or with its preview evicted, it
    /// would otherwise show the camera's preview under the magnifier, or for
    /// a JPEG, TIFF or PNG nothing. The worker skips a fresh one at the cost
    /// of a lookup. Any other photo left with another edit, by the Loupe or
    /// with its edit reset, has only its previews asked for follow it: the
    /// Loupe browsing edited photos builds nothing nobody asked for. The
    /// photos Auto Sync wrote while it was open are built as one Develop
    /// leaves, whichever left it: they were edited in Develop.
    pub(in crate::app) fn left_photo(&mut self, photo: PhotoId, develop: bool) {
        let edited = |e: &Self, id: PhotoId| {
            e.edit_identity(id)
                .is_some_and(|(_, record, _)| crate::app::library::preview_build::has_edit(&record))
        };
        let mut built: Vec<PhotoId> = self
            .take_auto_synced()
            .into_iter()
            .filter(|id| *id != photo && edited(self, *id))
            .collect();
        // If this photo's edit is still being written by background autosave,
        // wait until that write lands before inspecting the catalog and
        // scheduling its Standard preview refresh.
        if self.core.has_unsaved_autosave_for(photo)
            && let Some(catalog) = self
                .core
                .library
                .as_ref()
                .map(|l| l.session.catalog().location().clone())
        {
            let opened_identity = self
                .core
                .stand_ins
                .opened()
                .filter(|(opened, _)| *opened == photo)
                .map(|(_, identity)| identity.clone());
            self.deferred_left_photos
                .entry((catalog, photo))
                .and_modify(|entry| {
                    entry.develop |= develop;
                    if entry.opened_identity.is_none() {
                        entry.opened_identity = opened_identity.clone();
                    }
                })
                .or_insert(crate::app::DeferredLeftPhoto {
                    opened_identity,
                    develop,
                });
            if !built.is_empty() {
                self.refresh_left_previews(&built);
            }
            return;
        }
        let changed = self.take_left_edited(photo);
        let quietly = develop && edited(self, photo);
        if quietly {
            built.push(photo);
        } else if changed {
            self.refresh_previews(&[photo]);
        }
        if !built.is_empty() {
            self.refresh_left_previews(&built);
        }
    }
    /// Runs a [`Self::left_photo`] refresh that was deferred while `photo`'s
    /// background autosave was still in flight.
    pub(in crate::app) fn finish_deferred_left_photo(
        &mut self,
        photo: PhotoId,
        deferred: crate::app::DeferredLeftPhoto,
    ) {
        let Some((_, record, now)) = self.edit_identity(photo) else {
            return;
        };
        let changed = deferred
            .opened_identity
            .as_ref()
            .is_some_and(|old| now != *old);
        let quietly = deferred.develop && crate::app::library::preview_build::has_edit(&record);
        if quietly {
            self.refresh_left_previews(&[photo]);
        } else if changed {
            self.refresh_previews(&[photo]);
        }
    }
    /// A stored preview read: shown when it is for the load under way and no live
    /// render has arrived; a neighbour's is kept for when it opens.
    pub(in crate::app) fn stand_in_ready(&mut self, ctx: &egui::Context, stand_in: StandIn) {
        if let Some(image) = self.core.stand_ins.receive(
            stand_in,
            self.core.document.load_id(),
            self.core.document.catalog_photo,
        ) && !self.preview.live()
        {
            self.show_stand_in(ctx, image);
        }
    }
    fn show_stand_in(&mut self, ctx: &egui::Context, image: PackedRgba) {
        let color = color_image_from_packed(image);
        crate::app::develop::state::Picture::upload(
            &mut self.preview.stand_in,
            ctx,
            "stand-in",
            color,
        );
    }
}

/// Converts a 4-byte-aligned [`PackedRgba`] buffer into an [`egui::ColorImage`]
/// in place without allocating on the UI thread (`u32` and `egui::Color32` both
/// have size 4 and alignment 4, so `Vec::into_iter().map(...).collect()` reuses
/// the backing allocation).
fn color_image_from_packed(image: PackedRgba) -> egui::ColorImage {
    let (size, pixels) = image.into_parts();
    let pixels: Vec<egui::Color32> = pixels
        .into_iter()
        .map(|px| {
            let [r, g, b, a] = px.to_ne_bytes();
            egui::Color32::from_rgba_premultiplied(r, g, b, a)
        })
        .collect();
    egui::ColorImage::new(size, pixels)
}

/// Whether `record` (or raw defaults when `record` has no saved or Lightroom
/// edit) requires live rendering in the Loupe: `(hdr_enabled, requires_live)`.
/// `hdr_enabled` keeps live rendering on an HDR display so it isn't shown from
/// an SDR JPEG preview; `requires_live` keeps live rendering on any display
/// (RAW edits that render AI Denoise, or any edit that renders AI Upscale,
/// which preview builds omit).
fn edit_live_requirements(
    record: &crate::edits::EditRecord,
    path: &std::path::Path,
    defaults: &crate::raw_defaults::DevelopDefaults,
) -> (bool, bool) {
    let is_raw = crate::storage::is_raw(path);
    let live_ai = |recipe: &crate::model::recipe::Recipe| {
        let rendered = recipe.as_rendered();
        (is_raw && rendered.ai_denoise.renders()) || rendered.ai_upscale.renders()
    };
    if record.recipe.is_some() {
        return match record.stored_recipe() {
            Ok(Some(recipe)) => (recipe.hdr.enabled, live_ai(&recipe)),
            Ok(None) => (false, false),
            Err(_) => (true, true),
        };
    }
    if let Some(text) = record.lightroom() {
        return crate::edits::lightroom_edit(text, &crate::camera_data::Metadata::default(), &[])
            .map(|(recipe, _)| (recipe.hdr.enabled, live_ai(&recipe)))
            .unwrap_or((true, true));
    }
    // Presets (raw defaults) do not carry AI Denoise; only HDR can be set.
    let choice_enables_hdr = |choice: &crate::raw_defaults::DefaultChoice| {
        let crate::raw_defaults::DefaultChoice::Preset { id, .. } = choice else {
            return false;
        };
        defaults
            .presets()
            .iter()
            .find(|p| p.id == *id)
            .is_none_or(|p| {
                p.settings
                    .get("HDREditMode")
                    .and_then(|v| v.trim().parse::<f32>().ok())
                    == Some(1.)
            })
    };
    let settings = defaults.settings();
    let hdr = choice_enables_hdr(&settings.master)
        || (settings.camera_overrides
            && settings
                .cameras
                .iter()
                .any(|c| choice_enables_hdr(&c.choice)))
        || settings
            .styles
            .iter()
            .any(|s| choice_enables_hdr(&s.choice));
    (hdr, false)
}

impl Editor {
    fn loupe_photo_has_unsaved_edit(&self, id: PhotoId) -> bool {
        (self.core.document.catalog_photo == Some(id)
            && self.core.document.edit.save_state().needs_save())
            || self.core.has_unsaved_autosave_for(id)
            || self
                .core
                .library
                .as_ref()
                .is_some_and(|l| l.has_unsaved_edit(id))
    }

    /// Updates whether the active online developed photo in the Loupe uses its
    /// cached stored preview for the current zoom, magnifier and HDR display
    /// state without re-querying the preview cache.
    pub(in crate::app) fn sync_loupe_stored_mode(&mut self) {
        let needs_one_to_one = self.view.zoom.on || self.view.magnifier.on;
        let hdr_display = self.view.hdr_display.available();
        let active_id = self
            .core
            .library
            .as_ref()
            .and_then(|l| l.loupe_stored())
            .map(|s| s.photo);
        let Some(id) = active_id else {
            return;
        };
        let has_unsaved = self.loupe_photo_has_unsaved_edit(id);
        if let Some(stored) = self
            .core
            .library
            .as_mut()
            .and_then(|l| l.loupe_stored_mut())
        {
            stored.use_stored = stored.available
                && !has_unsaved
                && stored.can_serve_online(needs_one_to_one, hdr_display);
        }
    }

    /// Looks up what the preview cache holds for the active developed photo in
    /// the Library Loupe (both online and offline), once per photo, path,
    /// availability and edit stamp. Online developed photos with a current
    /// Standard (or 1:1) preview are shown directly by the Loupe without opening
    /// Develop's live pipeline, and zoomed/magnified directly when a current 1:1
    /// preview exists.
    pub(in crate::app) fn loupe_stored_preview(&mut self) {
        use crate::app::library::core::LoupeStored;
        use crate::catalog::preview_cache::PreviewKind;
        let Some(library) = &self.core.library else {
            return;
        };
        let Some((id, available)) = library.loupe_active_developed() else {
            if library.loupe_stored().is_some()
                && let Some(library) = &mut self.core.library
            {
                library.set_loupe_stored(None);
            }
            return;
        };
        let Some(path) = library.photo(id).map(|p| p.path.clone()) else {
            return;
        };
        let edit_stamp = library.session.catalog().edit_stamp(id).unwrap_or_default();
        let needs_one_to_one = self.view.zoom.on || self.view.magnifier.on;
        let hdr_display = self.view.hdr_display.available();
        let has_unsaved = self.loupe_photo_has_unsaved_edit(id);
        let next_candidate = library
            .navigate(id, library.loupe_direction)
            .filter(|&n| n != id)
            .and_then(|n| library.photo(n))
            .filter(|next| library.develops(next))
            .map(|next| {
                let next_stamp = library
                    .session
                    .catalog()
                    .edit_stamp(next.id)
                    .unwrap_or_default();
                let next_unsaved = self.loupe_photo_has_unsaved_edit(next.id);
                (next.id, next.path.clone(), next_stamp, next_unsaved)
            });
        let same = library.loupe_stored().is_some_and(|s| {
            s.photo == id
                && s.path == path
                && s.available == available
                && s.edit_stamp == edit_stamp
                && s.next_checked == next_candidate
                && s.next_hdr_display == hdr_display
        });
        if same {
            self.sync_loupe_stored_mode();
            return;
        }
        let edit = self.edit_identity(id);
        let (identity, hdr_enabled, requires_live, valid_edit) = match &edit {
            Some((_, record, identity)) => {
                let valid = record.recipe.is_none() || record.stored_recipe().is_ok();
                let (hdr, live) = edit_live_requirements(record, &path, self.core.raw_defaults());
                (identity.clone(), hdr, live, valid)
            }
            None => (String::new(), false, false, false),
        };
        let cache = self.core.preview_builds.previews.open().ok();
        let kept = |p: &std::path::Path, ident: &str, kind: PreviewKind| {
            !ident.is_empty()
                && cache
                    .as_ref()
                    .and_then(|c| c.sized_cached(p, ident, kind, 0).ok())
                    .unwrap_or(false)
        };
        let has_standard = valid_edit && kept(&path, &identity, PreviewKind::Standard);
        let one_to_one_size = if valid_edit && !identity.is_empty() {
            cache
                .as_ref()
                .and_then(|c| {
                    c.sized_cached_dimensions(&path, &identity, PreviewKind::OneToOne, 0)
                        .ok()
                })
                .flatten()
        } else {
            None
        };
        let next = next_candidate
            .as_ref()
            .and_then(|(next_id, next_path, _, next_unsaved)| {
                if *next_unsaved {
                    return None;
                }
                let (_, next_record, next_identity) = self.edit_identity(*next_id)?;
                if next_record.recipe.is_some() && next_record.stored_recipe().is_err() {
                    return None;
                }
                let (next_hdr, next_live) =
                    edit_live_requirements(&next_record, next_path, self.core.raw_defaults());
                if next_live || (hdr_display && next_hdr) {
                    return None;
                }
                let next_cached = kept(next_path, &next_identity, PreviewKind::Standard)
                    || kept(next_path, &next_identity, PreviewKind::OneToOne);
                next_cached.then_some((*next_id, next_path.clone(), next_identity))
            });
        let mut stored = LoupeStored {
            photo: id,
            path,
            available,
            edit_stamp,
            identity,
            has_standard,
            one_to_one_size,
            hdr_enabled,
            requires_live,
            standard_failed: false,
            one_to_one_failed: false,
            use_stored: false,
            next_checked: next_candidate,
            next_hdr_display: hdr_display,
            next,
        };
        stored.use_stored =
            available && !has_unsaved && stored.can_serve_online(needs_one_to_one, hdr_display);
        if let Some(library) = &mut self.core.library {
            library.set_loupe_stored(Some(stored));
        }
    }
}

#[cfg(test)]
#[path = "stand_in/tests.rs"]
mod tests;
