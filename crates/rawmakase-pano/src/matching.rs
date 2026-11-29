//! Pairs of features that show the same point in two photos: each feature's
//! nearest descriptor in the other photo, kept when it is clearly nearer than
//! the second nearest (Lowe's ratio test) and when the nearest of that one,
//! back in the first photo, is the feature itself.

use crate::sift::{Features, LENGTH};
use rayon::prelude::*;

/// The nearest descriptor must be nearer than this fraction of the second
/// nearest's distance (Lowe 2004, §7.1).
const RATIO: f32 = 0.8;

fn distance2(a: &[u8; LENGTH], b: &[u8; LENGTH]) -> u32 {
    a.iter()
        .zip(b)
        .map(|(x, y)| {
            let d = i32::from(*x) - i32::from(*y);
            (d * d) as u32
        })
        .sum()
}

/// For each descriptor of `a`, its nearest and second nearest distance² in
/// `b`, and the nearest's index.
fn nearest(a: &[[u8; LENGTH]], b: &[[u8; LENGTH]]) -> Vec<(usize, u32, u32)> {
    a.par_iter()
        .map(|d| {
            let (mut best, mut first, mut second) = (usize::MAX, u32::MAX, u32::MAX);
            for (j, e) in b.iter().enumerate() {
                let dist = distance2(d, e);
                if dist < first {
                    second = first;
                    first = dist;
                    best = j;
                } else if dist < second {
                    second = dist;
                }
            }
            (best, first, second)
        })
        .collect()
}

/// The matches between `a`'s and `b`'s features, as index pairs.
pub(crate) fn matches(a: &Features, b: &Features) -> Vec<(usize, usize)> {
    if a.descriptors.is_empty() || b.descriptors.is_empty() {
        return Vec::new();
    }
    let forward = nearest(&a.descriptors, &b.descriptors);
    let backward = nearest(&b.descriptors, &a.descriptors);
    let ratio2 = RATIO * RATIO;
    forward
        .iter()
        .enumerate()
        .filter(|(i, (j, first, second))| {
            *j != usize::MAX && (*first as f32) < ratio2 * (*second as f32) && backward[*j].0 == *i
        })
        .map(|(i, (j, _, _))| (i, *j))
        .collect()
}
