//! Camera profiles as the control API lists and resolves them. Only profiles
//! that fit the open photo (from `Document::profiles` and, on RAW files,
//! `"Default (camera matrix)"`) can be named: an id is never read as a path.
use super::types::{Error, Result};
use crate::app::looks::{
    choice::same,
    data::MATRIX,
    profile_layout::{Layout, layout},
};
use crate::app::presets::menu_choices::MenuChoices;
use crate::camera_data::Metadata;
use crate::camera_profiles::{CameraProfile, Groups};
use crate::model::recipe::{Recipe, is_monochrome};
use serde::Serialize;
use std::collections::HashSet;
use std::sync::Arc;

/// The id of `"Default (camera matrix)"` in `profiles` and `profile`.
const MATRIX_ID: &str = "camera-matrix";

/// The profile a `profile` command names.
#[derive(Clone, Debug, PartialEq)]
pub enum ProfileTarget {
    /// `id` as `profiles` lists it.
    Id(String),
    /// The name as the Profile menu shows it, in any case, or part of it when
    /// only one fitting profile has it; `group` narrows the search to one submenu.
    Name { name: String, group: Option<String> },
    /// Keep the open photo's active profile (for amount-only updates).
    Current,
}

/// One profile entry in the open photo's Develop profile list, ordered as the
/// Develop Profile menu shows it.
#[derive(Clone, Debug)]
pub struct ProfileCandidate {
    id: String,
    name: String,
    raw_name: String,
    short_name: Option<String>,
    group: Option<String>,
    section: Option<String>,
    profile: Option<Arc<CameraProfile>>,
}

/// A camera profile as `profiles` lists it.
#[derive(Debug, Serialize)]
pub struct ProfileSummary {
    id: String,
    name: String,
    /// The Profile menu submenu group, or `null` for top-level profiles.
    group: Option<String>,
    /// Optional section heading inside `group`, when the menu groups variants.
    #[serde(skip_serializing_if = "Option::is_none")]
    section: Option<String>,
    /// Whether this profile supports Profile Amount (`0..=200` percent).
    supports_amount: bool,
    /// Whether choosing this profile switches the photo to Black & White.
    monochrome: bool,
    /// Whether this profile is currently active on the open photo.
    active: bool,
}

/// The profile left active after a `profile` command.
#[derive(Debug, Serialize)]
pub struct AppliedProfile {
    /// The profile's id from `profiles`, or `null` when adjusting amount on an
    /// embedded profile not present in the open photo's listed profiles.
    id: Option<String>,
    name: String,
    group: Option<String>,
    supports_amount: bool,
    /// Profile Amount in displayed percent (`0..=200`) when `supports_amount`
    /// is true; `null` otherwise.
    amount: Option<f64>,
    /// Whether the recipe changed.
    changed: bool,
}

/// Converts a recipe's `profile_amount` (`0.0..=2.0`) into displayed percent
/// (`0..=200`), rounded to three decimal places to strip f32 noise.
fn displayed_amount(amount: f32) -> f64 {
    (f64::from(amount) * 100. * 1000.).round() / 1000.
}

/// The current profile name and displayed Profile Amount for [`super::reply::State`].
pub(crate) fn current_state(
    recipe: &Recipe,
    metadata: Option<&Metadata>,
    groups: &Groups,
) -> (Option<String>, Option<f64>) {
    let Some(metadata) = metadata else {
        return (None, None);
    };
    match recipe.profile.as_deref() {
        Some(profile) => (
            Some(groups.entry(profile).title),
            profile
                .supports_amount()
                .then(|| displayed_amount(recipe.profile_amount)),
        ),
        None => ((!metadata.is_rendered()).then(|| MATRIX.to_owned()), None),
    }
}

/// Builds the ordered, deduplicated list of profiles that fit the open photo,
/// matching the Develop Profile menu's order (`Default (camera matrix)` first on
/// RAW photos, then top-level profiles, then grouped looks).
pub fn candidates(
    profiles: &[Arc<CameraProfile>],
    groups: &Groups,
    include_matrix: bool,
) -> Vec<ProfileCandidate> {
    let Layout {
        favorites: _,
        top,
        groups: grouped,
    } = layout(profiles, groups, &MenuChoices::default());
    let mut used = HashSet::new();
    let mut unique_id = |base: String| -> String {
        if used.insert(base.clone()) {
            return base;
        }
        let mut n = 2usize;
        loop {
            let candidate = format!("{base}#{n}");
            if used.insert(candidate.clone()) {
                return candidate;
            }
            n += 1;
        }
    };

    let mut out = Vec::with_capacity(profiles.len() + usize::from(include_matrix));
    if include_matrix {
        let id = unique_id(MATRIX_ID.to_owned());
        out.push(ProfileCandidate {
            id,
            name: MATRIX.to_owned(),
            raw_name: MATRIX.to_owned(),
            short_name: None,
            group: None,
            section: None,
            profile: None,
        });
    }

    let mut push_profile = |profile: &Arc<CameraProfile>| {
        let entry = groups.entry(profile);
        let uuid = profile.enhanced.as_ref().map(|look| look.uuid.as_str());
        let id = unique_id(crate::camera_profiles::manage::key(&entry.title, uuid));
        out.push(ProfileCandidate {
            id,
            name: entry.title,
            raw_name: profile.name.clone(),
            short_name: entry.short,
            group: entry.group,
            section: entry.section,
            profile: Some(Arc::clone(profile)),
        });
    };

    for (_, profile) in top {
        push_profile(profile);
    }
    for (_, sections) in grouped {
        for (_, items) in sections {
            for (_, profile) in items {
                push_profile(profile);
            }
        }
    }
    out
}

/// The open photo's profiles in `group` (any case), or all of them, with the
/// currently active profile marked.
pub fn summaries(
    candidates: &[ProfileCandidate],
    current: Option<&Arc<CameraProfile>>,
    group: Option<&str>,
) -> Vec<ProfileSummary> {
    candidates
        .iter()
        .filter(|c| group.is_none_or(|g| c.group.as_deref().is_some_and(|cg| same_group(cg, g))))
        .map(|c| ProfileSummary {
            id: c.id.clone(),
            name: c.name.clone(),
            group: c.group.clone(),
            section: c.section.clone(),
            supports_amount: c.profile.as_ref().is_some_and(|p| p.supports_amount()),
            monochrome: is_monochrome(c.profile.as_deref()),
            active: same(current, c.profile.as_ref()),
        })
        .collect()
}

/// Builds the [`AppliedProfile`] result from the recipe left active after a
/// `profile` command.
pub fn applied(
    recipe: &Recipe,
    metadata: Option<&Metadata>,
    groups: &Groups,
    candidates: &[ProfileCandidate],
    changed: bool,
) -> AppliedProfile {
    let (name, amount) = current_state(recipe, metadata, groups);
    let group = recipe
        .profile
        .as_deref()
        .and_then(|p| groups.entry(p).group);
    let supports_amount = recipe
        .profile
        .as_deref()
        .is_some_and(CameraProfile::supports_amount);
    let id = candidates
        .iter()
        .find(|c| same(recipe.profile.as_ref(), c.profile.as_ref()))
        .map(|c| c.id.clone());
    AppliedProfile {
        id,
        name: name.unwrap_or_default(),
        group,
        supports_amount,
        amount,
        changed,
    }
}

/// Whether `asked` names `group`, in any case of any script.
fn same_group(group: &str, asked: &str) -> bool {
    group.to_lowercase() == asked.to_lowercase()
}

/// Resolves `target` against the open photo's fitting `candidates` and returns
/// the chosen profile (`None` for `"Default (camera matrix)"`).
pub fn find(
    candidates: &[ProfileCandidate],
    target: &ProfileTarget,
) -> Result<Option<Arc<CameraProfile>>> {
    find_candidate(candidates, target).map(|c| c.profile.clone())
}

fn find_candidate<'a>(
    candidates: &'a [ProfileCandidate],
    target: &ProfileTarget,
) -> Result<&'a ProfileCandidate> {
    let (wanted, group) = match target {
        ProfileTarget::Id(id) => {
            return candidates.iter().find(|c| c.id == *id).ok_or_else(|| {
                Error::new(
                    "not_found",
                    "No profile with this id fits the open photo; list profiles",
                )
            });
        }
        ProfileTarget::Name { name, .. } if name.trim().is_empty() => {
            return Err(Error::new("invalid_request", "The profile name is empty"));
        }
        ProfileTarget::Name { name, group } => (name.trim().to_lowercase(), group.as_deref()),
        ProfileTarget::Current => {
            return Err(Error::new(
                "invalid_request",
                "profile requires id, name or amount",
            ));
        }
    };

    let in_group: Vec<&ProfileCandidate> = candidates
        .iter()
        .filter(|c| group.is_none_or(|g| c.group.as_deref().is_some_and(|cg| same_group(cg, g))))
        .collect();

    let matches_exact = |c: &ProfileCandidate| {
        c.name.to_lowercase() == wanted
            || c.raw_name.to_lowercase() == wanted
            || (group.is_some()
                && c.short_name
                    .as_deref()
                    .is_some_and(|s| s.to_lowercase() == wanted))
    };
    let matches_part = |c: &ProfileCandidate| {
        c.name.to_lowercase().contains(&wanted)
            || c.raw_name.to_lowercase().contains(&wanted)
            || (group.is_some()
                && c.short_name
                    .as_deref()
                    .is_some_and(|s| s.to_lowercase().contains(&wanted)))
    };

    let exact: Vec<&ProfileCandidate> = in_group
        .iter()
        .copied()
        .filter(|c| matches_exact(c))
        .collect();
    let matches = if exact.is_empty() {
        in_group.into_iter().filter(|c| matches_part(c)).collect()
    } else {
        exact
    };

    match matches[..] {
        [] => Err(Error::new(
            "not_found",
            "No profile matching this name fits the open photo; list profiles",
        )),
        [one] => Ok(one),
        ref many => {
            let listed: Vec<String> = many
                .iter()
                .take(5)
                .map(|c| match &c.group {
                    Some(g) => format!("{g} / {}", c.name),
                    None => c.name.clone(),
                })
                .collect();
            Err(Error::new(
                "ambiguous",
                format!(
                    "{} profiles match ({}{}); add a group or use an id",
                    many.len(),
                    listed.join(", "),
                    if many.len() > 5 { ", …" } else { "" }
                ),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw_metadata() -> Metadata {
        Metadata {
            make: "Test".into(),
            model: "Camera".into(),
            cam_xyz: [[0.8, -0.2, -0.1], [-0.3, 1.1, 0.2], [-0.05, 0.15, 0.6]],
            ..Default::default()
        }
    }

    fn listed_library() -> crate::camera_profiles::Listed {
        let temp = tempfile::tempdir().unwrap();
        let library = temp.path().join("library");
        let mut picks = Vec::new();
        for (folder, name, shift) in [
            ("Pack B/Cube Files", "Warm", 0.1),
            ("Pack B/Cube Files", "Portra", 0.4),
            ("Film", "Portra", 0.5),
        ] {
            let dir = temp.path().join(folder);
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join(format!("{name}.cube"));
            let mut text = String::from("LUT_3D_SIZE 2\n");
            for b in [0., 1.] {
                for g in [0., 1.] {
                    for r in [0f32, 1.] {
                        text += &format!("{} {g} {b}\n", (r + shift).min(1.));
                    }
                }
            }
            std::fs::write(&path, text).unwrap();
            picks.push(path);
        }
        crate::camera_profiles::import_into_dir(&picks, &library, Default::default()).unwrap();
        crate::camera_profiles::listed_from(&[library], &raw_metadata())
    }

    #[test]
    fn candidates_assign_unique_ids_and_exclude_matrix_when_rendered() {
        let listed = listed_library();
        let raw = candidates(&listed.profiles, &listed.groups, true);
        assert_eq!(raw[0].id, MATRIX_ID);
        assert_eq!(raw[0].name, MATRIX);
        assert!(raw[0].profile.is_none());

        let unique: HashSet<&str> = raw.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(unique.len(), raw.len(), "every profile id must be unique");

        let rendered = candidates(&listed.profiles, &listed.groups, false);
        assert!(rendered.iter().all(|c| c.id != MATRIX_ID));
    }

    #[test]
    fn find_resolves_by_id_exact_name_group_and_unique_substring() {
        let listed = listed_library();
        let all = candidates(&listed.profiles, &listed.groups, true);

        assert_eq!(
            find_candidate(&all, &ProfileTarget::Id(MATRIX_ID.into()))
                .unwrap()
                .name,
            MATRIX
        );
        // Any filesystem path is never looked up outside the open photo's list.
        assert_eq!(
            find_candidate(&all, &ProfileTarget::Id("/etc/hosts".into()))
                .unwrap_err()
                .code,
            "not_found"
        );
        assert_eq!(
            find_candidate(
                &all,
                &ProfileTarget::Name {
                    name: "  ".into(),
                    group: None
                }
            )
            .unwrap_err()
            .code,
            "invalid_request"
        );
        // Exact match wins over substring.
        let standard = find_candidate(
            &all,
            &ProfileTarget::Name {
                name: "rawmakase standard".into(),
                group: None,
            },
        )
        .unwrap();
        assert_eq!(standard.name, crate::camera_profiles::open::STANDARD);

        // Unique substring match works across groups.
        let warm = find_candidate(
            &all,
            &ProfileTarget::Name {
                name: "war".into(),
                group: None,
            },
        )
        .unwrap();
        assert_eq!(warm.name, "Warm");
        assert_eq!(warm.group.as_deref(), Some("Pack B"));

        // Exact match wins over another look whose title contains it.
        let pack_b_portra = find_candidate(
            &all,
            &ProfileTarget::Name {
                name: "Portra".into(),
                group: None,
            },
        )
        .unwrap();
        assert_eq!(pack_b_portra.group.as_deref(), Some("Pack B"));

        // Substring matching multiple looks is ambiguous without a group filter,
        // and unambiguous with one.
        let ambiguous = find_candidate(
            &all,
            &ProfileTarget::Name {
                name: "Port".into(),
                group: None,
            },
        )
        .unwrap_err();
        assert_eq!(ambiguous.code, "ambiguous");
        assert!(ambiguous.message.contains("Film / Portra (Film)"));
        assert!(ambiguous.message.contains("Pack B / Portra"));

        let film_portra = find_candidate(
            &all,
            &ProfileTarget::Name {
                name: "Port".into(),
                group: Some("film".into()),
            },
        )
        .unwrap();
        assert_eq!(film_portra.group.as_deref(), Some("Film"));
        assert_eq!(
            find_candidate(&all, &ProfileTarget::Id(film_portra.id.clone()))
                .unwrap()
                .id,
            film_portra.id
        );

        // Two candidates sharing an exact name in different groups are ambiguous
        // without a group filter, and unambiguous with one.
        let dup = vec![
            ProfileCandidate {
                id: "look:AAA".into(),
                name: "Classic".into(),
                raw_name: "Classic".into(),
                short_name: None,
                group: Some("Pack A".into()),
                section: None,
                profile: None,
            },
            ProfileCandidate {
                id: "look:BBB".into(),
                name: "Classic".into(),
                raw_name: "Classic".into(),
                short_name: None,
                group: Some("Pack B".into()),
                section: None,
                profile: None,
            },
        ];
        assert_eq!(
            find_candidate(
                &dup,
                &ProfileTarget::Name {
                    name: "Classic".into(),
                    group: None,
                },
            )
            .unwrap_err()
            .code,
            "ambiguous"
        );
        assert_eq!(
            find_candidate(
                &dup,
                &ProfileTarget::Name {
                    name: "Classic".into(),
                    group: Some("pack b".into()),
                },
            )
            .unwrap()
            .id,
            "look:BBB"
        );

        // A submenu short name matches only when its group is specified,
        // avoiding false exact matches across groups.
        let with_short = vec![
            ProfileCandidate {
                id: "profile:RAWmakase Color".into(),
                name: "RAWmakase Color".into(),
                raw_name: "RAWmakase Color".into(),
                short_name: None,
                group: None,
                section: None,
                profile: None,
            },
            ProfileCandidate {
                id: "profile:Camera Color".into(),
                name: "Camera Color".into(),
                raw_name: "Camera Color".into(),
                short_name: Some("Color".into()),
                group: Some("Camera (Community)".into()),
                section: None,
                profile: None,
            },
        ];
        assert_eq!(
            find_candidate(
                &with_short,
                &ProfileTarget::Name {
                    name: "Color".into(),
                    group: None,
                },
            )
            .unwrap_err()
            .code,
            "ambiguous"
        );
        assert_eq!(
            find_candidate(
                &with_short,
                &ProfileTarget::Name {
                    name: "Color".into(),
                    group: Some("Camera (Community)".into()),
                },
            )
            .unwrap()
            .id,
            "profile:Camera Color"
        );
    }

    #[test]
    fn summaries_mark_active_and_filter_by_group() {
        let listed = listed_library();
        let all = candidates(&listed.profiles, &listed.groups, true);
        let warm = find_candidate(
            &all,
            &ProfileTarget::Name {
                name: "Warm".into(),
                group: Some("Pack B".into()),
            },
        )
        .unwrap();

        let pack_b = summaries(&all, warm.profile.as_ref(), Some("pack b"));
        assert_eq!(pack_b.len(), 2);
        let warm_summary = pack_b.iter().find(|s| s.name == "Warm").unwrap();
        assert!(warm_summary.active);
        assert!(warm_summary.supports_amount);
        assert!(!warm_summary.monochrome);

        let none_active = summaries(&all, None, None);
        assert!(none_active[0].active);
        assert!(!none_active[0].supports_amount);
    }

    #[test]
    fn current_state_reports_profile_name_and_amount_when_applicable() {
        let listed = listed_library();
        let meta = raw_metadata();
        let mut recipe = Recipe::default();
        assert_eq!(current_state(&recipe, None, &listed.groups), (None, None));
        assert_eq!(
            current_state(&recipe, Some(&meta), &listed.groups),
            (Some(MATRIX.into()), None)
        );

        let standard = listed
            .profiles
            .iter()
            .find(|p| !p.supports_amount())
            .unwrap()
            .clone();
        recipe.profile = Some(standard.clone());
        recipe.profile_amount = 0.5;
        assert_eq!(
            current_state(&recipe, Some(&meta), &listed.groups),
            (Some(listed.groups.entry(&standard).title), None)
        );

        let look = listed
            .profiles
            .iter()
            .find(|p| p.supports_amount())
            .unwrap()
            .clone();
        recipe.profile = Some(look.clone());
        recipe.profile_amount = 0.35;
        assert_eq!(
            current_state(&recipe, Some(&meta), &listed.groups),
            (Some(listed.groups.entry(&look).title), Some(35.))
        );

        let rendered = Metadata {
            source: crate::camera_data::Source::Rendered,
            ..Default::default()
        };
        recipe.profile = None;
        assert_eq!(
            current_state(&recipe, Some(&rendered), &listed.groups),
            (None, None)
        );
    }
}
