//! Window-free Metadata filter facet counts and cache state.
use super::sort::natural;
pub(super) use crate::collection_rules::{Attribute, Facets, PhotoFacets};
use std::cmp::Ordering;
use std::collections::HashMap;

/// How two values of `attribute` sort: by duration for shutter speeds
/// (1/4000 sec before 1/250 sec), else as people read them (23 mm before
/// 105 mm).
fn compare(attribute: Attribute, a: &str, b: &str) -> Ordering {
    if attribute == Attribute::ShutterSpeed
        && let (Some(x), Some(y)) = (seconds(a), seconds(b))
    {
        return x.total_cmp(&y);
    }
    natural(a, b).then_with(|| a.cmp(b))
}

/// A shutter speed as [`crate::metadata::PhotoInfo::shutter_text`] writes it,
/// in seconds.
fn seconds(text: &str) -> Option<f64> {
    let number = text.strip_suffix(" sec")?;
    match number.split_once('/') {
        Some((top, bottom)) => Some(top.parse::<f64>().ok()? / bottom.parse::<f64>().ok()?),
        None => number.parse().ok(),
    }
}

/// One column's values with their photo counts.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Counts {
    /// The photos counted, each once, whatever its values: All's count.
    pub total: usize,
    /// Each value and its photos, in the order the attribute sorts, then
    /// the photos without one.
    pub values: Vec<(Option<String>, usize)>,
}
impl Counts {
    pub(super) fn sorted(
        attribute: Attribute,
        total: usize,
        counts: HashMap<Option<String>, usize>,
    ) -> Self {
        let mut values: Vec<_> = counts.into_iter().collect();
        values.sort_by(|(a, _), (b, _)| match (a, b) {
            (Some(a), Some(b)) => compare(attribute, a, b),
            (a, b) => a.is_none().cmp(&b.is_none()),
        });
        Self { total, values }
    }
}

/// The Library's copy of every photo's facets and the counts last shown.
#[derive(Default)]
pub(super) struct Cache {
    pub(super) facets: Option<PhotoFacets>,
    /// Photo info was saved since the facets were read: they are read again
    /// once the background read ends, not after each of its batches, as each
    /// read is of the whole catalog.
    pub(super) stale: bool,
    /// Each column's counts, for the photos shown at that `shown_version`,
    /// while the Metadata menu shows them.
    pub(super) counts: Option<(u64, Vec<Counts>)>,
}
impl Cache {
    /// `attribute`'s counts as last worked out.
    pub(super) fn counts(&self, attribute: Attribute) -> Option<&Counts> {
        let at = Attribute::ALL.iter().position(|a| *a == attribute)?;
        self.counts.as_ref().map(|(_, counts)| &counts[at])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shutter_speeds_sort_by_duration() {
        let mut speeds: Vec<&str> = vec!["2 sec", "1/250 sec", "0.8 sec", "1/4000 sec"];
        speeds.sort_by(|a, b| compare(Attribute::ShutterSpeed, a, b));
        assert_eq!(speeds, ["1/4000 sec", "1/250 sec", "0.8 sec", "2 sec"]);
    }
}
