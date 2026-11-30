//! A photo's Develop History as it is kept between sessions: plain values, so the
//! History that edits it and the catalog that stores it each depend only on these.
use super::recipe::Recipe;

/// A History as saved: the state before its first step, every step with the state it
/// leaves, done steps first, and how many are applied.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedHistory {
    pub origin: Recipe,
    pub steps: Vec<SavedStep>,
    pub applied: usize,
}
impl SavedHistory {
    /// The distinct content IDs of the mask rasters any state of the History refers to.
    pub fn mask_asset_ids(&self) -> std::collections::BTreeSet<&str> {
        std::iter::once(&self.origin)
            .chain(self.steps.iter().map(|s| &s.recipe))
            .flat_map(Recipe::mask_asset_ids)
            .collect()
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct SavedStep {
    pub name: String,
    pub value: String,
    pub recipe: Recipe,
}

/// What is stored of a photo's History, as one read of where edits are kept
/// found it.
#[derive(Clone, Debug, PartialEq)]
pub enum StoredHistory {
    /// No History is stored.
    None,
    Saved(Box<SavedHistory>),
    /// A History in a format from a newer release, which this one doesn't
    /// read rather than misread.
    Newer,
    /// A History that couldn't be read, for this reason. It may be damaged,
    /// but it may also hold what only a newer release reads (a kind of profile
    /// or calibration), or the read itself may have failed just then, when
    /// whether one is stored at all isn't known: it is not to be taken as
    /// lost.
    Unreadable(String),
}
impl StoredHistory {
    /// The History to continue from: `None` when none is stored. `Err` when
    /// the History couldn't be read, which an edit's save must leave as it
    /// is.
    pub fn readable(self) -> Result<Option<SavedHistory>, HistoryNotRead> {
        match self {
            Self::None => Ok(None),
            Self::Saved(saved) => Ok(Some(*saved)),
            Self::Newer => Err(HistoryNotRead("Its History is from a newer release".into())),
            Self::Unreadable(why) => {
                Err(HistoryNotRead(format!("Its History can't be read ({why})")))
            }
        }
    }
}

/// A History that couldn't be read, from [`StoredHistory::readable`]: it
/// shows as a sentence saying why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryNotRead(String);
impl std::fmt::Display for HistoryNotRead {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for HistoryNotRead {}

/// What saving an edit does to its stored History.
#[derive(Clone, Copy, Debug)]
pub enum HistoryUpdate<'a> {
    /// Leave it: the edit changed outside Develop's History (Undo after moving to
    /// another photo, a sidecar import), which the History notices when the photo
    /// next opens.
    Keep,
    /// Replace it with this one. The caller has read the stored History with
    /// [`StoredHistory::readable`] and continues from it: one that couldn't be
    /// read must not be replaced, and the catalog doesn't check that.
    Replace(&'a SavedHistory),
}

impl<'a> HistoryUpdate<'a> {
    /// How saving the edit treats the stored History, given `history`. Without steps
    /// nothing was recorded here, so a stored one (even one this release can't
    /// read) is kept.
    pub fn of(history: &'a SavedHistory) -> Self {
        if history.steps.is_empty() {
            Self::Keep
        } else {
            Self::Replace(history)
        }
    }
}
