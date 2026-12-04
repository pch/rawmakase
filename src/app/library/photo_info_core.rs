//! Headless photo info reading and caching for the Library.
use super::core::LibraryCore;
use crate::metadata::PhotoInfo;

impl LibraryCore {
    /// The active photo's info, read from the catalog once per photo.
    pub(super) fn active_info(&mut self) -> Option<PhotoInfo> {
        let id = self.selection.active?;
        if self.info.as_ref().is_none_or(|(at, _)| *at != id) {
            let info = self.session.catalog().photo_info(id).ok().flatten();
            self.info = Some((id, info));
        }
        self.info.as_ref().and_then(|(_, info)| info.clone())
    }
    /// An expanded grid cell's details: dimensions and capture date, e.g.
    /// "6000 × 4000 · 29/06/2016". The info is read once per photo.
    pub(super) fn cell_details(&mut self, photo: &crate::catalog::Photo) -> String {
        let catalog = self.session.catalog();
        let info = self
            .cell_info
            .entry(photo.id)
            .or_insert_with(|| catalog.photo_info(photo.id).ok().flatten());
        let date = photo
            .capture_text()
            .get(..10)
            .unwrap_or_default()
            .to_string();
        [
            info.as_ref().and_then(PhotoInfo::dimensions_text),
            Some(date).filter(|d| !d.is_empty()),
            Some(photo.format.clone()).filter(|f| !f.is_empty()),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
    }
    /// Reads the info of the photos that have none, unless already reading.
    pub(super) fn start_photo_info(&mut self) {
        if self.reads_suspended {
            return;
        }
        let availability = &self.availability;
        self.session
            .start_photo_info(|path| availability.is_available(path));
    }
    /// Whether photo info is still being read from files.
    pub(in crate::app) fn reading_photo_info(&self) -> bool {
        self.session.reading_photo_info()
    }
    /// Counts each save of info read from files.
    pub(in crate::app) fn photo_info_saves(&self) -> u64 {
        self.info_saves
    }
    /// Saves the info read so far.
    pub(super) fn poll_photo_info(&mut self) {
        let polled = self.session.poll_photo_info();
        if polled.start_again {
            self.start_photo_info();
        }
        if let Some(e) = polled.error {
            self.messages
                .warn(format!("Photo info could not be saved: {e}"));
        }
        // The Metadata filter and the search find the new cameras and
        // lenses once the read ends.
        let facets_forgotten = self.facets_after_info_saved(polled.saved > 0);
        if polled.saved > 0 {
            self.info_saves += 1;
            self.info = None;
            self.hover_info = None;
            self.cell_info.clear();
        }
        // Sorted by aspect ratio, the new sizes find their places.
        if polled.saved > 0 && self.filters.sort == super::sort::Sort::AspectRatio {
            self.resort_in_place(|library| library.sort_keys = None);
        } else if facets_forgotten && self.filters.needs_facets() {
            self.resort_in_place(|_| ());
        }
    }
}
