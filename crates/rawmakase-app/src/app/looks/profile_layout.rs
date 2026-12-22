//! Window-free layout of the Profile menu and Looks tab: favourites first, then
//! top-level profiles, then each non-hidden group with its sections.
use crate::app::presets::menu_choices::MenuChoices;
use crate::camera_profiles::{CameraProfile, Groups, MenuEntry};
use std::sync::Arc;

/// The menu's layout: the favourites, the top level's profiles, then each group
/// shown with its sections (the one without a heading first) and their profiles.
#[derive(Debug, PartialEq)]
pub struct Layout<'a> {
    pub favorites: Vec<(String, &'a Arc<CameraProfile>)>,
    pub top: Vec<(String, &'a Arc<CameraProfile>)>,
    pub groups: Vec<Group<'a>>,
}
pub type Section<'a> = (Option<String>, Vec<(String, &'a Arc<CameraProfile>)>);
pub type Group<'a> = (String, Vec<Section<'a>>);

/// Groups and sections sort by name, ignoring case; profiles keep the listing's
/// order, which is by name, unless their [`MenuEntry::rank`] says otherwise. A favourite is listed first and in its place too, as
/// Lightroom's Favorites group does; a favourite in a hidden group is still listed
/// first. The Looks tab lays its tiles out by it too.
pub fn layout<'a>(
    profiles: &'a [Arc<CameraProfile>],
    groups: &Groups,
    choices: &MenuChoices,
) -> Layout<'a> {
    let mut favorites = Vec::new();
    let mut top = Vec::new();
    let mut grouped: Vec<Group<'a>> = Vec::new();
    let mut entries: Vec<_> = profiles.iter().map(|p| (groups.entry(p), p)).collect();
    for (entry, profile) in &entries {
        let uuid = profile.enhanced.as_ref().map(|look| look.uuid.as_str());
        if choices.favorite(&profile.name, uuid) {
            favorites.push((entry.title.clone(), *profile));
        }
    }
    entries.sort_by_key(|(entry, _)| entry.rank);
    for (entry, profile) in entries {
        let MenuEntry {
            group,
            section,
            title,
            short,
            rank: _,
        } = entry;
        if group
            .as_ref()
            .is_some_and(|g| choices.hidden_groups.contains(g))
        {
            continue;
        }
        let Some(group) = group else {
            top.push((title, profile));
            continue;
        };
        let at = match grouped.iter().position(|(name, _)| *name == group) {
            Some(at) => at,
            None => {
                grouped.push((group, Vec::new()));
                grouped.len() - 1
            }
        };
        let sections = &mut grouped[at].1;
        let title = short.unwrap_or(title);
        match sections.iter_mut().find(|(name, _)| *name == section) {
            Some((_, items)) => items.push((title, profile)),
            None => sections.push((section, vec![(title, profile)])),
        }
    }
    let key = |name: &str| (name.to_lowercase(), name.to_string());
    grouped.sort_by_key(|(name, _)| key(name));
    for (_, sections) in &mut grouped {
        sections.sort_by_key(|(name, _)| name.as_deref().map(key));
    }
    Layout {
        favorites,
        top,
        groups: grouped,
    }
}
