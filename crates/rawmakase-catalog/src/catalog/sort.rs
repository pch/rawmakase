//! Lightroom's sort orders for a catalog's photos, the one owner of the
//! order the desktop's Library grid and filmstrip show, so that another app
//! shows the same.
//!
//! The desktop's order, which another app gets the same way:
//!
//! 1. [`Catalog::photos`] lists photos in capture order ([`capture_order`]);
//!    the photos shown are indices into that list, ascending.
//! 2. [`Sort::keys`] reads what the order needs that is not on [`Photo`]:
//!    edit times, aspect ratios or a collection's custom order.
//! 3. [`Sort::sort`] sorts the indices by the order, stably, so photos alike
//!    in it stay in capture order, either way.
//! 4. In All Photographs and folders, [`stacked`] puts each folder stack's
//!    photos together where its top sorts. A collection and Previous Import
//!    list their photos one by one, without it.
use super::{Catalog, CollectionId, Photo, PhotoId};
use anyhow::Result;
use rawmakase_model::collection_rules::LABELS;
use std::cmp::Ordering;
use std::collections::HashMap;

/// An order the Library shows photos in. Its direction is apart: each order
/// is shown ascending or reversed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    CaptureTime,
    AddedOrder,
    EditTime,
    Rating,
    Pick,
    LabelColor,
    LabelText,
    FileName,
    Extension,
    AspectRatio,
    /// Lightroom's Custom Order: a collection's own order, which dragging
    /// photos in the grid changes. Only a plain collection has one, so it
    /// isn't among [`Sort::ALL`], the orders every source offers.
    Custom,
}
impl Sort {
    pub const ALL: [Self; 10] = [
        Self::CaptureTime,
        Self::AddedOrder,
        Self::EditTime,
        Self::Rating,
        Self::Pick,
        Self::LabelColor,
        Self::LabelText,
        Self::FileName,
        Self::Extension,
        Self::AspectRatio,
    ];
    /// The `sortType` Lightroom Classic stores for this order in a
    /// collection's options, each measured in 15.6 (#998). Lightroom's other
    /// orders (Edit Count, Pixel Dimension, File Type, City, State,
    /// Country, Aperture, Focal Length, Shutter Speed, ISO Speed) aren't
    /// RAWmakase's; a collection kept in one shows in Capture Time.
    pub fn lightroom(self) -> &'static str {
        match self {
            Self::CaptureTime => "captureTime",
            Self::Custom => "positionInCollection",
            Self::AddedOrder => "addedOrder",
            Self::EditTime => "touchTime",
            Self::Rating => "rating",
            Self::Pick => "pick",
            Self::LabelColor => "labelColor",
            // Lightroom's Label Text sorts by the label's text.
            Self::LabelText => "colorLabels",
            Self::FileName => "fileName",
            Self::Extension => "extension",
            Self::AspectRatio => "aspectRatioCache",
        }
    }
    /// The order a collection's stored `sortType` names, if RAWmakase has it.
    pub fn from_lightroom(sort: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .chain([Self::Custom])
            .find(|s| s.lightroom() == sort)
    }
    /// Reads what this order needs beyond [`Photo`] from `catalog`; for
    /// Custom Order, the custom order of `collection`, none without one.
    pub fn keys(self, catalog: &Catalog, collection: Option<CollectionId>) -> Result<Keys> {
        Ok(match self {
            Self::EditTime => Keys::EditTimes(catalog.edit_times()?),
            Self::AspectRatio => Keys::Aspects(catalog.aspect_ratios()?),
            Self::Custom => Keys::Positions(match collection {
                Some(c) => catalog
                    .collection_order(c)?
                    .into_iter()
                    .enumerate()
                    .map(|(at, photo)| (photo, at))
                    .collect(),
                None => HashMap::new(),
            }),
            _ => Keys::None,
        })
    }
    /// Sorts `indices` into `photos`, which are in capture order (as
    /// [`Catalog::photos`] lists them), by this order, either way; photos
    /// alike in it stay in capture order. `keys` are this order's
    /// ([`Sort::keys`]). `indices` must be ascending, as the photo list
    /// gives them, because photos alike keep the order they are passed in.
    pub fn sort(self, photos: &[Photo], indices: &mut [usize], keys: &Keys, reverse: bool) {
        if self == Self::CaptureTime {
            if reverse {
                indices.reverse();
            }
            return;
        }
        indices.sort_by(|a, b| {
            let (a, b) = (&photos[*a], &photos[*b]);
            let order = self.compare(a, b, keys);
            // Photos of unknown shape stay last either way.
            let unknown = |p: &Photo| matches!(keys, Keys::Aspects(k) if !k.contains_key(&p.id));
            let last = self == Self::AspectRatio && (unknown(a) || unknown(b));
            if reverse && !last {
                order.reverse()
            } else {
                order
            }
        });
    }
    fn compare(self, a: &Photo, b: &Photo, keys: &Keys) -> Ordering {
        match self {
            Self::CaptureTime => Ordering::Equal,
            Self::AddedOrder => a.id.cmp(&b.id),
            Self::EditTime => {
                let time = |p: &Photo| match keys {
                    Keys::EditTimes(times) => times.get(&p.id).map(String::as_str),
                    _ => None,
                };
                // Photos never edited come first, as the oldest.
                time(a).cmp(&time(b))
            }
            Self::Rating => a.rating.cmp(&b.rating),
            Self::Pick => a.flag.cmp(&b.flag),
            Self::LabelColor => label_rank(&a.label).cmp(&label_rank(&b.label)),
            Self::LabelText => caseless(&a.label, &b.label),
            Self::FileName => natural(&a.filename, &b.filename),
            Self::Extension => caseless(extension(&a.filename), extension(&b.filename)),
            Self::Custom => {
                let at = |p: &Photo| match keys {
                    Keys::Positions(at) => at.get(&p.id).copied(),
                    _ => None,
                };
                // A photo not in the order (none should be) goes last.
                at(a)
                    .unwrap_or(usize::MAX)
                    .cmp(&at(b).unwrap_or(usize::MAX))
            }
            Self::AspectRatio => {
                let aspect = |p: &Photo| match keys {
                    Keys::Aspects(aspects) => aspects.get(&p.id).copied(),
                    _ => None,
                };
                // Photos of unknown shape go last.
                match (aspect(a), aspect(b)) {
                    (Some(a), Some(b)) => a.total_cmp(&b),
                    (a, b) => a.is_none().cmp(&b.is_none()),
                }
            }
        }
    }
}

/// What an order needs beyond [`Photo`], by photo.
#[derive(Debug, Default)]
pub enum Keys {
    #[default]
    None,
    /// When each edited photo was last edited ([`Catalog::edit_times`]).
    EditTimes(HashMap<PhotoId, String>),
    /// Each photo's width over its height, where it is known
    /// ([`Catalog::aspect_ratios`]).
    Aspects(HashMap<PhotoId, f32>),
    /// Each photo's place in the collection's custom order.
    Positions(HashMap<PhotoId, usize>),
}

/// Capture order, the order [`Catalog::photos`] lists photos in: by capture
/// time, then file name, then id, each compared byte by byte, as the
/// catalog's query orders them.
pub fn capture_order(a: &Photo, b: &Photo) -> Ordering {
    (&a.captured, &a.filename, a.id).cmp(&(&b.captured, &b.filename, b.id))
}

/// Lightroom's label color order: red, yellow, green, blue, purple, then
/// other labels, then none.
fn label_rank(label: &str) -> usize {
    match LABELS.iter().position(|l| *l == label) {
        Some(at) => at,
        None if label.is_empty() => LABELS.len() + 1,
        None => LABELS.len(),
    }
}
fn extension(filename: &str) -> &str {
    filename
        .rsplit_once('.')
        .map_or("", |(_, extension)| extension)
}
/// `a` against `b`, case aside, without allocating: sorting compares often.
fn caseless(a: &str, b: &str) -> Ordering {
    a.chars()
        .flat_map(char::to_lowercase)
        .cmp(b.chars().flat_map(char::to_lowercase))
}
/// File names as people read them: case aside, and runs of digits by value,
/// so IMG_9 comes before IMG_10. Compares in place, without allocating.
pub fn natural(text_a: &str, text_b: &str) -> Ordering {
    let (a, b) = (text_a.as_bytes(), text_b.as_bytes());
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            let ((x, next_i), (y, next_j)) = (digits(a, i), digits(b, j));
            let order = x.len().cmp(&y.len()).then_with(|| x.cmp(y));
            if order != Ordering::Equal {
                return order;
            }
            (i, j) = (next_i, next_j);
        } else {
            // One character each, case aside; `i` and `j` stay on character
            // boundaries, as digits are one byte.
            let (x, y) = (text_a[i..].chars().next(), text_b[j..].chars().next());
            let (Some(x), Some(y)) = (x, y) else { break };
            let order = x.to_lowercase().cmp(y.to_lowercase());
            if order != Ordering::Equal {
                return order;
            }
            i += x.len_utf8();
            j += y.len_utf8();
        }
    }
    (a.len() - i).cmp(&(b.len() - j))
}
/// The run of digits in `s` from `from`, without its leading zeros, and
/// where it ends.
fn digits(s: &[u8], from: usize) -> (&[u8], usize) {
    let end = s[from..]
        .iter()
        .position(|c| !c.is_ascii_digit())
        .map_or(s.len(), |n| from + n);
    let start = s[from..end]
        .iter()
        .position(|c| *c != b'0')
        .map_or(end, |n| from + n);
    (&s[start..end], end)
}

/// `visible`, filtered and sorted, with each stack's photos together in
/// stack order, where the first of them shown (its top, unless the filters
/// hide it) sorts; a collapsed stack shows that photo alone. A photo the
/// filters hide stays hidden, stacked or not: a filter shows each match.
/// The Library regroups All Photographs and folders so, after
/// [`Sort::sort`]; a collection and Previous Import aren't regrouped.
pub fn stacked(photos: &[Photo], visible: Vec<usize>) -> Vec<usize> {
    let key = |i: usize| photos[i].stack.map(|s| (s.id, photos[i].folder));
    let mut members: HashMap<_, Vec<usize>> = HashMap::new();
    for &i in &visible {
        if let Some(k) = key(i) {
            members.entry(k).or_default().push(i);
        }
    }
    if members.is_empty() {
        return visible;
    }
    for m in members.values_mut() {
        m.sort_by_key(|i| photos[*i].stack.map(|s| s.index));
    }
    let mut out = Vec::with_capacity(visible.len());
    for &i in &visible {
        let Some(k) = key(i) else {
            out.push(i);
            continue;
        };
        // The stack's photos come where its first one shown sorts.
        if members.get(&k).is_some_and(|m| m[0] == i) {
            let m = members.remove(&k).unwrap_or_default();
            if photos[i].stack.is_some_and(|s| s.collapsed) {
                out.push(i);
            } else {
                out.extend(m);
            }
        }
    }
    out
}

/// Lightroom's `sortDirection` for `reverse`, as a collection's options
/// keep it.
pub fn lightroom_direction(reverse: bool) -> &'static str {
    if reverse { "descending" } else { "ascending" }
}

#[cfg(test)]
#[path = "sort_tests.rs"]
mod tests;
