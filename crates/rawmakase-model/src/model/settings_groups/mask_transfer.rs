//! How Masking goes to another photo: mask by mask, matched by name.
//!
//! A source mask replaces the target's mask of the same name, in its place,
//! or is added after the target's masks when it has none. The target's other
//! masks stay. What a mask is made of decides whether it can go at all:
//!
//! - Brushes are strokes in image space, which mean the same on another
//!   photo only when its frame has the same shape ([`Frames::same_shape`]).
//! - Gradients and ranges go as they are.
//! - Subject and Sky (and Background, an inverted Subject) are rasters of the
//!   photo a model ran on: a copy reuses the target's own raster made by the
//!   same generator, from the mask it replaces. Without one to reuse, the
//!   mask is left off until the model can run for the target.
//! - Any other raster (Object, an extension's) was picked with clicks that
//!   aren't saved and point at nothing on another photo: its mask stays on
//!   its photo, and the target's match is left as it is.
//!
//! What goes of each mask is the whole mask for Sync Now and Paste, and for
//! Auto Sync only what its step changed ([`MaskChange`]).
//!
//! Names are unique on a photo edited here: new masks and copies are
//! numbered, and a rename to a name in use is refused. An edit from an
//! earlier release or Lightroom can still repeat a name; of those, the n-th
//! of the source's goes to the n-th of the target's where it has one, else to
//! the first not yet replaced, which can guess wrong after a rename or a
//! delete.
use super::super::masks::{
    self, BitmapMask, FEATURE_SKY, FEATURE_SUBJECT, MAX_GROUPS, MaskComponent, MaskGroup, MaskId,
    MaskShape,
};
use std::collections::{BTreeMap, BTreeSet};

/// The masks a selection of [`super::SettingGroup::Masking`] takes: all but
/// those left out by name, whole, or (Auto Sync's) only those a step changed,
/// and only as much as changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MaskChoice {
    /// Masks of the source left out, by the name they show.
    left_out: BTreeSet<String>,
    /// `None`: every mask not left out, whole. `Some`: Auto Sync's, only
    /// these, each the source mask a step changed.
    changed: Option<Vec<Changed>>,
    /// Auto Sync's: masks deleted on the source that the user asked to
    /// delete from the other photos too, in the order they were deleted. They
    /// go before `changed`, so a mask deleted and made again under its name
    /// replaces the old one at the end of the list.
    deleted: Vec<Deleted>,
}

/// A mask deleted on the source, which each target deletes too.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Deleted {
    /// The name the targets have for it: the first mask of it goes.
    name: String,
    /// Its identity in the edit session, which finds the changes a joined
    /// batch was to send of it. `None`: found by its name alone.
    id: Option<MaskId>,
}

/// One source mask a step changed, and what changed in it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Changed {
    /// The name it shows on the source after the step.
    name: String,
    /// Its identity in the edit session, which finds it among masks of a
    /// repeated name. `None`: found by its name alone, the first of it.
    id: Option<MaskId>,
    change: MaskChange,
}

/// What a step changed in one mask, for Auto Sync to send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaskChange {
    /// Its parts changed, or it is new: it goes whole. Otherwise only its
    /// settings go (adjustment, Amount, inversion, visibility, filters, name),
    /// and each target keeps its own parts, moved by hand or not.
    pub whole: bool,
    /// The name it had before a rename, which the target's match still has.
    pub renamed_from: Option<String>,
    /// It is new: where the source now has more masks of its name than the
    /// target (a second copy of one mask), it is added, not put over the
    /// target's match of another.
    pub added: bool,
}

impl MaskChoice {
    /// Whether the mask that shows as `name` goes.
    pub fn includes(&self, name: &str) -> bool {
        !self.left_out.contains(name)
    }
    /// Leaves the mask that shows as `name` out, or takes it in again.
    pub fn set(&mut self, name: &str, included: bool) {
        if included {
            self.left_out.remove(name);
        } else {
            self.left_out.insert(name.to_string());
        }
    }
    /// The masks left out, by name.
    pub fn left_out(&self) -> impl Iterator<Item = &str> {
        self.left_out.iter().map(String::as_str)
    }
    /// Leaves out every mask of `names` and no other.
    pub fn with_left_out(names: impl IntoIterator<Item = String>) -> Self {
        Self {
            left_out: names.into_iter().collect(),
            changed: None,
            deleted: Vec::new(),
        }
    }
    /// Auto Sync's choice for a step from `before` to `after` that only
    /// deleted the mask that showed as `name`, which the user asked to delete
    /// from the other photos too.
    pub fn deleting(&self, before: &[MaskGroup], after: &[MaskGroup], name: &str) -> Self {
        let id = before
            .iter()
            .zip(masks::display_names(before))
            .find(|(m, n)| {
                n == name
                    && m.id
                        .is_some_and(|id| !after.iter().any(|a| a.id == Some(id)))
            })
            .and_then(|(m, _)| m.id);
        Self {
            left_out: self.left_out.clone(),
            changed: Some(Vec::new()),
            deleted: vec![Deleted {
                name: name.to_string(),
                id,
            }],
        }
    }
    /// Whether it deletes masks from the other photos.
    pub fn deletes(&self) -> bool {
        !self.deleted.is_empty()
    }
    /// Whether it renames or deletes a mask on the other photos: where a
    /// target has a mask of the new name already, what it does turns on that
    /// target, so Auto Sync sends it on its own rather than joined to others.
    pub fn renames_or_deletes(&self) -> bool {
        self.deletes()
            || self
                .changed
                .iter()
                .flatten()
                .any(|c| c.change.renamed_from.is_some())
    }
    /// Auto Sync's choice: of the masks not left out, only those `after`
    /// changed from `before`, each with what changed. A mask is followed from
    /// one to the other by its identity in the edit session, so a rename is
    /// seen as one, or by name where either side has none: a mask with an
    /// identity `before` doesn't have is new, even under a name another
    /// already has (a second copy of one mask). A deleted mask changes
    /// nothing: the other photos keep theirs, as Sync Now leaves them. Nor
    /// does an unnamed mask whose shown name moved up when another was
    /// deleted. A mask renamed from a name left out goes whole, as a mask of
    /// its own, and the targets' mask of the old name stays as it is. `None`
    /// when no mask changed.
    pub fn changed(&self, before: &[MaskGroup], after: &[MaskGroup]) -> Option<Self> {
        let before_names = masks::display_names(before);
        let after_names = masks::display_names(after);
        let mut changed = Vec::new();
        for (mask, name) in after.iter().zip(&after_names) {
            if !self.includes(name) {
                continue;
            }
            let by_name = || {
                before
                    .iter()
                    .zip(&before_names)
                    .position(|(b, n)| n == name && (mask.id.is_none() || b.id.is_none()))
            };
            let was = mask
                .id
                .and_then(|id| before.iter().position(|b| b.id == Some(id)))
                .or_else(by_name);
            let change = match was {
                None => MaskChange {
                    whole: true,
                    renamed_from: None,
                    added: true,
                },
                // Equal as saved: at most the name an unnamed mask shows moved.
                Some(i) if before[i] == *mask => continue,
                // Renamed from a name left out: the targets' mask of that name
                // stays as it is, and this one goes as a mask of its own.
                Some(i) if before_names[i] != *name && !self.includes(&before_names[i]) => {
                    MaskChange {
                        whole: true,
                        renamed_from: None,
                        added: false,
                    }
                }
                Some(i) => MaskChange {
                    whole: before[i].components != mask.components,
                    renamed_from: (before_names[i] != *name).then(|| before_names[i].clone()),
                    added: false,
                },
            };
            changed.push(Changed {
                name: name.clone(),
                id: mask.id,
                change,
            });
        }
        (!changed.is_empty()).then(|| Self {
            left_out: self.left_out.clone(),
            changed: Some(changed),
            deleted: Vec::new(),
        })
    }
    /// Takes in `later`, a choice from the step after this one's, so the two
    /// go as one: a mask either sends whole goes whole, a rename chain
    /// leads back to the name the targets still have, and a mask deleted
    /// later is deleted by that name, whatever was sent of it before. Each
    /// mask is followed by its identity, so two that come to share a name
    /// still go each to its own match.
    pub(super) fn add(&mut self, later: &Self) {
        // Each step's changes were chosen by its own scope: a mask either
        // took in goes.
        self.left_out = self
            .left_out
            .intersection(&later.left_out)
            .cloned()
            .collect();
        let (Some(mine), Some(theirs)) = (&mut self.changed, &later.changed) else {
            // Either goes whole already: every mask, whole, covers the other.
            self.changed = None;
            self.deleted.extend(later.deleted.iter().cloned());
            return;
        };
        for deleted in &later.deleted {
            // The deleted mask's own earlier change, found by its identity:
            // another mask that came to share its name keeps its own.
            let at = match deleted.id {
                Some(id) => mine.iter().position(|c| c.id == Some(id)),
                None => mine.iter().position(|c| c.name == deleted.name),
            };
            let earlier = at.map(|at| mine.remove(at).change);
            // Made since the targets were last written: they never had it.
            if earlier.as_ref().is_some_and(|c| c.added) {
                continue;
            }
            let old = earlier.and_then(|c| c.renamed_from);
            self.deleted.push(Deleted {
                name: old.unwrap_or_else(|| deleted.name.clone()),
                id: deleted.id,
            });
        }
        for later in theirs {
            // The same mask's earlier change: by identity, else by the name
            // it showed before this step.
            let shown = later.change.renamed_from.as_ref().unwrap_or(&later.name);
            let earlier = match later.id {
                Some(id) => mine.iter().position(|c| c.id == Some(id)),
                None => mine.iter().position(|c| c.id.is_none() && c.name == *shown),
            };
            let mut joined = later.clone();
            if let Some(at) = earlier {
                let earlier = mine.remove(at);
                joined.change.whole |= earlier.change.whole;
                joined.change.added |= earlier.change.added;
                // A mask made since has no name on the targets to rename.
                joined.change.renamed_from = match earlier.change.added {
                    true => None,
                    false => earlier.change.renamed_from.or(joined.change.renamed_from),
                };
            }
            mine.push(joined);
        }
    }
    /// What goes of `mask`, the source mask that shows as `name`: `None`
    /// when nothing.
    fn change(&self, mask: &MaskGroup, name: &str) -> Option<MaskChange> {
        if !self.includes(name) {
            return None;
        }
        let Some(changed) = &self.changed else {
            return Some(MaskChange {
                whole: true,
                renamed_from: None,
                added: false,
            });
        };
        changed
            .iter()
            .find(|c| match (c.id, mask.id) {
                (Some(a), Some(b)) => a == b,
                (None, _) => c.name == name,
                (Some(_), None) => false,
            })
            .map(|c| c.change.clone())
    }
}

/// The two photos' frames, as far as brushes care: whether a stroke lands on
/// the same part of the picture on both.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frames {
    /// Both frames' width over height as displayed, or `None` where a photo's
    /// size isn't known; brushes then go, as before masks went by kind.
    pub source: Option<f32>,
    pub target: Option<f32>,
}
impl Frames {
    /// Whether the frames have the same shape, within 1%: a 3:2 photo and its
    /// copy cropped by the camera to 3:2, not a 3:2 and a 4:3, nor a photo and
    /// the same camera's turned to portrait.
    pub fn same_shape(self) -> bool {
        match (self.source, self.target) {
            (Some(a), Some(b)) => (a / b - 1.).abs() <= 0.01,
            _ => true,
        }
    }
}

/// What became of one source mask on one target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaskReport {
    /// The name the mask shows on the source.
    pub name: String,
    pub outcome: MaskOutcome,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum MaskOutcome {
    /// It replaced the target's mask of its name.
    Replaced,
    /// The target had none of its name: it was added after the target's masks.
    Added,
    /// It didn't go, for this reason.
    LeftOff(LeftOff),
    /// Deleted from the target, as it was from the source.
    Deleted,
}
/// Why a mask didn't go to a photo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LeftOff {
    /// It has a brush and the photos' frames are of different shapes.
    FrameShape,
    /// It has a part picked with clicks (Object, an extension's), which point
    /// at nothing on another photo. It never goes anywhere.
    StaysOnPhoto,
    /// It has a part a model made, of this kind ("Sky"), and the target has
    /// none of its own to reuse.
    NeedsModel(&'static str),
    /// A model ran on the target for this kind ("Subject", "Sky") and found
    /// nothing to select.
    NothingFound(&'static str),
    /// The target's mask of its name has a part picked with clicks there,
    /// which a whole copy would take away.
    PickedThere,
    /// The target holds [`MAX_GROUPS`] masks already.
    NoRoom,
}

/// Outcome of generating an automatic model raster for a target photo during a
/// batch Sync or Paste.
#[derive(Clone, Debug, PartialEq)]
pub enum GeneratedRaster {
    /// Coverage generated for this target photo.
    Ready(BitmapMask),
    /// The model ran on this photo and found nothing of that kind.
    Empty,
    /// The model could not run for this photo (extension disabled, needs setup,
    /// or runtime failure).
    Unavailable,
}

/// How one part of a source mask can go.
enum Part {
    /// As it is: gradients and ranges, and brushes between frames alike.
    AsIs,
    /// Made by a model: the target's own raster of it is reused ([`whole`]).
    Model,
    Stays(LeftOff),
}
fn part(c: &MaskComponent, frames: Frames) -> Part {
    match &c.shape {
        MaskShape::Brush { .. } if !frames.same_shape() => Part::Stays(LeftOff::FrameShape),
        MaskShape::Bitmap(b) => match b.source.as_ref().map(|s| s.feature.as_str()) {
            // A raster that saved no provenance was made by Select Subject.
            None | Some(FEATURE_SUBJECT | FEATURE_SKY) => Part::Model,
            Some(_) => Part::Stays(LeftOff::StaysOnPhoto),
        },
        MaskShape::DepthRange { .. } => Part::Stays(LeftOff::StaysOnPhoto),
        _ => Part::AsIs,
    }
}
fn feature(c: &MaskComponent) -> Option<&str> {
    match &c.shape {
        MaskShape::Bitmap(b) => Some(b.source.as_ref().map_or(FEATURE_SUBJECT, |s| &s.feature)),
        _ => None,
    }
}
fn canonical_feature(feature: &str) -> &'static str {
    if feature == FEATURE_SKY {
        FEATURE_SKY
    } else {
        FEATURE_SUBJECT
    }
}
fn model_kind(feature: &str) -> &'static str {
    if feature == FEATURE_SKY {
        "Sky"
    } else {
        "Subject"
    }
}

/// Whether `mask` can go to another photo at all, whatever the photo:
/// false for one with a part picked with clicks. For Sync Scope to show it
/// as staying on its photo.
pub fn travels(mask: &MaskGroup) -> bool {
    let anywhere = Frames {
        source: None,
        target: None,
    };
    !mask
        .components
        .iter()
        .any(|c| matches!(part(c, anywhere), Part::Stays(_)))
}

/// Automatic model features (`FEATURE_SUBJECT`, `FEATURE_SKY`) that `from`'s
/// masks chosen by `choice` need generated on `to` because `to` has no raster
/// of its own to reuse for them.
pub(super) fn needed_features(
    from: &[MaskGroup],
    to: &[MaskGroup],
    choice: &MaskChoice,
    frames: Frames,
) -> Vec<&'static str> {
    let mut needed = BTreeSet::new();
    let _ = merge_inner(
        from,
        to,
        choice,
        frames,
        &BTreeMap::new(),
        Some(&mut needed),
    );
    needed.into_iter().collect()
}

/// `to`'s masks with `from`'s that `choice` takes, matched by name, and what
/// became of each of them. `generated` supplies rasters newly generated for
/// this target photo, keyed by feature (`FEATURE_SUBJECT`, `FEATURE_SKY`).
pub(super) fn merge(
    from: &[MaskGroup],
    to: &[MaskGroup],
    choice: &MaskChoice,
    frames: Frames,
    generated: &BTreeMap<&'static str, GeneratedRaster>,
) -> (Vec<MaskGroup>, Vec<MaskReport>) {
    merge_inner(from, to, choice, frames, generated, None)
}

fn merge_inner(
    from: &[MaskGroup],
    to: &[MaskGroup],
    choice: &MaskChoice,
    frames: Frames,
    generated: &BTreeMap<&'static str, GeneratedRaster>,
    mut needed: Option<&mut BTreeSet<&'static str>>,
) -> (Vec<MaskGroup>, Vec<MaskReport>) {
    let from_names = masks::display_names(from);
    let mut reports = Vec::new();
    // The masks the user deleted from every photo go first, each the first of
    // its name; a mask made again under the name is then added.
    let mut kept: Vec<(MaskGroup, String)> =
        to.iter().cloned().zip(masks::display_names(to)).collect();
    // A target's mask picked with clicks there is its own: never the copy
    // of a source mask, so neither deleted nor replaced whole by one.
    for Deleted { name, .. } in &choice.deleted {
        if let Some(at) = kept.iter().position(|(_, n)| n == name) {
            let outcome = if picked_there(&kept[at].0, frames) {
                MaskOutcome::LeftOff(LeftOff::PickedThere)
            } else {
                kept.remove(at);
                MaskOutcome::Deleted
            };
            reports.push(MaskReport {
                name: name.clone(),
                outcome,
            });
        }
    }
    let (to, to_names): (Vec<MaskGroup>, Vec<String>) = kept.into_iter().unzip();
    let to = to.as_slice();
    let mut out = to.to_vec();
    // The target's masks a source mask has replaced: no other takes them
    // again, so each goes to its own.
    let mut claimed = vec![false; to.len()];
    for (at, (mask, name)) in from.iter().zip(&from_names).enumerate() {
        let Some(change) = choice.change(mask, name) else {
            continue;
        };
        let mut report = |outcome| {
            reports.push(MaskReport {
                name: name.clone(),
                outcome,
            })
        };
        // The target's match: by the name it had before a rename, else by
        // its own. Of repeated names, the n-th of the source's goes to the
        // n-th of the target's, whether or not the masks before it go,
        // else to the first not yet replaced.
        let free =
            |wanted: &str| (0..to_names.len()).find(|&j| !claimed[j] && to_names[j] == wanted);
        let nth = from_names[..at].iter().filter(|n| *n == name).count();
        let own = (0..to_names.len())
            .filter(|&j| to_names[j] == *name)
            .nth(nth)
            .filter(|&j| !claimed[j]);
        // A rename to a name the target has already goes to that mask, as
        // one it can't follow: renaming the old one would leave two of a name.
        let by_old = change
            .renamed_from
            .as_deref()
            .filter(|_| !to_names.iter().any(|n| n == name))
            .and_then(free);
        let count = |names: &[String]| names.iter().filter(|n| *n == name).count();
        let matched = if change.added && count(&from_names) > count(&to_names) {
            None
        } else {
            by_old.or(own).or_else(|| free(name))
        };
        // A rename the target can't follow, having no mask of the old name,
        // replaces its mask of the new name whole, as Sync Now would: that
        // mask was never this one, so its parts don't stay.
        let goes_whole = change.whole || (change.renamed_from.is_some() && by_old.is_none());
        // Settings alone leave the target's own parts, so the frame's shape
        // doesn't matter to them; a part picked with clicks still keeps the
        // whole mask on its photo.
        let settings_only = matched.is_some() && !goes_whole;
        let stays = mask.components.iter().find_map(|c| match part(c, frames) {
            Part::Stays(LeftOff::FrameShape) if settings_only => None,
            Part::Stays(why) => Some(why),
            _ => None,
        });
        if let Some(why) = stays {
            report(MaskOutcome::LeftOff(why));
            continue;
        }
        // The target's own mask picked with clicks is never replaced whole:
        // its picks can't be made again from here.
        if let Some(j) = matched
            && goes_whole
            && picked_there(&to[j], frames)
        {
            claimed[j] = true;
            report(MaskOutcome::LeftOff(LeftOff::PickedThere));
            continue;
        }
        if matched.is_none() && out.len() >= MAX_GROUPS {
            report(MaskOutcome::LeftOff(LeftOff::NoRoom));
            continue;
        }
        let built = match matched {
            Some(j) if !goes_whole => Ok(with_settings(&out[j], mask, name)),
            _ => whole(
                mask,
                name,
                matched.map(|j| &to[j]),
                to,
                generated,
                needed.as_deref_mut(),
            ),
        };
        let mut copy = match built {
            Ok(copy) => copy,
            Err(why) => {
                // During `needed_features`, a tentative model mask neither
                // claims `matched` nor pushes to `out`, so a later mask that
                // would take its slot if detection returns Empty still gets
                // its feature requested.
                report(MaskOutcome::LeftOff(why));
                continue;
            }
        };
        copy.filters = crate::model::filters::clone_with_fresh_ids(&copy.filters);
        match matched {
            Some(j) => {
                // The target's mask, changed: it keeps its identity.
                claimed[j] = true;
                copy.id = out[j].id;
                out[j] = copy;
                report(MaskOutcome::Replaced);
            }
            None => {
                copy.id = None;
                out.push(copy);
                report(MaskOutcome::Added);
            }
        }
    }
    (out, reports)
}

/// Whether `mask` has a part picked with clicks on its photo.
fn picked_there(mask: &MaskGroup, frames: Frames) -> bool {
    mask.components
        .iter()
        .any(|c| matches!(part(c, frames), Part::Stays(LeftOff::StaysOnPhoto)))
}

/// `target`'s mask with `source`'s settings and the name it matched by, its
/// own parts kept.
fn with_settings(target: &MaskGroup, source: &MaskGroup, name: &str) -> MaskGroup {
    MaskGroup {
        id: target.id,
        name: name.to_string(),
        components: target.components.clone(),
        invert: source.invert,
        amount: source.amount,
        adjust: source.adjust,
        curves: source.curves.clone(),
        point_colors: source.point_colors.clone(),
        hidden: source.hidden,
        filters: source.filters.clone(),
    }
}

/// `source` whole, saved with the name it matched by, its parts made by a
/// model taking their rasters from `matched` (the target's mask it replaces)
/// by ordinal position; when `source` has a single part of that feature, it
/// can also reuse another mask's raster on `to` or take a newly generated
/// raster from `generated`.
fn whole(
    source: &MaskGroup,
    name: &str,
    matched: Option<&MaskGroup>,
    to: &[MaskGroup],
    generated: &BTreeMap<&'static str, GeneratedRaster>,
    needed: Option<&mut BTreeSet<&'static str>>,
) -> Result<MaskGroup, LeftOff> {
    let mut copy = source.clone();
    copy.name = name.to_string();
    let mut totals: BTreeMap<String, usize> = BTreeMap::new();
    for c in &copy.components {
        if let Some(f) = feature(c) {
            *totals.entry(f.to_string()).or_default() += 1;
        }
    }
    let mut used: BTreeMap<String, usize> = BTreeMap::new();
    let mut local_needed: Vec<&'static str> = Vec::new();
    let mut missing = None;
    for c in &mut copy.components {
        let Some(f) = feature(c).map(str::to_string) else {
            continue;
        };
        let nth = used.entry(f.clone()).or_default();
        let single = totals.get(&f).copied().unwrap_or(0) == 1;
        let own = matched
            .and_then(|m| {
                m.components
                    .iter()
                    .filter(|t| feature(t) == Some(f.as_str()))
                    .nth(*nth)
            })
            .or_else(|| {
                single.then(|| {
                    to.iter()
                        .flat_map(|m| &m.components)
                        .find(|t| feature(t) == Some(f.as_str()))
                })?
            });
        *nth += 1;
        if let Some(own) = own {
            c.shape = own.shape.clone();
            continue;
        }
        // Multiple components of the same feature (e.g. Add Subject A minus
        // Subtract Subject B) cannot share one automatic raster; without an
        // ordinal match on the target, leave the mask off without requesting
        // any other features for it.
        if !single {
            return Err(LeftOff::NeedsModel(model_kind(&f)));
        }
        let canon = canonical_feature(&f);
        if needed.is_some() {
            local_needed.push(canon);
            missing.get_or_insert(LeftOff::NeedsModel(model_kind(&f)));
            continue;
        }
        match generated.get(canon) {
            Some(GeneratedRaster::Ready(bitmap)) => c.shape = MaskShape::Bitmap(bitmap.clone()),
            Some(GeneratedRaster::Empty) => return Err(LeftOff::NothingFound(model_kind(&f))),
            Some(GeneratedRaster::Unavailable) | None => {
                return Err(LeftOff::NeedsModel(model_kind(&f)));
            }
        }
    }
    if let Some(why) = missing {
        if let Some(set) = needed {
            set.extend(local_needed);
        }
        return Err(why);
    }
    Ok(copy)
}

/// What became of the masks a batch sent, over every photo, for one line in
/// the status bar: "Radial Gradient replaced on 3 photos and added to 2 ·
/// Brush left off 1 photo (different frame shape)".
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MaskTally {
    /// By mask name, in the order first met, how many photos each outcome
    /// had.
    masks: Vec<(String, BTreeMap<MaskOutcome, usize>)>,
}
impl MaskTally {
    /// Counts one photo's reports: two masks of one name with one outcome
    /// there count the photo once.
    pub fn add(&mut self, reports: &[MaskReport]) {
        let mut counted = BTreeSet::new();
        for r in reports {
            if !counted.insert((r.name.as_str(), r.outcome)) {
                continue;
            }
            let at = match self.masks.iter().position(|(n, _)| *n == r.name) {
                Some(at) => at,
                None => {
                    self.masks.push((r.name.clone(), BTreeMap::new()));
                    self.masks.len() - 1
                }
            };
            *self.masks[at].1.entry(r.outcome).or_default() += 1;
        }
    }
    pub fn is_empty(&self) -> bool {
        self.masks.is_empty()
    }
    /// Only what Auto Sync, which says nothing of the masks it rewrote, still
    /// says: a mask added to other photos, deleted from them or left off.
    pub fn noteworthy(&self) -> Self {
        Self {
            masks: self
                .masks
                .iter()
                .map(|(name, outcomes)| {
                    let kept = outcomes
                        .iter()
                        .filter(|(o, _)| **o != MaskOutcome::Replaced)
                        .map(|(o, n)| (*o, *n))
                        .collect::<BTreeMap<_, _>>();
                    (name.clone(), kept)
                })
                .filter(|(_, kept)| !kept.is_empty())
                .collect(),
        }
    }
    /// Whether any mask was left off a photo.
    pub fn any_left_off(&self) -> bool {
        self.masks
            .iter()
            .any(|(_, o)| o.keys().any(|k| matches!(k, MaskOutcome::LeftOff(_))))
    }
    /// What became of the masks, a sentence for each mask and outcome: with
    /// `counted`, for a batch, how many photos each ("Radial Gradient replaced
    /// on 3 photos"), and without, for one photo ("Radial Gradient replaced").
    pub fn sentences(&self, counted: bool) -> Vec<String> {
        let count = |n: usize| match counted {
            false => String::new(),
            true if n == 1 => " 1 photo".to_string(),
            true => format!(" {n} photos"),
        };
        let mut out = Vec::new();
        for (name, outcomes) in &self.masks {
            let replaced = outcomes.get(&MaskOutcome::Replaced).copied();
            let added = outcomes.get(&MaskOutcome::Added).copied();
            match (replaced, added) {
                (Some(r), Some(a)) if counted => {
                    out.push(format!("{name} replaced on{} and added to {a}", count(r)))
                }
                (Some(_), Some(_)) => out.push(format!("{name} replaced")),
                (Some(r), None) => out.push(format!("{name} replaced{}", on(&count(r)))),
                (None, Some(a)) => out.push(format!("{name} added{}", to(&count(a)))),
                (None, None) => {}
            }
            if let Some(n) = outcomes.get(&MaskOutcome::Deleted) {
                out.push(format!("{name} deleted{}", from(&count(*n))));
            }
            for (outcome, n) in outcomes {
                let MaskOutcome::LeftOff(why) = outcome else {
                    continue;
                };
                out.push(match why {
                    LeftOff::StaysOnPhoto => format!("{name} stays on its photo"),
                    LeftOff::FrameShape => {
                        format!("{name} left off{} (different frame shape)", count(*n))
                    }
                    LeftOff::NeedsModel(kind) => {
                        format!("{name} left off{} (needs Select {kind} there)", count(*n))
                    }
                    LeftOff::NothingFound(kind) => {
                        format!("{name} left off{} (no {kind} found)", count(*n))
                    }
                    LeftOff::PickedThere => {
                        format!("{name} left off{} (picked with clicks there)", count(*n))
                    }
                    LeftOff::NoRoom => {
                        format!("{name} left off{} ({MAX_GROUPS} masks already)", count(*n))
                    }
                });
            }
        }
        out
    }
}
fn on(count: &str) -> String {
    if count.is_empty() {
        String::new()
    } else {
        format!(" on{count}")
    }
}
fn from(count: &str) -> String {
    if count.is_empty() {
        String::new()
    } else {
        format!(" from{count}")
    }
}
fn to(count: &str) -> String {
    if count.is_empty() {
        String::new()
    } else {
        format!(" to{count}")
    }
}

#[cfg(test)]
#[path = "mask_transfer_tests.rs"]
mod tests;
