//! Merging folders in the app: what the question to move folders says and
//! offers when a folder of the same name is already where one goes, and
//! what the top bar says afterwards. Which files merge, clash or stay is
//! `catalog::file_ops::merge`'s; nothing here reads files.
use super::{Verb, names_line};
use crate::app::ui::design::{Tone, space, text};
use crate::app::ui::widgets;
use crate::catalog::file_ops::{
    Collisions, Duplicates, ItemResult, MergeChoice, MergeCounts, Outcome, Plan,
};
use eframe::egui;

/// What a run merged, as the question it was confirmed in had it: each
/// folder's counts, and the choice made (`None` when the folders were left
/// where they are).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::app) struct Merged {
    pub counts: Vec<MergeCounts>,
    pub choice: Option<MergeChoice>,
}

impl Merged {
    /// What `plan`, about to run, merges.
    pub(super) fn of(plan: &Plan) -> Self {
        Self {
            counts: plan.summary().merges.clone(),
            choice: plan.merging(),
        }
    }
}

/// The choice a question about merging starts with: merge, and leave every
/// clash where it is.
pub(super) const FIRST_CHOICE: MergeChoice = MergeChoice {
    duplicates: Duplicates::Leave,
    collisions: Collisions::Leave,
};

/// Whether every folder of `plan` would be merged (none moves whole): the
/// question then asks only that, and declining is Cancel.
pub(super) fn only_merges(plan: &Plan) -> bool {
    let s = plan.summary();
    !s.merges.is_empty() && s.folders.is_empty()
}

/// "3 photos", "1 photo".
fn photos(n: usize) -> String {
    widgets::plural(n, "photo", "photos")
}

/// What the question says of the merges, above its choices: which folders
/// are already there, and what merging moves.
pub(super) fn lines(plan: &Plan, into: &str) -> Vec<String> {
    let s = plan.summary();
    let mut lines = Vec::new();
    let moving: usize = s.merges.iter().map(|m| m.photos).sum();
    match s.merges.as_slice() {
        [] => return lines,
        [one] if only_merges(plan) => lines.push(format!(
            "“{}” is already in “{into}”. Merging moves {} and the folders in it into that folder; nothing there is replaced.",
            one.folder,
            photos(moving),
        )),
        several => {
            let folders: Vec<String> = several.iter().map(|m| m.folder.clone()).collect();
            lines.push(format!(
                "Already in “{into}”: {}. Merging moves {} into {}; nothing there is replaced.",
                names_line(&folders),
                photos(moving),
                if several.len() == 1 {
                    "the folder of its name"
                } else {
                    "the folders of their names"
                },
            ));
        }
    }
    lines
}

/// What stays where it is whatever is chosen, for the question: the first
/// three by path, with why, and how many more.
fn left_line(counts: &[MergeCounts]) -> Option<String> {
    let left: Vec<String> = counts
        .iter()
        .flat_map(|m| {
            m.left
                .iter()
                .map(move |(path, why)| format!("{}/{path} ({why})", m.folder))
        })
        .collect();
    let shown: Vec<&str> = left.iter().take(3).map(String::as_str).collect();
    match left.len() {
        0 => None,
        n if n > 3 => Some(format!(
            "Staying where they are: {} and {} more.",
            shown.join(", "),
            n - 3
        )),
        _ => Some(format!("Staying where they are: {}.", shown.join(", "))),
    }
}

/// What the question says of the `kept` of `duplicates` that stay even
/// when duplicates go to the Trash.
pub(super) fn kept_line(kept: usize, duplicates: usize) -> String {
    let (who, have) = match (kept, kept == duplicates) {
        (1, true) => ("It stays".to_string(), "it has"),
        (_, true) => ("They all stay".to_string(), "they have"),
        (1, false) => ("1 of them stays".to_string(), "it has"),
        (n, false) => (format!("{n} of them stay"), "they have"),
    };
    format!(
        "{who} even so: {have} work in the catalog the Trash would lose (an edit, metadata, a rating, keywords, collections or virtual copies), the copy there isn't in the catalog, or the drive has no Trash."
    )
}

/// The question's choices for merging, drawn below its lines: whether to
/// merge at all (when some folders move whole beside them), and what to do
/// with duplicates and with names taken by other files. Changes `plan`'s
/// choice as they are clicked.
pub(super) fn choices(ui: &mut egui::Ui, plan: &mut Plan) {
    let counts = plan.summary().merges.clone();
    if counts.is_empty() {
        return;
    }
    let palette = crate::app::ui::theme::palette(ui.ctx());
    let label = |ui: &mut egui::Ui, line: String, tone: Tone| {
        ui.label(
            egui::RichText::new(line)
                .size(text::LABEL)
                .color(palette.tone(tone)),
        );
    };
    let before = plan.merging();
    let mut merging = before.is_some();
    let mut choice = before.unwrap_or(FIRST_CHOICE);
    ui.add_space(space::M);
    if !only_merges(plan) {
        ui.horizontal(|ui| {
            ui.radio_value(
                &mut merging,
                true,
                if counts.len() == 1 {
                    "Merge it"
                } else {
                    "Merge them"
                },
            );
            ui.radio_value(
                &mut merging,
                false,
                if counts.len() == 1 {
                    "Leave it where it is"
                } else {
                    "Leave them where they are"
                },
            );
        });
    }
    let duplicates: usize = counts.iter().map(|m| m.duplicates).sum();
    let kept: usize = counts.iter().map(|m| m.duplicates_kept).sum();
    let collisions: usize = counts.iter().map(|m| m.collisions).sum();
    let unnamed: usize = counts.iter().map(|m| m.collisions_unnamed).sum();
    if merging && duplicates > 0 {
        ui.add_space(space::M);
        label(
            ui,
            format!(
                "{} already there, with the same contents (compared byte for byte):",
                widgets::plural(duplicates, "photo is", "photos are")
            ),
            Tone::STRONG,
        );
        let (leave, trash) = match duplicates {
            1 => (
                "Leave it where it is",
                "Put the moved one in the Trash; the one there stays",
            ),
            _ => (
                "Leave them where they are",
                "Put the moved ones in the Trash; the ones there stay",
            ),
        };
        ui.radio_value(&mut choice.duplicates, Duplicates::Leave, leave);
        ui.radio_value(&mut choice.duplicates, Duplicates::Trash, trash);
        if kept > 0 {
            label(ui, kept_line(kept, duplicates), Tone::MUTED);
        }
    }
    if merging && collisions > 0 {
        ui.add_space(space::M);
        label(
            ui,
            format!(
                "{} the name of a different file there:",
                widgets::plural(collisions, "photo has", "photos have")
            ),
            Tone::STRONG,
        );
        let (leave, both) = match collisions {
            1 => (
                "Leave it where it is",
                "Keep both: the moved one gets the next free number (-2, -3…), as do its sidecars",
            ),
            _ => (
                "Leave them where they are",
                "Keep both: the moved ones get the next free number (-2, -3…), as do their sidecars",
            ),
        };
        ui.radio_value(&mut choice.collisions, Collisions::Leave, leave);
        ui.radio_value(&mut choice.collisions, Collisions::KeepBoth, both);
        if unnamed > 0 {
            label(
                ui,
                format!(
                    "{} can't be given a free name there, and stays.",
                    widgets::plural(unnamed, "photo", "photos")
                ),
                Tone::MUTED,
            );
        }
    }
    if merging {
        if let Some(line) = left_line(&counts) {
            ui.add_space(space::M);
            label(ui, line, Tone::MUTED);
        }
        ui.add_space(space::S);
        label(
            ui,
            "A folder with anything left in it stays where it is; one left empty goes to the Trash."
                .into(),
            Tone::MUTED,
        );
    }
    let after = merging.then_some(choice);
    if after != before {
        plan.choose(after);
    }
}

/// The question's choices as text, for tests: each offered with whether it
/// is chosen.
#[cfg(test)]
pub(super) fn choices_offered(plan: &Plan) -> Vec<String> {
    let counts = &plan.summary().merges;
    let mut offered = Vec::new();
    let choice = plan.merging();
    let mark = |on: bool, text: &str| format!("{} {text}", if on { "(•)" } else { "( )" });
    if !only_merges(plan) {
        offered.push(mark(choice.is_some(), "Merge"));
    }
    let Some(choice) = choice else {
        return offered;
    };
    if counts.iter().any(|m| m.duplicates > 0) {
        offered.push(mark(
            choice.duplicates == Duplicates::Leave,
            "Leave duplicates",
        ));
        offered.push(mark(
            choice.duplicates == Duplicates::Trash,
            "Trash duplicates",
        ));
    }
    if counts.iter().any(|m| m.collisions > 0) {
        offered.push(mark(
            choice.collisions == Collisions::Leave,
            "Leave collisions",
        ));
        offered.push(mark(choice.collisions == Collisions::KeepBoth, "Keep both"));
    }
    offered
}

/// What the top bar says of `merged`'s folders after `outcome`: what moved
/// into each, what went to the Trash, and what stayed where it was and why;
/// or, when none of their steps ran though some had work to do (the run
/// stopped before them, or refused to start), that they weren't merged.
pub(super) fn outcome_text(outcome: &Outcome, verb: &Verb, merged: &Merged, into: &str) -> String {
    let Some(choice) = merged.choice else {
        return String::new();
    };
    if merged.counts.is_empty() {
        return String::new();
    }
    // The chosen folders, which moved whole, aren't among what merged.
    let top: Vec<(crate::catalog::RootId, String)> = match verb {
        Verb::MoveFolders { folders, .. } | Verb::MoveBeside { folders, .. } => folders.clone(),
        _ => Vec::new(),
    };
    let merging: Vec<&crate::catalog::file_ops::ItemOutcome> = outcome
        .items
        .iter()
        .filter(|i| i.folder.as_ref().is_none_or(|f| !top.contains(f)))
        .collect();
    let folders: Vec<String> = merged.counts.iter().map(|m| m.folder.clone()).collect();
    let work = merged.counts.iter().any(|m| {
        m.photos > 0
            || (choice.duplicates == Duplicates::Trash && m.duplicates > m.duplicates_kept)
            || (choice.collisions == Collisions::KeepBoth && m.collisions > m.collisions_unnamed)
    });
    if merging.is_empty() && (work || outcome.stopped.is_some()) {
        return match folders.as_slice() {
            [one] => format!("Folder {one} not merged into the folder of its name in {into}"),
            _ => format!(
                "{} not merged into the folders of their names in {into}",
                names_line(&folders)
            ),
        };
    }
    let moved: usize = merging
        .iter()
        .filter(|i| matches!(i.result, ItemResult::Moved { .. } | ItemResult::FolderMoved))
        .map(|i| i.photos.len())
        .sum();
    let trashed: usize = merging
        .iter()
        .filter(|i| i.result == ItemResult::Trashed && !i.photos.is_empty())
        .count();
    // A folder a merge emptied, put in the Trash, is the one item of a
    // merge with neither a folder nor photos.
    let emptied =
        |i: &crate::catalog::file_ops::ItemOutcome| i.folder.is_none() && i.photos.is_empty();
    let not_moved: Vec<&str> = merging
        .iter()
        .filter(|i| !emptied(i))
        .filter_map(|i| match (&i.result, &i.folder) {
            (ItemResult::Unchanged(why), None) => Some(why.as_deref().unwrap_or("unchanged")),
            _ => None,
        })
        .collect();
    let emptied_left: Vec<String> = merging
        .iter()
        .filter(|i| emptied(i))
        .filter_map(|i| match &i.result {
            ItemResult::Unchanged(why) => Some(why.clone().unwrap_or_else(|| "unchanged".into())),
            ItemResult::NeedsRecovery(why) => Some(why.clone()),
            ItemResult::Kept => Some("kept as it is".into()),
            ItemResult::Interrupted => Some("interrupted".into()),
            _ => None,
        })
        .collect();
    let mut text = match folders.as_slice() {
        [one] => format!("Merged {one} into the folder of its name in {into}"),
        _ => format!(
            "Merged {} into the folders of their names in {into}",
            names_line(&folders)
        ),
    };
    text.push_str(&format!(": {} moved", photos(moved)));
    if trashed > 0 {
        text.push_str(&format!(
            ", {} already there moved to the Trash",
            widgets::plural(trashed, "duplicate", "duplicates")
        ));
    }
    if let Some(first) = not_moved.first() {
        text.push_str(&format!(
            " · {} not moved: {first}",
            photos(not_moved.len())
        ));
    }
    if let Some(first) = emptied_left.first() {
        let left = match emptied_left.len() {
            1 => "1 emptied folder left where it is".to_string(),
            n => format!("{n} emptied folders left where they are"),
        };
        text.push_str(&format!(" · {left}: {first}"));
    }
    // A folder in them that was to move whole, or photos that were to
    // move, and didn't.
    for i in merging.iter().filter(|i| !emptied(i)) {
        let why = match &i.result {
            ItemResult::Unchanged(why) if i.folder.is_some() => {
                why.clone().unwrap_or_else(|| "unchanged".into())
            }
            ItemResult::NeedsRecovery(why) => why.clone(),
            ItemResult::Kept => "kept as it is".into(),
            ItemResult::Interrupted => "interrupted".into(),
            _ => continue,
        };
        let name = match &i.folder {
            Some((_, from)) => format!("Folder {}", from.rsplit('/').next().unwrap_or_default()),
            None => widgets::plural(i.photos.len().max(1), "photo", "photos"),
        };
        text.push_str(&format!(" · {name} not moved: {why}"));
    }
    for m in &merged.counts {
        let mut stayed = Vec::new();
        let duplicates = match choice.duplicates {
            Duplicates::Leave => m.duplicates,
            Duplicates::Trash => m.duplicates_kept,
        };
        if duplicates > 0 {
            stayed.push(format!(
                "{} already there",
                widgets::plural(duplicates, "duplicate", "duplicates")
            ));
        }
        let collisions = match choice.collisions {
            Collisions::Leave => m.collisions,
            Collisions::KeepBoth => m.collisions_unnamed,
        };
        if collisions > 0 {
            stayed.push(format!(
                "{} whose name is taken there",
                widgets::plural(collisions, "photo", "photos")
            ));
        }
        if let Some((path, why)) = m.left.first() {
            stayed.push(match m.left.len() {
                1 => format!("{path} ({why})"),
                n => format!("{path} ({why}) and {} more", n - 1),
            });
        }
        if !stayed.is_empty() {
            text.push_str(&format!(" · Left in {}: {}", m.folder, stayed.join(", ")));
        }
    }
    text
}
