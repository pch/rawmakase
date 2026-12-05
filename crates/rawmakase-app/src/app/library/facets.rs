//! The Metadata filter's counts, as Lightroom's Library Filter › Metadata
//! shows them: how many photos have each value of an attribute. The
//! attributes and each photo's values of them are
//! [`crate::collection_rules`]'s. Camera, lens and the shooting settings come
//! from the catalog's photo info, read for every photo at once when the
//! filter or the search first needs them, and again after a reload or once
//! info read from files is saved.
use super::core::LibraryCore;
pub use super::facets_data::{Attribute, Cache, Counts, Facets, PhotoFacets};
use std::collections::HashMap;

impl LibraryCore {
    /// Reads every photo's facets from the catalog, unless they are read
    /// already. A catalog that can't be read gives none, with a warning: the
    /// filter then counts every photo as unknown until the catalog is read
    /// again or more photo info is saved.
    pub fn load_facets(&mut self) {
        if self.facets.facets.is_some() {
            return;
        }
        let infos = self.session.catalog().photo_infos().unwrap_or_else(|e| {
            self.messages.warn(format!(
                "Photo info could not be read for the Metadata filter: {e}"
            ));
            HashMap::new()
        });
        let facets = infos
            .iter()
            .map(|(id, info)| (*id, Facets::of(info)))
            .collect();
        self.facets.facets = Some(facets);
        self.facets.counts = None;
    }
    /// Forgets the facets read, after the catalog was read again.
    pub fn forget_facets(&mut self) {
        self.facets = Cache::default();
    }
    /// After photo info was saved (`saved`) or the background read ended:
    /// whether the facets were forgotten, to be read again, which they are
    /// once the read ends.
    pub fn facets_after_info_saved(&mut self, saved: bool) -> bool {
        self.facets.stale |= saved && self.facets.facets.is_some();
        if self.facets.stale && !self.session.reading_photo_info() {
            self.forget_facets();
            return true;
        }
        false
    }
    pub fn facets(&self) -> Option<&PhotoFacets> {
        self.facets.facets.as_ref()
    }
    /// Works out how many photos have each value of each attribute, among
    /// those the source and the rest of the filter bar show: as the bar would
    /// be with that column's choice cleared, so its other values stay there to
    /// add. Done again only once the photos shown change.
    pub fn update_metadata_counts(&mut self) {
        self.load_facets();
        let version = self.shown_version;
        if self
            .facets
            .counts
            .as_ref()
            .is_none_or(|(at, _)| *at != version)
        {
            let facets = self.facets.facets.as_ref();
            let counts = Attribute::ALL
                .map(|a| {
                    self.filters.counts(
                        self.session.photos(),
                        |path| self.availability.is_available(path),
                        facets,
                        a,
                    )
                })
                .to_vec();
            self.facets.counts = Some((version, counts));
        }
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn metadata_counts(&mut self, attribute: Attribute) -> Vec<(Option<String>, usize)> {
        self.update_metadata_counts();
        self.facets.counts(attribute).unwrap().values.clone()
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn metadata_total(&mut self, attribute: Attribute) -> usize {
        self.update_metadata_counts();
        self.facets.counts(attribute).unwrap().total
    }
}
