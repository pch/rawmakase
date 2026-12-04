//! Window-free Profile menu preferences: hidden groups and favorite profiles.
use crate::camera_profiles::manage;
use std::collections::BTreeSet;

/// The Profile menu's view of the library that is kept in the session, not in the
/// files: the groups it hides and the profiles it lists first, by
/// [`manage::key`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct MenuChoices {
    pub hidden_groups: BTreeSet<String>,
    pub favorites: BTreeSet<String>,
}

impl MenuChoices {
    /// Whether the profile named `name`, with the look UUID `uuid`, is a favourite.
    pub(crate) fn favorite(&self, name: &str, uuid: Option<&str>) -> bool {
        !self.favorites.is_empty() && self.favorites.contains(&manage::key(name, uuid))
    }
}
