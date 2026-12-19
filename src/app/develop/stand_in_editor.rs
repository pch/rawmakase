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
        match stand_in.load {
            Some(load) => {
                if load == self.core.document.load_id()
                    && self.core.document.catalog_photo == Some(stand_in.wanted.photo)
                    && !self.preview.live()
                {
                    self.show_stand_in(ctx, stand_in.image);
                }
            }
            None => self.core.stand_ins.keep_ahead(stand_in),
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

impl Editor {
    /// An offline RAW in the Loupe shows its stored Standard preview: its
    /// identity, worked out once each time the Loupe comes to it.
    pub(in crate::app) fn loupe_stored_preview(&mut self) {
        let Some(library) = &self.core.library else {
            return;
        };
        let offline = library.loupe_offline_developed();
        if offline == library.loupe_stored().map(|(id, _)| *id) {
            return;
        }
        let stored = offline
            .and_then(|id| self.stand_in_for(id))
            .map(|w| (w.photo, w.identity));
        if let Some(library) = &mut self.core.library {
            // A photo without one is asked about once, as `None` under its id.
            library.set_loupe_stored(stored.or(offline.map(|id| (id, String::new()))));
        }
    }
}

#[cfg(test)]
#[path = "stand_in/tests.rs"]
mod tests;
