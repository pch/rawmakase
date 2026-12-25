//! Grouping faces by person: unnamed faces into groups of similar ones, and faces
//! suggested for the people already named. Pure and deterministic: the same faces,
//! confirmations and rejections give the same groups and suggestions in whatever order
//! they arrive.
//!
//! **Groups** are density clusters (DBSCAN's, as Immich's incremental variant, over
//! each face's nearest neighbours): two unnamed faces at most [`GroupingParams::link`]
//! apart are neighbours, and each face keeps its [`NEAREST`] nearest (the lower face
//! id on a tie); a face with at least [`GroupingParams::min_group`] neighbours, itself
//! included, is a core; a core and the cores among its nearest neighbours are one
//! group; a face that is no core joins the group of its nearest core neighbour and is
//! in none without one. So a group starts only where that many faces are close to
//! each other, and what is kept grows with the faces, not with their square.
//!
//! **Suggestions** are never assignments: a face is suggested for a person when its
//! [`GroupingParams::votes`] nearest confirmed faces of theirs (of at most
//! [`EXEMPLARS`] of them, chosen to cover how they look: [`exemplars_of`]) are each within
//! [`GroupingParams::suggest`], and their mean distance is smaller by at least
//! [`GroupingParams::margin`] than the next person's. A face rejected for a person is
//! never suggested for them, nor do they stand in another's way for it. Nor is a face
//! nearer one rejected for them than to any of their exemplars: the frames of a burst
//! are faces of their own, so without this each frame of one person had to be said
//! not to be another person on its own.
//!
//! [`Grouper`] keeps each unnamed face's nearest neighbours, so adding faces costs a
//! distance to each face already there (shared between threads when there are many),
//! and removing one costs a distance to each face for those that had it among theirs.
//! It keeps each face's two best people too: a face added is compared with every
//! person, and a person whose confirmed faces change with every face. The groups are
//! read off the neighbours, which are the same however they were built. A face's
//! group keeps its id while the group lasts: the faces of a group are given the id
//! most of them had (the bigger group first), else a new one above every id given
//! this session and every id the faces were stored with ([`Grouper::resuming`]).

use crate::embed::cosine_distance;
use crate::manifest::GroupingParams;
use rawmakase_cancel::Cancel;
use std::collections::{BTreeMap, BTreeSet};

/// How many nearest neighbours each unnamed face keeps: at least as many as a core
/// needs.
pub const NEAREST: usize = 16;

/// How many of a person's confirmed faces a face is compared with, at most: enough
/// to cover how someone with thousands of photos looks over the years, with glasses
/// or without, in any light, while a face costs a bounded number of comparisons.
pub const EXEMPLARS: usize = 256;

/// A face as grouping sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct FaceEntry {
    /// The face's own id, which orders ties.
    pub id: i64,
    /// Its unit vector.
    pub embedding: Vec<f32>,
    /// Its box's shorter side in the pixels of the image it was found in.
    pub pixels: f32,
    /// The person it is confirmed as; `None` for an unnamed face.
    pub person: Option<i64>,
}

/// A face's suggested person, and how far it is from them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Suggestion {
    pub person: i64,
    pub distance: f32,
}

/// The groups of unnamed faces (face to group) and the suggestions (face to person).
/// Faces in neither are left out.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Grouping {
    pub groups: BTreeMap<i64, i64>,
    pub suggestions: BTreeMap<i64, Suggestion>,
}

impl Grouping {
    /// The groups as sets of faces, the first face of each first: what two groupings
    /// share whatever ids they gave.
    pub fn partition(&self) -> BTreeSet<BTreeSet<i64>> {
        let mut by_group: BTreeMap<i64, BTreeSet<i64>> = BTreeMap::new();
        for (face, group) in &self.groups {
            by_group.entry(*group).or_default().insert(*face);
        }
        by_group.into_values().collect()
    }
}

/// The faces grouped so far, kept to add to and take from.
#[derive(Debug, Clone)]
pub struct Grouper {
    params: GroupingParams,
    /// Unnamed faces big enough to group, by id.
    unnamed: BTreeMap<i64, Vec<f32>>,
    /// Each unnamed face's nearest neighbours within reach, nearest first: at most
    /// [`NEAREST`].
    pub(crate) near: BTreeMap<i64, Vec<(f32, i64)>>,
    /// Confirmed faces big enough to compare with, by id: their person, vector and
    /// size.
    confirmed: BTreeMap<i64, (i64, Vec<f32>, f32)>,
    /// Each person's exemplars ([`exemplars_of`]), worked out again when their
    /// confirmed faces change.
    exemplars: BTreeMap<i64, Vec<Vec<f32>>>,
    /// Face and person pairs a person said are not one.
    rejections: BTreeSet<(i64, i64)>,
    /// Each person's faces said not to be them, at most [`EXEMPLARS`] chosen as
    /// exemplars are: a face nearer one of these than to any of their exemplars isn't
    /// suggested for them. Worked out again when those faces change.
    negatives: BTreeMap<i64, Vec<Vec<f32>>>,
    /// Each grouped face's group as last read.
    groups: BTreeMap<i64, i64>,
    /// The highest group id given this session or stored with the faces.
    highest: i64,
    /// Each unnamed face's two nearest people (mean distance, within reach, person).
    ranks: BTreeMap<i64, Vec<(f32, bool, i64)>>,
    /// Faces whose people are to be worked out again, and people whose confirmed faces
    /// changed.
    stale: BTreeSet<i64>,
    dirty: BTreeSet<i64>,
    /// People whose faces said not to be them changed: added, taken back, or their
    /// face added or removed.
    refuted: BTreeSet<i64>,
}

/// A confirmed face as exemplars are chosen from: its id, size and vector.
type Confirmed<'a> = (i64, f32, &'a [f32]);

/// A face's distance to a person and whether it is within reach.
type Rank = (f32, bool, i64);

/// The order people rank in for a face: nearer first, then the lower id.
fn by_rank(a: &Rank, b: &Rank) -> std::cmp::Ordering {
    a.0.total_cmp(&b.0).then(a.2.cmp(&b.2))
}

impl Grouper {
    pub fn new(params: GroupingParams) -> Self {
        Self::resuming(params, BTreeMap::new())
    }

    /// A grouper that gives faces the groups `previous` had where they still hold (as
    /// stored with them), and new groups ids above all of those.
    pub fn resuming(params: GroupingParams, previous: BTreeMap<i64, i64>) -> Self {
        let highest = previous.values().copied().max().unwrap_or(0);
        Self {
            params,
            unnamed: BTreeMap::new(),
            near: BTreeMap::new(),
            confirmed: BTreeMap::new(),
            exemplars: BTreeMap::new(),
            rejections: BTreeSet::new(),
            negatives: BTreeMap::new(),
            groups: previous,
            highest,
            ranks: BTreeMap::new(),
            stale: BTreeSet::new(),
            dirty: BTreeSet::new(),
            refuted: BTreeSet::new(),
        }
    }

    /// [`Grouper::resuming`] with `faces` inserted, unless `cancel` is raised before
    /// it is done: then `None`, a grouper with only some faces' neighbours being of no
    /// use. Loading every face is grouping's long step (it grows with the square of
    /// the faces), so it stops part way rather than run on once its caller is gone.
    pub fn load(
        params: GroupingParams,
        previous: BTreeMap<i64, i64>,
        faces: &[FaceEntry],
        cancel: Cancel<'_>,
    ) -> Option<Self> {
        let mut grouper = Self::resuming(params, previous);
        grouper.insert_until(faces, cancel);
        (!cancel.is_cancelled()).then_some(grouper)
    }

    /// [`Grouper::remove`] `gone`, then [`Grouper::insert`] `faces`, unless `cancel` is
    /// raised before it is done: then `None`, as for [`Grouper::load`]. Taking the
    /// grouper keeps one that stopped part way from being used.
    pub fn update(mut self, gone: &[i64], faces: &[FaceEntry], cancel: Cancel<'_>) -> Option<Self> {
        self.remove_until(gone, cancel);
        self.insert_until(faces, cancel);
        (!cancel.is_cancelled()).then_some(self)
    }

    /// Adds faces, or replaces those it has by their id: their vectors, sizes and
    /// confirmations as they are now. A face listed twice counts as its last. A face
    /// smaller than [`GroupingParams::min_group_px`], or whose vector isn't a unit one
    /// (not finite, or cut short), is taken out and not added.
    pub fn insert(&mut self, faces: &[FaceEntry]) {
        self.insert_until(faces, Cancel::NEVER);
    }

    /// [`Grouper::insert`], each face's neighbours left out once `cancel` is raised:
    /// the grouper is then to be dropped ([`Grouper::load`]).
    fn insert_until(&mut self, faces: &[FaceEntry], cancel: Cancel<'_>) {
        let ids: Vec<i64> = faces.iter().map(|f| f.id).collect();
        self.remove_until(&ids, cancel);
        let mut last: BTreeMap<i64, &FaceEntry> = BTreeMap::new();
        for face in faces {
            last.insert(face.id, face);
        }
        let min = self.params.min_group_px;
        let mut new: BTreeSet<i64> = BTreeSet::new();
        for face in last
            .into_values()
            .filter(|f| f.pixels >= min && is_unit(&f.embedding))
        {
            match face.person {
                Some(person) => {
                    self.confirmed
                        .insert(face.id, (person, face.embedding.clone(), face.pixels));
                    self.dirty.insert(person);
                }
                None => {
                    self.unnamed.insert(face.id, face.embedding.clone());
                    self.stale.insert(face.id);
                    new.insert(face.id);
                }
            }
        }
        if new.is_empty() {
            return;
        }
        let link = self.params.link;
        let all: Vec<(i64, &[f32])> = self
            .unnamed
            .iter()
            .map(|(i, v)| (*i, v.as_slice()))
            .collect();
        let (added, before): (Vec<_>, Vec<_>) =
            all.iter().copied().partition(|(o, _)| new.contains(o));
        // The added faces' own nearest, among every face there now.
        let lists = parallel_map(added.len(), all.len(), |k| {
            if cancel.is_cancelled() {
                return Vec::new();
            }
            let (id, vector) = added[k];
            nearest(all.iter().filter(|(o, _)| *o != id).copied(), vector, link)
        });
        // The faces there before take the added ones among theirs where they are nearer.
        let offers = parallel_map(before.len(), added.len(), |k| {
            if cancel.is_cancelled() {
                return Vec::new();
            }
            let (_, vector) = before[k];
            nearest(added.iter().copied(), vector, link)
        });
        for ((id, _), offered) in before.iter().zip(offers) {
            if offered.is_empty() {
                continue;
            }
            let list = self.near.entry(*id).or_default();
            list.extend(offered);
            list.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            list.truncate(NEAREST);
        }
        for ((id, _), list) in added.iter().zip(lists) {
            self.near.insert(*id, list);
        }
    }

    /// Takes faces out: deleted, or about to be inserted again as they now are. The
    /// faces that had one among their nearest look for their nearest again.
    pub fn remove(&mut self, ids: &[i64]) {
        self.remove_until(ids, Cancel::NEVER);
    }

    /// [`Grouper::remove`], the faces that had a removed one among their nearest left
    /// without once `cancel` is raised: the grouper is then to be dropped, as after
    /// [`Grouper::insert_until`].
    fn remove_until(&mut self, ids: &[i64], cancel: Cancel<'_>) {
        // Only unnamed faces are among anyone's nearest.
        let mut gone = BTreeSet::new();
        for id in ids {
            // A face said not to be someone, removed or about to be added again,
            // changes whom it rules out.
            let refuted = self
                .rejections
                .range((*id, i64::MIN)..=(*id, i64::MAX))
                .map(|(_, person)| *person);
            self.refuted.extend(refuted);
            if let Some((person, ..)) = self.confirmed.remove(id) {
                self.dirty.insert(person);
            }
            if self.unnamed.remove(id).is_some() {
                self.near.remove(id);
                self.ranks.remove(id);
                self.stale.remove(id);
                self.groups.remove(id);
                gone.insert(*id);
            }
        }
        if gone.is_empty() {
            return;
        }
        let mut affected = BTreeSet::new();
        for (id, list) in &self.near {
            if list.iter().any(|(_, o)| gone.contains(o)) {
                affected.insert(*id);
            }
        }
        if affected.is_empty() {
            return;
        }
        let link = self.params.link;
        let affected: Vec<i64> = affected.into_iter().collect();
        let all: Vec<(i64, &[f32])> = self
            .unnamed
            .iter()
            .map(|(i, v)| (*i, v.as_slice()))
            .collect();
        let unnamed = &self.unnamed;
        let lists = parallel_map(affected.len(), all.len(), |k| {
            if cancel.is_cancelled() {
                return Vec::new();
            }
            let id = affected[k];
            nearest(
                all.iter().filter(|(o, _)| *o != id).copied(),
                &unnamed[&id],
                link,
            )
        });
        for (id, list) in affected.into_iter().zip(lists) {
            self.near.insert(id, list);
        }
    }

    /// Remembers that face `face` is not person `person`.
    pub fn reject(&mut self, face: i64, person: i64) {
        self.rejections.insert((face, person));
        self.stale.insert(face);
        self.refuted.insert(person);
    }

    /// Forgets a rejection, as when it is undone.
    pub fn unreject(&mut self, face: i64, person: i64) {
        self.rejections.remove(&(face, person));
        self.stale.insert(face);
        self.refuted.insert(person);
    }

    /// The groups and suggestions of the faces as they are now. Group ids are kept from
    /// the last call where the faces still hold them.
    pub fn grouping(&mut self) -> Grouping {
        self.grouping_of(Cancel::NEVER)
    }

    /// [`Grouper::grouping`], with the grouper, unless `cancel` is raised before the
    /// faces are ranked against the people: then `None`, a grouper with only some
    /// faces ranked being of no use.
    pub fn grouping_until(mut self, cancel: Cancel<'_>) -> Option<(Self, Grouping)> {
        let grouping = self.grouping_of(cancel);
        (!cancel.is_cancelled()).then_some((self, grouping))
    }

    fn grouping_of(&mut self, cancel: Cancel<'_>) -> Grouping {
        let groups = self.label(self.components());
        self.groups = groups.clone();
        self.rank(cancel);
        let suggestions = self
            .ranks
            .iter()
            .filter_map(|(face, ranked)| {
                let &(best, close, person) = ranked.first()?;
                let clear = ranked
                    .get(1)
                    .is_none_or(|next| next.0 - best >= self.params.margin);
                (close && clear).then_some((
                    *face,
                    Suggestion {
                        person,
                        distance: best,
                    },
                ))
            })
            .collect();
        Grouping {
            groups,
            suggestions,
        }
    }

    /// The groups as sets of faces: cores joined through the cores among their
    /// nearest, then each other face with its nearest core.
    fn components(&self) -> Vec<Vec<i64>> {
        let need = self.params.min_group.saturating_sub(1);
        let cores: BTreeSet<i64> = self
            .near
            .iter()
            .filter(|(_, list)| list.len() >= need)
            .map(|(id, _)| *id)
            .collect();
        let mut root: BTreeMap<i64, i64> = cores.iter().map(|c| (*c, *c)).collect();
        fn find(root: &mut BTreeMap<i64, i64>, mut id: i64) -> i64 {
            while root[&id] != id {
                let up = root[&root[&id]];
                root.insert(id, up);
                id = up;
            }
            id
        }
        for c in &cores {
            for (_, other) in self.near[c].iter().filter(|(_, o)| cores.contains(o)) {
                let (a, b) = (find(&mut root, *c), find(&mut root, *other));
                if a != b {
                    root.insert(a.max(b), a.min(b));
                }
            }
        }
        let mut members: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
        for c in &cores {
            let r = find(&mut root, *c);
            members.entry(r).or_default().push(*c);
        }
        for (id, list) in &self.near {
            if cores.contains(id) {
                continue;
            }
            if let Some((_, c)) = list.iter().find(|(_, o)| cores.contains(o)) {
                let r = find(&mut root, *c);
                members.entry(r).or_default().push(*id);
            }
        }
        members
            .into_values()
            .map(|mut m| {
                m.sort_unstable();
                m
            })
            .collect()
    }

    /// Ids for `components`: the bigger first, each the id most of its faces had last,
    /// unless a bigger one took it, else a new one.
    fn label(&mut self, mut components: Vec<Vec<i64>>) -> BTreeMap<i64, i64> {
        components.sort_by(|a, b| b.len().cmp(&a.len()).then(a[0].cmp(&b[0])));
        let mut taken = BTreeSet::new();
        let mut groups = BTreeMap::new();
        for members in components {
            let mut votes: BTreeMap<i64, usize> = BTreeMap::new();
            for face in &members {
                if let Some(group) = self.groups.get(face) {
                    *votes.entry(*group).or_default() += 1;
                }
            }
            let kept = votes
                .iter()
                .filter(|(group, _)| !taken.contains(*group))
                .max_by(|(a, na), (b, nb)| na.cmp(nb).then(b.cmp(a)))
                .map(|(group, _)| *group);
            let id = kept.unwrap_or_else(|| {
                self.highest += 1;
                self.highest
            });
            taken.insert(id);
            groups.extend(members.into_iter().map(|face| (face, id)));
        }
        groups
    }

    /// Works out again the exemplars of the people in `dirty`, whose confirmed faces
    /// changed.
    fn refresh_exemplars(&mut self, dirty: &[i64]) {
        let wanted: BTreeSet<i64> = dirty.iter().copied().collect();
        let mut by_person: BTreeMap<i64, Vec<Confirmed<'_>>> = BTreeMap::new();
        for (id, (person, vector, pixels)) in &self.confirmed {
            if wanted.contains(person) {
                by_person
                    .entry(*person)
                    .or_default()
                    .push((*id, *pixels, vector.as_slice()));
            }
        }
        let min = self.params.min_group_px;
        let chosen: Vec<(i64, Vec<Vec<f32>>)> = by_person
            .into_iter()
            .map(|(person, faces)| (person, exemplars_of(&faces, min)))
            .collect();
        for person in dirty {
            self.exemplars.remove(person);
        }
        self.exemplars.extend(chosen);
    }

    /// Works out again the faces said not to be the people in `refuted`
    /// ([`Grouper::negatives`]), of those faces it holds.
    fn refresh_negatives(&mut self, refuted: &[i64]) {
        let wanted: BTreeSet<i64> = refuted.iter().copied().collect();
        let mut by_person: BTreeMap<i64, Vec<Confirmed<'_>>> = BTreeMap::new();
        // Every one counts the same: a face size weights is a confirmed one.
        let whole = 2. * self.params.min_group_px;
        for (face, person) in &self.rejections {
            if !wanted.contains(person) {
                continue;
            }
            let vector = match (self.unnamed.get(face), self.confirmed.get(face)) {
                (Some(vector), _) => vector,
                (None, Some((theirs, vector, _))) if theirs != person => vector,
                _ => continue,
            };
            by_person
                .entry(*person)
                .or_default()
                .push((*face, whole, vector.as_slice()));
        }
        let min = self.params.min_group_px;
        let chosen: Vec<(i64, Vec<Vec<f32>>)> = by_person
            .into_iter()
            .map(|(person, faces)| (person, exemplars_of(&faces, min)))
            .collect();
        for person in refuted {
            self.negatives.remove(person);
        }
        self.negatives.extend(chosen);
    }

    /// Face `face` (with `vector`) against person `person`, as [`Rank`]: `None` when
    /// it is rejected for them, they have no exemplars, or it is nearer a face said not
    /// to be them than to any of their exemplars. The one place either is decided, so
    /// a grouping built a step at a time is the one built at once.
    fn rank_for(&self, face: i64, vector: &[f32], person: i64) -> Option<Rank> {
        if self.rejections.contains(&(face, person)) {
            return None;
        }
        let faces = self.exemplars.get(&person)?;
        let mut distances: Vec<f32> = faces.iter().map(|v| cosine_distance(vector, v)).collect();
        distances.sort_by(f32::total_cmp);
        let nearest = *distances.first()?;
        if self
            .negatives
            .get(&person)
            .is_some_and(|not| not.iter().any(|v| cosine_distance(vector, v) < nearest))
        {
            return None;
        }
        let k = self.params.votes.clamp(1, distances.len());
        let mean = distances[..k].iter().sum::<f32>() / k as f32;
        Some((mean, distances[k - 1] <= self.params.suggest, person))
    }

    /// Works out again the two nearest people of the faces that may have changed: the
    /// faces added or rejected for someone against every person, and every face against
    /// each person whose confirmed faces, or faces said not to be them, changed. Once
    /// `cancel` is raised the faces left are given no ranks, and the grouper is to be
    /// dropped.
    fn rank(&mut self, cancel: Cancel<'_>) {
        let stale: Vec<i64> = std::mem::take(&mut self.stale)
            .into_iter()
            .filter(|f| self.unnamed.contains_key(f))
            .collect();
        let exemplars: Vec<i64> = std::mem::take(&mut self.dirty).into_iter().collect();
        let refuted: Vec<i64> = std::mem::take(&mut self.refuted).into_iter().collect();
        self.refresh_exemplars(&exemplars);
        self.refresh_negatives(&refuted);
        let dirty: Vec<i64> = exemplars
            .into_iter()
            .chain(refuted)
            .collect::<BTreeSet<i64>>()
            .into_iter()
            .collect();
        let people = &self.exemplars;
        let full = |grouper: &Self, face: i64| -> Vec<Rank> {
            let vector = &grouper.unnamed[&face];
            let mut ranked: Vec<Rank> = people
                .keys()
                .filter_map(|person| grouper.rank_for(face, vector, *person))
                .collect();
            ranked.sort_by(by_rank);
            ranked.truncate(2);
            ranked
        };
        let stale_set: BTreeSet<i64> = stale.iter().copied().collect();
        let ranked = parallel_map(stale.len(), people.len() * EXEMPLARS, |k| {
            if cancel.is_cancelled() {
                return Vec::new();
            }
            full(self, stale[k])
        });
        for (face, ranked) in stale.into_iter().zip(ranked) {
            self.ranks.insert(face, ranked);
        }
        if dirty.is_empty() {
            return;
        }
        let faces: Vec<i64> = self
            .unnamed
            .keys()
            .copied()
            .filter(|f| !stale_set.contains(f))
            .collect();
        let updated = parallel_map(faces.len(), dirty.len() * EXEMPLARS, |k| {
            if cancel.is_cancelled() {
                return Vec::new();
            }
            let face = faces[k];
            let vector = &self.unnamed[&face];
            let mut ranked = self.ranks.get(&face).cloned().unwrap_or_default();
            for person in &dirty {
                let was = ranked.iter().position(|r| r.2 == *person);
                let now = self.rank_for(face, vector, *person);
                match (was, now) {
                    // Among the two and no nearer now: anyone may take its place.
                    (Some(i), now) if now.is_none_or(|n| by_rank(&n, &ranked[i]).is_gt()) => {
                        return full(self, face);
                    }
                    (Some(i), Some(n)) => ranked[i] = n,
                    (None, Some(n))
                        if ranked.len() < 2 || by_rank(&n, &ranked[ranked.len() - 1]).is_lt() =>
                    {
                        ranked.push(n);
                    }
                    _ => {}
                }
                ranked.sort_by(by_rank);
                ranked.truncate(2);
            }
            ranked
        });
        for (face, ranked) in faces.into_iter().zip(updated) {
            self.ranks.insert(face, ranked);
        }
    }
}

/// The faces a person with confirmed faces `faces` (id, size, vector) is compared
/// by: all of them up to [`EXEMPLARS`], else that many chosen to cover how they look.
/// The largest face first (the lowest id on a tie), then each time the face farthest
/// from those chosen, its distance weighted by its size (between half and whole, at
/// twice `min_px` and more), so a rare look gets in and a small blurred face less
/// readily: farthest-point selection, deterministic, costing a distance per face and
/// exemplar. No face is chosen twice, even when every face left is as near as those
/// chosen (copies of one photo).
fn exemplars_of(faces: &[Confirmed<'_>], min_px: f32) -> Vec<Vec<f32>> {
    if faces.len() <= EXEMPLARS {
        return faces.iter().map(|(_, _, v)| v.to_vec()).collect();
    }
    let weight = |px: f32| (px / (2. * min_px.max(1.))).clamp(0.5, 1.);
    let first = faces
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))
        .map_or(0, |(i, _)| i);
    let mut chosen = vec![first];
    let mut picked = vec![false; faces.len()];
    picked[first] = true;
    let mut far: Vec<f32> = faces
        .iter()
        .map(|(_, _, v)| cosine_distance(v, faces[first].2))
        .collect();
    while chosen.len() < EXEMPLARS {
        let next = (0..faces.len())
            .filter(|&i| !picked[i])
            .max_by(|&a, &b| {
                (far[a] * weight(faces[a].1))
                    .total_cmp(&(far[b] * weight(faces[b].1)))
                    .then(faces[b].0.cmp(&faces[a].0))
            })
            .unwrap_or(0);
        picked[next] = true;
        chosen.push(next);
        for (i, (_, _, v)) in faces.iter().enumerate() {
            far[i] = far[i].min(cosine_distance(v, faces[next].2));
        }
    }
    chosen.into_iter().map(|i| faces[i].2.to_vec()).collect()
}

/// Whether `vector` has length 1, within what `f32` keeps: an embedding always has,
/// a vector holding a value that isn't finite never has, and one cut short almost
/// never has.
fn is_unit(vector: &[f32]) -> bool {
    let squared: f64 = vector.iter().map(|v| f64::from(*v) * f64::from(*v)).sum();
    (squared - 1.0).abs() <= 1e-3
}

/// The nearest of `others` to `vector` within `link`, at most [`NEAREST`], nearest
/// first, the lower id on a tie. A distance that isn't a number is beyond reach.
fn nearest<'a>(
    others: impl Iterator<Item = (i64, &'a [f32])>,
    vector: &[f32],
    link: f32,
) -> Vec<(f32, i64)> {
    let mut list: Vec<(f32, i64)> = Vec::with_capacity(NEAREST + 1);
    for (id, other) in others {
        let distance = cosine_distance(vector, other);
        if distance.is_nan() || distance > link {
            continue;
        }
        let entry = (distance, id);
        let worse = |a: &(f32, i64), b: &(f32, i64)| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1));
        if list.len() == NEAREST && worse(&entry, &list[NEAREST - 1]).is_ge() {
            continue;
        }
        let at = list.partition_point(|e| worse(e, &entry).is_lt());
        list.insert(at, entry);
        list.truncate(NEAREST);
    }
    list
}

/// `f` of `0..n`, in order, each costing about `width` distances: on several threads
/// when there is enough to share out. The result is the same either way.
fn parallel_map<T: Send>(n: usize, width: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let threads = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(8);
    if threads < 2 || n.saturating_mul(width) < 1_000_000 {
        return (0..n).map(f).collect();
    }
    // Later faces have more to compare with: interleaved, each thread gets its share.
    let f = &f;
    let mut parts: Vec<Vec<(usize, T)>> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..threads)
            .map(|t| scope.spawn(move || (t..n).step_by(threads).map(|k| (k, f(k))).collect()))
            .collect();
        handles
            .into_iter()
            .map(|h| {
                h.join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    });
    let mut out: Vec<Option<T>> = (0..n).map(|_| None).collect();
    for part in &mut parts {
        for (k, value) in part.drain(..) {
            out[k] = Some(value);
        }
    }
    out.into_iter().flatten().collect()
}

/// [`Grouper`] from nothing: `faces` grouped in one go, with `rejections`, keeping the
/// group ids of `previous` where they still hold.
pub fn regroup(
    params: GroupingParams,
    faces: &[FaceEntry],
    rejections: &[(i64, i64)],
    previous: BTreeMap<i64, i64>,
) -> Grouping {
    let mut grouper = Grouper::resuming(params, previous);
    grouper.insert(faces);
    for (face, person) in rejections {
        grouper.reject(*face, *person);
    }
    grouper.grouping()
}

#[cfg(test)]
mod tests;
