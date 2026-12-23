use super::*;
use crate::manifest::FACES;

const PARAMS: GroupingParams = FACES.grouping;

/// A unit vector in the plane at `degrees`: two of them are `1 − cos(angle between)`
/// apart, so a link of 0.5 is 60 degrees.
fn at(degrees: f32) -> Vec<f32> {
    let r = degrees.to_radians();
    vec![r.cos(), r.sin()]
}

fn unnamed(id: i64, embedding: Vec<f32>) -> FaceEntry {
    FaceEntry {
        id,
        embedding,
        pixels: 100.0,
        person: None,
    }
}

fn confirmed(id: i64, person: i64, embedding: Vec<f32>) -> FaceEntry {
    FaceEntry {
        person: Some(person),
        ..unnamed(id, embedding)
    }
}

fn sets(groups: &[&[i64]]) -> BTreeSet<BTreeSet<i64>> {
    groups.iter().map(|g| g.iter().copied().collect()).collect()
}

/// A deterministic stream of numbers for synthetic faces.
struct Random(u64);
impl Random {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0
    }
    fn vector(&mut self) -> Vec<f32> {
        crate::embed::normalized((0..128).map(|_| self.next()).collect()).unwrap()
    }
    /// A face of the person whose face is `centre`: `spread` of a random direction
    /// away from it.
    fn near(&mut self, centre: &[f32], spread: f32) -> Vec<f32> {
        let away = self.vector();
        crate::embed::normalized(
            centre
                .iter()
                .zip(&away)
                .map(|(c, a)| c + spread * a)
                .collect(),
        )
        .unwrap()
    }
}

/// 10 people with 4 to 13 faces each (ids from 1), and 15 strangers.
fn crowd() -> Vec<FaceEntry> {
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    let mut faces = Vec::new();
    for person in 0..10 {
        let centre = random.vector();
        for _ in 0..(4 + person) {
            let id = faces.len() as i64 + 1;
            faces.push(unnamed(id, random.near(&centre, 0.45)));
        }
    }
    for _ in 0..15 {
        let id = faces.len() as i64 + 1;
        faces.push(unnamed(id, random.vector()));
    }
    faces
}

#[test]
fn people_make_groups_and_strangers_none() {
    let faces = crowd();
    let grouping = regroup(PARAMS, &faces, &[], BTreeMap::new());
    // Each person's faces are one group, in the order they were made.
    let mut expected = Vec::new();
    let mut first = 1;
    for person in 0..10 {
        let n = 4 + person;
        expected.push((first..first + n).collect::<BTreeSet<i64>>());
        first += n;
    }
    assert_eq!(grouping.partition(), expected.into_iter().collect());
    // The strangers are in none.
    for stranger in first..first + 15 {
        assert!(!grouping.groups.contains_key(&stranger));
    }
    assert!(grouping.suggestions.is_empty());
}

#[test]
fn a_group_starts_where_enough_faces_are_close() {
    // Two close faces are not yet a group; a third is.
    let mut grouper = Grouper::new(PARAMS);
    grouper.insert(&[unnamed(1, at(0.0)), unnamed(2, at(10.0))]);
    assert!(grouper.grouping().groups.is_empty());
    grouper.insert(&[unnamed(3, at(20.0))]);
    assert_eq!(grouper.grouping().partition(), sets(&[&[1, 2, 3]]));
    // A face near one of them only joins as an edge face; one beyond reach is in none.
    grouper.insert(&[unnamed(4, at(75.0)), unnamed(5, at(140.0))]);
    assert_eq!(grouper.grouping().partition(), sets(&[&[1, 2, 3, 4]]));
    // Another group, with an edge face of its own.
    grouper.insert(&[
        unnamed(6, at(210.0)),
        unnamed(7, at(220.0)),
        unnamed(8, at(230.0)),
        unnamed(9, at(270.0)),
    ]);
    let grouping = grouper.grouping();
    assert_eq!(grouping.partition(), sets(&[&[1, 2, 3, 4], &[6, 7, 8, 9]]));
}

#[test]
fn a_tighter_link_splits_what_a_looser_one_joins() {
    let faces: Vec<FaceEntry> = [0.0, 10.0, 20.0, 45.0, 55.0, 65.0]
        .iter()
        .enumerate()
        .map(|(i, d)| unnamed(i as i64 + 1, at(*d)))
        .collect();
    let loose = regroup(PARAMS, &faces, &[], BTreeMap::new());
    assert_eq!(loose.partition(), sets(&[&[1, 2, 3, 4, 5, 6]]));
    // 15 degrees: 1 − cos 15° ≈ 0.034.
    let tight = GroupingParams {
        link: 0.035,
        ..PARAMS
    };
    let split = regroup(tight, &faces, &[], BTreeMap::new());
    assert_eq!(split.partition(), sets(&[&[1, 2, 3], &[4, 5, 6]]));
    // And more faces to a group: none here has three neighbours.
    let bigger = GroupingParams {
        min_group: 4,
        ..tight
    };
    assert!(
        regroup(bigger, &faces, &[], BTreeMap::new())
            .groups
            .is_empty()
    );
}

#[test]
fn small_faces_are_neither_grouped_nor_suggested() {
    let mut faces = vec![
        confirmed(10, 1, at(0.0)),
        unnamed(1, at(1.0)),
        unnamed(2, at(2.0)),
        unnamed(3, at(3.0)),
    ];
    for face in &mut faces[1..] {
        face.pixels = PARAMS.min_group_px - 1.0;
    }
    let grouping = regroup(PARAMS, &faces, &[], BTreeMap::new());
    assert_eq!(grouping, Grouping::default());
}

#[test]
fn suggestions_need_the_persons_faces_near_and_a_margin_over_the_next() {
    let faces = vec![
        // Person 1 at 0 to 8 degrees, person 2 at 90 and 94, person 3 at 180 alone.
        confirmed(101, 1, at(0.0)),
        confirmed(102, 1, at(4.0)),
        confirmed(103, 1, at(8.0)),
        confirmed(201, 2, at(90.0)),
        confirmed(202, 2, at(94.0)),
        confirmed(301, 3, at(180.0)),
        // Clearly person 1.
        unnamed(1, at(20.0)),
        // Nearer person 1 (39 and 43 degrees, a mean distance of 0.246) than person 2
        // (43 and 47, 0.293), but by less than the margin.
        unnamed(2, at(47.0)),
        // Person 3 has one face: it is enough.
        unnamed(3, at(185.0)),
        // Nobody's.
        unnamed(4, at(270.0)),
    ];
    let grouping = regroup(PARAMS, &faces, &[], BTreeMap::new());
    let suggested: BTreeMap<i64, i64> = grouping
        .suggestions
        .iter()
        .map(|(face, s)| (*face, s.person))
        .collect();
    assert_eq!(suggested, BTreeMap::from([(1, 1), (3, 3)]));
    // The mean of its two nearest: 12 and 16 degrees away.
    let mean = (2.0 - 12f32.to_radians().cos() - 16f32.to_radians().cos()) / 2.0;
    assert!((grouping.suggestions[&1].distance - mean).abs() < 1e-5);
    // Confirmed faces are never in a group of unnamed ones.
    assert!(grouping.groups.keys().all(|face| *face < 100));

    // Rejected for person 1, face 1 is nobody's: person 2 is beyond reach. Face 2,
    // rejected for person 2, is person 1's now that person 2 is out of the way.
    let grouping = regroup(PARAMS, &faces, &[(1, 1)], BTreeMap::new());
    assert!(!grouping.suggestions.contains_key(&1));
    let grouping = regroup(PARAMS, &faces, &[(2, 2)], BTreeMap::new());
    assert_eq!(grouping.suggestions[&2].person, 1);

    // With three votes, person 3's one face still counts: as many as they have.
    let three = GroupingParams { votes: 3, ..PARAMS };
    let grouping = regroup(three, &faces, &[], BTreeMap::new());
    assert_eq!(grouping.suggestions[&3].person, 3);
}

#[test]
fn a_face_like_one_said_not_to_be_someone_is_not_suggested_for_them() {
    // Frames of one burst: faces 1 and 2 are one face a degree apart. Both are nearer
    // person 1 (0 to 8 degrees) than person 2 (one face at 90), so both are suggested
    // for person 1, as the user found on person 1's page.
    let faces = vec![
        confirmed(101, 1, at(0.0)),
        confirmed(102, 1, at(4.0)),
        confirmed(103, 1, at(8.0)),
        confirmed(201, 2, at(90.0)),
        unnamed(1, at(30.0)),
        unnamed(2, at(31.0)),
        // Nearer person 1's faces than face 1.
        unnamed(3, at(12.0)),
    ];
    let grouping = regroup(PARAMS, &faces, &[], BTreeMap::new());
    let person = |g: &Grouping, face: i64| g.suggestions.get(&face).map(|s| s.person);
    assert_eq!(person(&grouping, 1), Some(1));
    assert_eq!(person(&grouping, 2), Some(1));

    // Face 1 is said not to be person 1. Face 2, nearer face 1 than any face of
    // person 1, is not suggested for them either, and person 1 no longer stands in
    // person 2's way. Face 3, nearer person 1's own faces, is still theirs.
    let grouping = regroup(PARAMS, &faces, &[(1, 1)], BTreeMap::new());
    assert_eq!(person(&grouping, 1), Some(2));
    assert_eq!(person(&grouping, 2), Some(2));
    assert_eq!(person(&grouping, 3), Some(1));

    // The same said of face 1 once it is confirmed as person 2.
    let mut named = faces;
    named[4].person = Some(2);
    let grouping = regroup(PARAMS, &named, &[(1, 1)], BTreeMap::new());
    assert_eq!(person(&grouping, 2), Some(2));
}

#[test]
fn a_rejection_changes_grouping_as_it_would_from_nothing() {
    let faces = vec![
        confirmed(101, 1, at(0.0)),
        confirmed(102, 1, at(4.0)),
        confirmed(103, 1, at(8.0)),
        confirmed(201, 2, at(90.0)),
        unnamed(1, at(30.0)),
        unnamed(2, at(31.0)),
        unnamed(3, at(12.0)),
    ];
    let fresh = |faces: &[FaceEntry], rejections: &[(i64, i64)]| {
        regroup(PARAMS, faces, rejections, BTreeMap::new()).suggestions
    };

    // Rejected once the faces are grouped.
    let mut grouper = Grouper::new(PARAMS);
    grouper.insert(&faces);
    grouper.grouping();
    grouper.reject(1, 1);
    assert_eq!(grouper.grouping().suggestions, fresh(&faces, &[(1, 1)]));

    // Taken back.
    grouper.unreject(1, 1);
    assert_eq!(grouper.grouping().suggestions, fresh(&faces, &[]));

    // Rejected before the face rejected is there, as a scan finding it again brings
    // its rejection along.
    let mut grouper = Grouper::new(PARAMS);
    let (rejected, others): (Vec<FaceEntry>, Vec<FaceEntry>) =
        faces.iter().cloned().partition(|f| f.id == 1);
    grouper.insert(&others);
    grouper.reject(1, 1);
    grouper.grouping();
    grouper.insert(&rejected);
    assert_eq!(grouper.grouping().suggestions, fresh(&faces, &[(1, 1)]));

    // The face rejected removed: it rules out nobody any more.
    grouper.remove(&[1]);
    assert_eq!(grouper.grouping().suggestions, fresh(&others, &[(1, 1)]));

    // Confirmed as person 2, then made nobody's again.
    let mut grouper = Grouper::new(PARAMS);
    grouper.insert(&faces);
    grouper.reject(1, 1);
    grouper.grouping();
    let mut named = faces.clone();
    named[4].person = Some(2);
    grouper.insert(&named[4..5]);
    assert_eq!(grouper.grouping().suggestions, fresh(&named, &[(1, 1)]));
    grouper.insert(&faces[4..5]);
    assert_eq!(grouper.grouping().suggestions, fresh(&faces, &[(1, 1)]));
}

#[test]
fn adding_faces_a_few_at_a_time_groups_as_all_at_once() {
    let mut faces = crowd();
    // Two faces of each of the first five people are named, with rejections, so
    // suggestions are compared too.
    let mut first = 1;
    for person in 0..5 {
        for face in faces
            .iter_mut()
            .filter(|f| f.id == first || f.id == first + 1)
        {
            face.person = Some(person + 1);
        }
        first += 4 + person;
    }
    let rejections = [(3, 1), (11, 2), (12, 3)];
    let all = regroup(PARAMS, &faces, &rejections, BTreeMap::new());
    assert!(!all.suggestions.is_empty());

    // In another order, in batches, grouped after each.
    let mut random = Random(7);
    let mut order = faces.clone();
    for i in (1..order.len()).rev() {
        let j = ((random.next() + 1.0) / 2.0 * i as f32) as usize % (i + 1);
        order.swap(i, j);
    }
    let mut grouper = Grouper::new(PARAMS);
    for (face, person) in rejections {
        grouper.reject(face, person);
    }
    for batch in order.chunks(7) {
        grouper.insert(batch);
        grouper.grouping();
    }
    let step = grouper.grouping();
    assert_eq!(step.partition(), all.partition());
    assert_eq!(step.suggestions, all.suggestions);

    // Naming faces and removing others changes both the same way.
    let mut changed = faces.clone();
    for face in changed.iter_mut().filter(|f| f.id % 5 == 0) {
        face.person = Some(7);
    }
    changed.retain(|f| f.id % 11 != 0);
    let removed: Vec<i64> = faces
        .iter()
        .map(|f| f.id)
        .filter(|id| id % 11 == 0)
        .collect();
    grouper.remove(&removed);
    let renamed: Vec<FaceEntry> = changed.iter().filter(|f| f.id % 5 == 0).cloned().collect();
    grouper.insert(&renamed);
    let step = grouper.grouping();
    let all = regroup(PARAMS, &changed, &rejections, BTreeMap::new());
    assert_eq!(step.partition(), all.partition());
    assert_eq!(step.suggestions, all.suggestions);
}

#[test]
fn groups_keep_their_ids_and_new_ones_never_reuse_one() {
    let mut grouper = Grouper::new(PARAMS);
    grouper.insert(&[
        unnamed(1, at(0.0)),
        unnamed(2, at(5.0)),
        unnamed(3, at(10.0)),
    ]);
    assert_eq!(
        grouper.grouping().groups,
        BTreeMap::from([(1, 1), (2, 1), (3, 1)])
    );
    // A second group gets the next id; a face joining the first keeps its id.
    grouper.insert(&[
        unnamed(4, at(180.0)),
        unnamed(5, at(185.0)),
        unnamed(6, at(190.0)),
        unnamed(7, at(15.0)),
    ]);
    let groups = grouper.grouping().groups;
    assert_eq!(groups[&7], 1);
    assert_eq!(groups[&4], 2);
    // Two groups joined keep the bigger one's id.
    grouper.insert(&[
        unnamed(8, at(60.0)),
        unnamed(9, at(100.0)),
        unnamed(10, at(140.0)),
    ]);
    let groups = grouper.grouping().groups;
    assert!(groups.values().all(|g| *g == 1), "{groups:?}");
    // Its faces named, the group is gone; a new one gets an id never given.
    grouper.remove(&(1..=10).collect::<Vec<_>>());
    assert!(grouper.grouping().groups.is_empty());
    grouper.insert(&[
        unnamed(11, at(0.0)),
        unnamed(12, at(5.0)),
        unnamed(13, at(10.0)),
    ]);
    assert_eq!(grouper.grouping().groups[&11], 3);

    // Resumed from what was stored, the ids hold; new groups count on from the highest.
    let stored = BTreeMap::from([(1, 40), (2, 40), (3, 40), (9, 41)]);
    let faces = [
        unnamed(1, at(0.0)),
        unnamed(2, at(5.0)),
        unnamed(3, at(10.0)),
        unnamed(4, at(180.0)),
        unnamed(5, at(185.0)),
        unnamed(6, at(190.0)),
    ];
    let groups = regroup(PARAMS, &faces, &[], stored).groups;
    assert_eq!(groups[&1], 40);
    assert_eq!(groups[&4], 42);
}

#[test]
fn a_big_insert_shared_between_threads_groups_as_small_ones() {
    // 60 people of 20 faces: enough distances for several threads at once.
    let mut random = Random(23);
    let centres: Vec<Vec<f32>> = (0..60).map(|_| random.vector()).collect();
    let faces: Vec<FaceEntry> = (0..1200)
        .map(|i| unnamed(i as i64, random.near(&centres[i % 60], 0.45)))
        .collect();
    let mut at_once = Grouper::new(PARAMS);
    at_once.insert(&faces);
    let mut few = Grouper::new(PARAMS);
    for batch in faces.chunks(16) {
        few.insert(batch);
    }
    assert_eq!(at_once.near, few.near);
    let grouping = at_once.grouping();
    assert_eq!(grouping.partition().len(), 60);
    assert_eq!(grouping.partition(), few.grouping().partition());
}

/// One person with many faces: what grouping keeps grows with the faces, not with
/// their square, and suggestions for them are worked out from a bounded number of a
/// person's faces.
#[test]
fn a_person_with_many_faces_keeps_grouping_bounded() {
    let mut random = Random(41);
    let centre = random.vector();
    let mut faces: Vec<FaceEntry> = (0..600)
        .map(|i| unnamed(i, random.near(&centre, 0.3)))
        .collect();
    for face in faces.iter_mut().take(300) {
        face.person = Some(1);
    }
    let mut grouper = Grouper::new(PARAMS);
    grouper.insert(&faces);
    assert!(grouper.near.values().all(|n| n.len() <= NEAREST));
    let grouping = grouper.grouping();
    assert_eq!(grouping.partition().len(), 1);
    assert_eq!(grouping.suggestions.len(), 300);
    // The same as faces added a few at a time, and as named ones taken out again.
    let mut few = Grouper::new(PARAMS);
    for batch in faces.chunks(50) {
        few.insert(batch);
    }
    assert_eq!(few.near, grouper.near);
    let named: Vec<i64> = (300..400).collect();
    grouper.remove(&named);
    let rest: Vec<FaceEntry> = faces
        .iter()
        .filter(|f| !named.contains(&f.id))
        .cloned()
        .collect();
    let mut fresh = Grouper::new(PARAMS);
    fresh.insert(&rest);
    assert_eq!(grouper.near, fresh.near);
    assert_eq!(grouper.grouping().suggestions, fresh.grouping().suggestions);
}

/// A person with many confirmed faces is compared by faces that cover how they look,
/// not by the first of their ids: a look shown in 10 of their 1,000 faces (glasses,
/// say) still gets a face of it suggested.
#[test]
fn a_rare_look_of_someone_with_many_faces_is_still_theirs() {
    let mut random = Random(7);
    let usual = random.vector();
    let rare = random.vector();
    let mut faces: Vec<FaceEntry> = Vec::new();
    for i in 0..1000 {
        let centre = if i < 990 { &usual } else { &rare };
        faces.push(FaceEntry {
            person: Some(1),
            ..unnamed(i, random.near(centre, 0.2))
        });
    }
    faces.push(unnamed(5000, random.near(&rare, 0.2)));
    let mut grouper = Grouper::new(PARAMS);
    grouper.insert(&faces);
    let grouping = grouper.grouping();
    assert_eq!(
        grouping.suggestions.get(&5000).map(|s| s.person),
        Some(1),
        "{:?}",
        grouping.suggestions.get(&5000)
    );
}

/// A face listed twice counts as its last, even when its last is too small to group
/// or has no vector: it is then out, not in as it was listed first.
#[test]
fn a_face_listed_twice_counts_as_its_last_even_when_that_leaves_it_out() {
    for last in [
        FaceEntry {
            pixels: PARAMS.min_group_px - 1.0,
            ..unnamed(1, at(0.0))
        },
        unnamed(1, Vec::new()),
    ] {
        let mut grouper = Grouper::new(PARAMS);
        grouper.insert(&[
            unnamed(1, at(0.0)),
            unnamed(2, at(10.0)),
            unnamed(3, at(20.0)),
            last,
        ]);
        assert_eq!(grouper.grouping(), Grouping::default());
    }
}

/// A vector that isn't a unit one (not a number, infinite, or cut short) is no face's:
/// it is neither grouped nor anyone's neighbour, so it can't join faces that are far
/// apart, and a confirmed one is no exemplar of its person.
#[test]
fn a_vector_that_is_not_a_unit_one_is_left_out() {
    let broken = [
        vec![f32::NAN, f32::NAN],
        vec![f32::INFINITY, 0.0],
        vec![0.6],
        vec![0.0, 0.0],
    ];
    for vector in broken {
        let faces = vec![
            unnamed(1, at(0.0)),
            unnamed(2, at(120.0)),
            unnamed(3, at(240.0)),
            unnamed(4, vector.clone()),
        ];
        let mut grouper = Grouper::new(PARAMS);
        grouper.insert(&faces);
        assert_eq!(grouper.grouping(), Grouping::default(), "{vector:?}");
        assert!(
            !grouper.near.contains_key(&4) && grouper.near.values().flatten().all(|(_, o)| *o != 4),
            "{vector:?}: {:?}",
            grouper.near
        );
        // Confirmed, it stands for nobody: face 5, near person 1's real face, is
        // theirs.
        let faces = vec![
            confirmed(10, 1, at(0.0)),
            confirmed(11, 2, vector.clone()),
            unnamed(5, at(5.0)),
        ];
        let grouping = regroup(PARAMS, &faces, &[], BTreeMap::new());
        assert_eq!(
            grouping.suggestions.get(&5).map(|s| s.person),
            Some(1),
            "{vector:?}"
        );
    }
}

/// Neither a vector that isn't a number nor one beyond reach is anyone's neighbour.
#[test]
fn nearest_takes_no_vector_that_is_not_a_number() {
    let near = at(0.0);
    let far = at(90.0);
    let nan = vec![f32::NAN, f32::NAN];
    let others = [
        (1, near.as_slice()),
        (2, far.as_slice()),
        (3, nan.as_slice()),
    ];
    let list = nearest(others.iter().copied(), &at(1.0), PARAMS.link);
    assert_eq!(list.iter().map(|(_, id)| *id).collect::<Vec<_>>(), [1]);
}

/// Exemplars are never the same face twice: a person with more confirmed faces than
/// [`EXEMPLARS`], all alike but one, is compared by that one face once, so a face near
/// it alone gets none of the votes the rest would have to give.
#[test]
fn an_exemplar_is_never_chosen_twice() {
    let mut faces: Vec<FaceEntry> = vec![confirmed(0, 1, at(0.0))];
    for id in 1..300 {
        faces.push(FaceEntry {
            pixels: 200.0,
            ..confirmed(id, 1, at(90.0))
        });
    }
    faces.push(unnamed(5000, at(1.0)));
    let grouping = regroup(PARAMS, &faces, &[], BTreeMap::new());
    assert!(
        !grouping.suggestions.contains_key(&5000),
        "{:?}",
        grouping.suggestions
    );
}

/// A load stopped before it is done gives no grouper; one that isn't is the same as
/// inserting the faces.
#[test]
fn a_cancelled_load_gives_no_grouper() {
    use std::sync::atomic::AtomicBool;
    let faces = crowd();
    let raised = AtomicBool::new(true);
    assert!(Grouper::load(PARAMS, BTreeMap::new(), &faces, Cancel::new(&raised)).is_none());
    let lowered = AtomicBool::new(false);
    let mut loaded = Grouper::load(PARAMS, BTreeMap::new(), &faces, Cancel::new(&lowered)).unwrap();
    let mut inserted = Grouper::new(PARAMS);
    inserted.insert(&faces);
    assert_eq!(loaded.near, inserted.near);
    assert_eq!(loaded.grouping(), inserted.grouping());
}

/// Changes and the grouping after them stop part way once cancelled and give no
/// grouper, as a load does: one with only some faces' neighbours or ranks is of no
/// use. Not cancelled, they do what removing, inserting and grouping do.
#[test]
fn cancelled_changes_and_grouping_give_no_grouper() {
    use std::sync::atomic::AtomicBool;
    let faces = crowd();
    let (first, more) = faces.split_at(faces.len() / 2);
    let gone: Vec<i64> = first.iter().take(3).map(|f| f.id).collect();
    let raised = AtomicBool::new(true);
    let lowered = AtomicBool::new(false);
    let loaded = || Grouper::load(PARAMS, BTreeMap::new(), first, Cancel::NEVER).unwrap();
    assert!(loaded().update(&gone, more, Cancel::new(&raised)).is_none());
    assert!(loaded().grouping_until(Cancel::new(&raised)).is_none());
    let mut by_hand = loaded();
    by_hand.remove(&gone);
    by_hand.insert(more);
    let updated = loaded().update(&gone, more, Cancel::new(&lowered)).unwrap();
    assert_eq!(updated.near, by_hand.near);
    let (_, grouping) = updated.grouping_until(Cancel::new(&lowered)).unwrap();
    assert_eq!(grouping, by_hand.grouping());
}

/// A removal once cancelled looks for no face's nearest again: the faces that had a
/// removed one among theirs are left without, the grouper being of no use then.
/// Not cancelled, they find their nearest again.
#[test]
fn a_cancelled_removal_looks_for_no_nearest() {
    use std::sync::atomic::AtomicBool;
    let faces = crowd();
    // Three of the last person's 13 faces: the others still have near ones.
    let gone: Vec<i64> = vec![73, 74, 75];
    let loaded = || Grouper::load(PARAMS, BTreeMap::new(), &faces, Cancel::NEVER).unwrap();
    let had: Vec<i64> = loaded()
        .near
        .iter()
        .filter(|(id, list)| !gone.contains(id) && list.iter().any(|(_, o)| gone.contains(o)))
        .map(|(id, _)| *id)
        .collect();
    assert!(!had.is_empty(), "a removed face was someone's nearest");
    let raised = AtomicBool::new(true);
    let mut stopped = loaded();
    stopped.remove_until(&gone, Cancel::new(&raised));
    assert!(had.iter().all(|id| stopped.near[id].is_empty()));
    let mut done = loaded();
    done.remove_until(&gone, Cancel::NEVER);
    assert!(had.iter().any(|id| !done.near[id].is_empty()));
    let mut removed = loaded();
    removed.remove(&gone);
    assert_eq!(done.near, removed.near);
}
