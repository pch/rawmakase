//! Grouping faces by person: unnamed faces into groups of similar ones, and faces
//! suggested for the people already named. Pure and deterministic: the same faces,
//! confirmations and rejections give the same groups and suggestions in whatever order
//! they arrive.
//!
//! **Groups** are density clusters (DBSCAN's, as Immich's incremental variant): two
//! unnamed faces at most [`GroupingParams::link`] apart are neighbours; a face with at
//! least [`GroupingParams::min_group`] neighbours, itself included, is a core; cores
//! that are neighbours are one group; a face that is no core joins the group of its
//! nearest core neighbour (the lower face id on a tie) and is in none without one. So
//! a group starts only where that many faces are close to each other.
//!
//! **Suggestions** are never assignments: a face is suggested for a person when its
//! [`GroupingParams::votes`] nearest confirmed faces of theirs are each within
//! [`GroupingParams::suggest`], and their mean distance is smaller by at least
//! [`GroupingParams::margin`] than the next person's. A face rejected for a person is
//! never suggested for them, nor do they stand in another's way for it.
//!
//! [`Grouper`] keeps each unnamed face's neighbours, so adding faces costs a distance
//! to each face already there (shared between threads when there are many), and
//! confirming or removing one costs its neighbours; suggestions are worked out again
//! for the faces added, and for all of them once a confirmed face changes;
//! the groups are then read off the neighbours, which are the same however they were
//! built. A face's group keeps its id while the group lasts: the faces of a group are
//! given the id most of them had (the bigger group first), else a new one, never one
//! given before.

use crate::embed::cosine_distance;
use crate::manifest::GroupingParams;
use std::collections::{BTreeMap, BTreeSet};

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
    /// Each unnamed face's neighbours and their distances, both ways.
    neighbours: BTreeMap<i64, BTreeMap<i64, f32>>,
    /// Confirmed faces big enough to compare with, by id: their person and vector.
    confirmed: BTreeMap<i64, (i64, Vec<f32>)>,
    /// Face and person pairs a person said are not one.
    rejections: BTreeSet<(i64, i64)>,
    /// Each grouped face's group as last read.
    groups: BTreeMap<i64, i64>,
    /// Each unnamed face's suggestion as last worked out, and the faces whose
    /// suggestion is to be worked out again: all of them once a confirmed face changes.
    suggested: BTreeMap<i64, Suggestion>,
    stale: BTreeSet<i64>,
    all_stale: bool,
    /// The next group id to give: above every id given or seen.
    next_group: i64,
}

impl Grouper {
    pub fn new(params: GroupingParams) -> Self {
        Self::resuming(params, BTreeMap::new())
    }

    /// A grouper that gives faces the groups `previous` had where they still hold
    /// (as stored with them), and new groups ids above all of them.
    pub fn resuming(params: GroupingParams, previous: BTreeMap<i64, i64>) -> Self {
        let next_group = previous.values().max().map_or(1, |m| m + 1);
        Self {
            params,
            unnamed: BTreeMap::new(),
            neighbours: BTreeMap::new(),
            confirmed: BTreeMap::new(),
            rejections: BTreeSet::new(),
            groups: previous,
            next_group,
            suggested: BTreeMap::new(),
            stale: BTreeSet::new(),
            all_stale: false,
        }
    }

    /// Adds faces, or replaces those it has by their id: their vectors, sizes and
    /// confirmations as they are now. A face listed twice counts as its last.
    pub fn insert(&mut self, faces: &[FaceEntry]) {
        let ids: Vec<i64> = faces.iter().map(|f| f.id).collect();
        self.remove(&ids);
        let mut last: BTreeMap<i64, &FaceEntry> = BTreeMap::new();
        for face in faces {
            if face.pixels >= self.params.min_group_px && !face.embedding.is_empty() {
                last.insert(face.id, face);
            }
        }
        let mut added: Vec<(i64, &[f32])> = Vec::new();
        for face in last.into_values() {
            match face.person {
                Some(person) => {
                    self.confirmed
                        .insert(face.id, (person, face.embedding.clone()));
                    self.all_stale = true;
                }
                None => added.push((face.id, &face.embedding)),
            }
        }
        // Each added face's neighbours among the faces there before and the added
        // ones before it, so each pair is measured once.
        let before: Vec<(i64, &[f32])> = self
            .unnamed
            .iter()
            .map(|(id, v)| (*id, v.as_slice()))
            .collect();
        let link = self.params.link;
        let near_one = |k: usize| -> Vec<(i64, f32)> {
            let vector = added[k].1;
            before
                .iter()
                .chain(&added[..k])
                .filter_map(|(other, v)| {
                    let distance = cosine_distance(vector, v);
                    (distance <= link).then_some((*other, distance))
                })
                .collect()
        };
        let near = parallel_map(added.len(), before.len() + added.len(), near_one);
        for ((id, vector), near) in added.iter().zip(near) {
            for (other, distance) in &near {
                if let Some(theirs) = self.neighbours.get_mut(other) {
                    theirs.insert(*id, *distance);
                }
            }
            self.neighbours.insert(*id, near.into_iter().collect());
            self.unnamed.insert(*id, vector.to_vec());
            self.stale.insert(*id);
        }
    }

    /// Takes faces out: deleted, or about to be inserted again as they now are.
    pub fn remove(&mut self, ids: &[i64]) {
        for id in ids {
            if self.confirmed.remove(id).is_some() {
                self.all_stale = true;
            }
            self.unnamed.remove(id);
            self.suggested.remove(id);
            self.stale.remove(id);
            if let Some(near) = self.neighbours.remove(id) {
                for other in near.keys() {
                    if let Some(theirs) = self.neighbours.get_mut(other) {
                        theirs.remove(id);
                    }
                }
            }
        }
    }

    /// Remembers that face `face` is not person `person`.
    pub fn reject(&mut self, face: i64, person: i64) {
        self.rejections.insert((face, person));
        self.stale.insert(face);
    }

    /// Forgets a rejection, as when it is undone.
    pub fn unreject(&mut self, face: i64, person: i64) {
        self.rejections.remove(&(face, person));
        self.stale.insert(face);
    }

    /// The groups and suggestions of the faces as they are now. Group ids are kept from
    /// the last call where the faces still hold them.
    pub fn grouping(&mut self) -> Grouping {
        let groups = self.label(self.components());
        self.groups = groups.clone();
        self.suggest();
        Grouping {
            groups,
            suggestions: self.suggested.clone(),
        }
    }

    /// The groups as sets of faces: cores joined through their core neighbours, then
    /// each other face with its nearest core neighbour.
    fn components(&self) -> Vec<Vec<i64>> {
        let core = |id: &i64| self.neighbours[id].len() + 1 >= self.params.min_group;
        let cores: BTreeSet<i64> = self.neighbours.keys().copied().filter(core).collect();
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
            for other in self.neighbours[c].keys().filter(|o| cores.contains(o)) {
                let (a, b) = (find(&mut root, *c), find(&mut root, *other));
                if a != b {
                    // The lower id roots, so the result doesn't depend on the order.
                    root.insert(a.max(b), a.min(b));
                }
            }
        }
        let mut members: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
        for c in &cores {
            let r = find(&mut root, *c);
            members.entry(r).or_default().push(*c);
        }
        for (id, near) in &self.neighbours {
            if cores.contains(id) {
                continue;
            }
            let nearest = near
                .iter()
                .filter(|(o, _)| cores.contains(o))
                .min_by(|(a, da), (b, db)| da.total_cmp(db).then(a.cmp(b)));
            if let Some((c, _)) = nearest {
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
                let id = self.next_group;
                self.next_group += 1;
                id
            });
            taken.insert(id);
            groups.extend(members.into_iter().map(|face| (face, id)));
        }
        groups
    }

    /// Works out again the suggestions that may have changed: each unnamed face's
    /// person, where one stands out.
    fn suggest(&mut self) {
        let stale: Vec<i64> = if std::mem::take(&mut self.all_stale) {
            self.suggested.clear();
            self.unnamed.keys().copied().collect()
        } else {
            self.stale.iter().copied().collect()
        };
        self.stale.clear();
        let mut by_person: BTreeMap<i64, Vec<&[f32]>> = BTreeMap::new();
        for (person, vector) in self.confirmed.values() {
            by_person.entry(*person).or_default().push(vector);
        }
        for face in &stale {
            self.suggested.remove(face);
            let Some(vector) = self.unnamed.get(face) else {
                continue;
            };
            // Each person's mean distance over their nearest confirmed faces, and
            // whether all of those are within reach.
            let mut ranked: Vec<(f32, bool, i64)> = Vec::new();
            for (person, faces) in &by_person {
                if self.rejections.contains(&(*face, *person)) {
                    continue;
                }
                let mut distances: Vec<f32> =
                    faces.iter().map(|v| cosine_distance(vector, v)).collect();
                distances.sort_by(f32::total_cmp);
                let k = self.params.votes.clamp(1, distances.len());
                let mean = distances[..k].iter().sum::<f32>() / k as f32;
                ranked.push((mean, distances[k - 1] <= self.params.suggest, *person));
            }
            ranked.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.2.cmp(&b.2)));
            let Some(&(best, close, person)) = ranked.first() else {
                continue;
            };
            let clear = ranked
                .get(1)
                .is_none_or(|next| next.0 - best >= self.params.margin);
            if close && clear {
                self.suggested.insert(
                    *face,
                    Suggestion {
                        person,
                        distance: best,
                    },
                );
            }
        }
    }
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
