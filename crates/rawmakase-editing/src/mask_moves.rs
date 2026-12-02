//! Where each mask of a list is once the settings are set as a whole (an
//! Undo, a History click, a preset): masks have no identity of their own, so
//! one is known by what it holds and by its neighbours.
use rawmakase_model::model::masks::MaskGroup;
use std::ops::Range;

/// Where the settings set as a whole came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    /// The photo's own History: Undo, Redo, a History click, or the
    /// program's Undo of a step of the photo's (after Clear History or the
    /// photo opened again too). A mask changed at its place by a step is
    /// taken for the same mask ([`moves`]). Undo and Redo of a step that set
    /// the settings as a whole (a preset, a paste) replay it from here too,
    /// so they can pair the preset's masks with look-alikes of the photo's.
    History,
    /// Settings from outside the photo's History: a preset, a paste, Reset,
    /// a snapshot, the settings it opened with. Their masks are their own,
    /// however like the photo's they look, unless equal.
    Elsewhere,
}

/// Where each mask of `before` is in `after`, by index, or `None` for a mask
/// that is gone or can't be told apart.
///
/// Equal masks at the head and the tail of both lists are the same ones,
/// place by place, so two masks just alike (two made from one button and
/// not yet painted) keep their places. Between them, the lists are aligned
/// by their longest run of equal masks in order: such a mask is the same
/// one, wherever it moved. From the photo's own History
/// ([`Source::History`]), and only from it, a run of masks between two
/// aligned ones (or the ends) as long in `after` as in `before` also pairs
/// up in order where a pair passes [`one_change_apart`]. Anything else is
/// gone, even when its place holds a mask.
///
/// So a step that changes one mask (a stroke, a slider, its name, a
/// component added or removed) follows it; a step that renames it and
/// changes its components at once leaves none. Settings set across several
/// changes of the list at once (a History click or its Undo, steps that
/// Auto Sync joined, the program's Undo of a step History no longer has)
/// are compared only at their two ends, and can pair masks of the same
/// kinds at the same place that are not the same mask, named or not: a
/// "Sky" brush mask deleted and a new brush mask named "Person" and edited
/// in its place, a click back to before the deletion selects "Sky" for
/// "Person". Such a jump can also leave none for a mask still at its place,
/// when it edited that mask and changed the list's length. Undo and Redo of a preset or a paste replay it as History, and
/// can pair its masks with look-alikes of the photo's the same way.
pub(crate) fn moves(
    before: &[MaskGroup],
    after: &[MaskGroup],
    source: Source,
) -> Vec<Option<usize>> {
    let head = before.iter().zip(after).take_while(|(b, a)| b == a).count();
    let tail = before[head..]
        .iter()
        .rev()
        .zip(after[head..].iter().rev())
        .take_while(|(b, a)| b == a)
        .count();
    let (n, m) = (before.len(), after.len());
    let middle = align(&before[head..n - tail], &after[head..m - tail], source);
    (0..head)
        .map(Some)
        .chain(middle.into_iter().map(|j| j.map(|j| j + head)))
        .chain((m - tail..m).map(Some))
        .collect()
}

/// [`moves`] between the equal head and tail.
fn align(before: &[MaskGroup], after: &[MaskGroup], source: Source) -> Vec<Option<usize>> {
    let (n, m) = (before.len(), after.len());
    // The longest run of equal masks in order in before[i..] and after[j..].
    let mut longest = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            longest[i][j] = if before[i] == after[j] {
                longest[i + 1][j + 1] + 1
            } else {
                longest[i + 1][j].max(longest[i][j + 1])
            };
        }
    }
    let mut moves = vec![None; n];
    // Pairs up a run of masks between two aligned ones, or the ends.
    let pair_up = |moves: &mut [Option<usize>], old: Range<usize>, new: Range<usize>| {
        if source == Source::History && old.len() == new.len() {
            for (i, j) in old.zip(new) {
                if one_change_apart(&before[i], &after[j]) {
                    moves[i] = Some(j);
                }
            }
        }
    };
    let (mut i, mut j) = (0, 0);
    let (mut gap_i, mut gap_j) = (0, 0);
    while i < n && j < m {
        if before[i] == after[j] {
            pair_up(&mut moves, gap_i..i, gap_j..j);
            moves[i] = Some(j);
            (i, j) = (i + 1, j + 1);
            (gap_i, gap_j) = (i, j);
        } else if longest[i + 1][j] >= longest[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    pair_up(&mut moves, gap_i..n, gap_j..m);
    moves
}

/// Whether `after` could be `before` changed by one step: components of the
/// same kinds in the same order, whatever its name and values (a stroke, a
/// slider, a rename), or, with the same name, a component added or removed
/// (one list of kinds a subsequence of the other). It is looser than one
/// change: any two masks of the same kinds pass, which a step at a time
/// keeps true to the mask, and a jump across several steps may not.
fn one_change_apart(before: &MaskGroup, after: &MaskGroup) -> bool {
    let kinds = |g: &MaskGroup| {
        g.components
            .iter()
            .map(|c| std::mem::discriminant(&c.shape))
            .collect::<Vec<_>>()
    };
    let (b, a) = (kinds(before), kinds(after));
    b == a || (before.name == after.name && (subsequence(&b, &a) || subsequence(&a, &b)))
}

/// Whether `short` is `long` with some of its items left out.
fn subsequence<T: PartialEq>(short: &[T], long: &[T]) -> bool {
    let mut long = long.iter();
    short.iter().all(|s| long.any(|l| l == s))
}

#[cfg(test)]
mod tests {
    use super::*;
    use Source::{Elsewhere, History};
    use rawmakase_model::model::masks::{MaskComponent, MaskShape};

    fn brush(name: &str) -> MaskGroup {
        MaskGroup {
            name: name.into(),
            components: vec![MaskComponent::new(MaskShape::Brush { strokes: vec![] })],
            ..Default::default()
        }
    }
    fn radial(name: &str) -> MaskGroup {
        MaskGroup {
            name: name.into(),
            components: vec![MaskComponent::new(MaskShape::Radial {
                center: [0.5; 2],
                radii: [0.2; 2],
                angle: 0.,
                feather: 0.5,
            })],
            ..Default::default()
        }
    }
    /// `g` with a radial gradient added after its components.
    fn with_radial(g: &MaskGroup) -> MaskGroup {
        let mut g = g.clone();
        g.components.push(radial("").components[0].clone());
        g
    }

    #[test]
    fn an_unchanged_mask_is_followed_wherever_it_moved() {
        let (a, b, c) = (brush("A"), brush("B"), brush("C"));
        // A deleted, then put back by Undo.
        let before = [b.clone(), c.clone()];
        for source in [History, Elsewhere] {
            assert_eq!(
                moves(&before, &[a.clone(), b.clone(), c.clone()], source),
                [Some(1), Some(2)]
            );
        }
        assert_eq!(moves(&[brush("A")], &[a], Elsewhere), [Some(0)]);
    }

    #[test]
    fn a_mask_one_change_apart_is_followed_between_its_neighbours() {
        let (a, b, c) = (brush("A"), brush("B"), brush("C"));
        let mut lighter = b.clone();
        lighter.adjust.exposure = 1.;
        assert_eq!(
            moves(
                &[a.clone(), lighter, c.clone()],
                &[a.clone(), b.clone(), c],
                History
            ),
            [Some(0), Some(1), Some(2)]
        );
        // Two edited at once, as a History click back over both.
        let mut a2 = a.clone();
        a2.amount = 0.5;
        let mut b2 = b.clone();
        b2.hidden = true;
        assert_eq!(
            moves(&[a2, b2], &[a.clone(), b.clone()], History),
            [Some(0), Some(1)]
        );
        // A component added or removed, and a rename, either way.
        let pairs = [
            (with_radial(&b), b.clone()),
            (b.clone(), with_radial(&b)),
            (brush("Sky"), b.clone()),
            (radial("B"), with_radial(&radial("B"))),
        ];
        for (from, to) in pairs {
            assert_eq!(
                moves(
                    &[a.clone(), from.clone()],
                    &[a.clone(), to.clone()],
                    History
                ),
                [Some(0), Some(1)],
                "{from:?} → {to:?}"
            );
        }
    }

    #[test]
    fn equal_masks_side_by_side_keep_their_places() {
        let m = brush("M");
        let mut lighter = m.clone();
        lighter.adjust.exposure = 1.;
        let equal = [m.clone(), m.clone()];
        for source in [History, Elsewhere] {
            assert_eq!(moves(&equal, &equal, source), [Some(0), Some(1)]);
        }
        assert_eq!(
            moves(&[lighter.clone(), m.clone()], &equal, History),
            [Some(0), Some(1)]
        );
        assert_eq!(
            moves(&[m.clone(), lighter.clone()], &equal, History),
            [Some(0), Some(1)]
        );
        assert_eq!(
            moves(&equal, &[lighter.clone(), m.clone()], History),
            [Some(0), Some(1)]
        );
        // Only the equal one is told from elsewhere.
        assert_eq!(
            moves(&[lighter, m.clone()], &equal, Elsewhere),
            [None, Some(1)]
        );
        // One of two masks just alike deleted, then put back: which came
        // back can't be told, and the one left keeps its place.
        let three = [brush("A"), m.clone(), m];
        assert_eq!(moves(&three[..2], &three, History), [Some(0), Some(1)]);
    }

    #[test]
    fn a_mask_more_than_one_change_apart_is_followed_nowhere() {
        let (a, b) = (brush("A"), brush("B"));
        let mut copy = a.clone();
        copy.name = "A copy".into();
        // A copy undone: the copy is gone, not B where it was.
        assert_eq!(
            moves(
                &[a.clone(), copy, b.clone()],
                &[a.clone(), b.clone()],
                History
            ),
            [Some(0), None, Some(1)]
        );
        // Another name and another component.
        assert_eq!(
            moves(
                &[a.clone(), b.clone()],
                &[a.clone(), with_radial(&brush("D"))],
                History
            ),
            [Some(0), None]
        );
        // Other kinds of components, neither within the other.
        assert_eq!(
            moves(&[a.clone(), b.clone()], &[a.clone(), radial("B")], History),
            [Some(0), None]
        );
        // A mask changed between a run of other masks of another length.
        let mut painted = b.clone();
        painted.amount = 0.5;
        assert_eq!(
            moves(&[painted], &[a.clone(), b.clone()], History),
            [None],
            "a mask came beside it"
        );
        assert_eq!(moves(&[a, b], &[], History), [None, None]);
    }

    #[test]
    fn settings_from_elsewhere_bring_their_own_masks_unless_equal() {
        let (a, b) = (brush("A"), brush(""));
        let mut lighter = b.clone();
        lighter.adjust.exposure = 1.;
        let mut other = b;
        other.amount = 0.5;
        // Look-alike unnamed brush masks are a preset's own.
        assert_eq!(
            moves(&[a.clone(), lighter], &[a, other], Elsewhere),
            [Some(0), None]
        );
        assert_eq!(
            moves(&[brush("A")], &[brush("Sky")], Elsewhere),
            [None],
            "renamed"
        );
    }

    #[test]
    fn a_subsequence_leaves_items_out_in_order() {
        assert!(subsequence(&[1, 3], &[1, 2, 3]));
        assert!(subsequence::<u8>(&[], &[1]));
        assert!(!subsequence(&[3, 1], &[1, 2, 3]));
        assert!(!subsequence(&[1, 1], &[1, 2]));
    }
}
