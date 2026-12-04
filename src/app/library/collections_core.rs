//! Collection tree building and listing for the Library.
use super::core::LibraryCore;
use crate::catalog::{Collection, CollectionId, CollectionKind, PhotoId};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) struct CollectionNode {
    pub id: CollectionId,
    pub name: String,
    pub parent: Option<CollectionId>,
    pub set: bool,
    pub count: usize,
    /// For a smart collection, what is known of its members.
    pub smart: Option<SmartCount>,
    /// The target collection, B's, marked `+` as Lightroom marks it.
    pub target: bool,
    pub children: Vec<CollectionNode>,
}
impl CollectionNode {
    /// It and everything inside it.
    pub(super) fn subtree(&self, ids: &mut HashSet<CollectionId>) {
        ids.insert(self.id);
        for child in &self.children {
            child.subtree(ids);
        }
    }
}

/// What a row asked for.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum RowAction {
    /// Show the collection's photos, or a set's.
    Select(CollectionId),
    /// Photos dropped on a collection.
    AddPhotos(CollectionId, Vec<PhotoId>),
    /// A collection or set dropped on a set (`None`: the top level).
    Move(CollectionId, Option<CollectionId>),
    /// Create Collection… (`set` false) or Create Collection Set… in a set.
    Create {
        set: bool,
        parent: Option<CollectionId>,
    },
    Rename(CollectionId),
    Delete(CollectionId),
    /// Edit Smart Collection: a smart collection's double-click or menu.
    EditSmart(CollectionId),
    /// Create Smart Collection… in a set (`None`: at the top).
    CreateSmart(Option<CollectionId>),
    /// Set as Target Collection (`None`: the Quick Collection).
    SetTarget(Option<CollectionId>),
}

/// What the panel shows of a smart collection's members.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SmartCount {
    Pending,
    Photos(usize),
    /// Its rules can't be evaluated, or the catalog couldn't be read.
    Unknown,
}

/// The panel's tree, ordered as Lightroom orders it: sets first, then
/// collections, each by name. A set is left out when everything in it is
/// hidden. `smart` is what is known of smart collections' members.
pub(super) fn tree(
    collections: &[Collection],
    counts: &HashMap<CollectionId, HashSet<PhotoId>>,
    smart: &HashMap<CollectionId, SmartCount>,
    target: Option<CollectionId>,
) -> Vec<CollectionNode> {
    let mut children: HashMap<Option<CollectionId>, Vec<&Collection>> = HashMap::new();
    let ids: HashSet<CollectionId> = collections.iter().map(|c| c.id).collect();
    for c in collections {
        // A parent that isn't in the catalog puts the collection at the top.
        let parent = c.parent.filter(|p| ids.contains(p) && *p != c.id);
        children.entry(parent).or_default().push(c);
    }
    let mut seen = HashSet::new();
    nodes(None, &children, counts, smart, target, &mut seen)
}

fn nodes(
    parent: Option<CollectionId>,
    children: &HashMap<Option<CollectionId>, Vec<&Collection>>,
    counts: &HashMap<CollectionId, HashSet<PhotoId>>,
    smart: &HashMap<CollectionId, SmartCount>,
    target: Option<CollectionId>,
    seen: &mut HashSet<CollectionId>,
) -> Vec<CollectionNode> {
    let mut out = Vec::new();
    for c in children.get(&parent).into_iter().flatten() {
        // A parent cycle in a damaged catalog would otherwise never end.
        if !seen.insert(c.id) {
            continue;
        }
        match c.kind {
            CollectionKind::Set => {
                let inner = nodes(Some(c.id), children, counts, smart, target, seen);
                let had_children = children.get(&Some(c.id)).is_some_and(|v| !v.is_empty());
                if inner.is_empty() && had_children {
                    continue;
                }
                out.push(CollectionNode {
                    id: c.id,
                    name: c.name.clone(),
                    parent,
                    set: true,
                    count: 0,
                    smart: None,
                    target: false,
                    children: inner,
                });
            }
            CollectionKind::Collection => out.push(CollectionNode {
                id: c.id,
                name: c.name.clone(),
                parent,
                set: false,
                count: counts.get(&c.id).map_or(0, HashSet::len),
                smart: None,
                target: target == Some(c.id),
                children: Vec::new(),
            }),
            CollectionKind::Smart => {
                let known = smart.get(&c.id).copied().unwrap_or(SmartCount::Pending);
                out.push(CollectionNode {
                    id: c.id,
                    name: c.name.clone(),
                    parent,
                    set: false,
                    count: match known {
                        SmartCount::Photos(n) => n,
                        _ => 0,
                    },
                    smart: Some(known),
                    target: false,
                    children: Vec::new(),
                });
            }
            CollectionKind::System => {}
        }
    }
    out.sort_by_cached_key(|n| (!n.set, n.name.to_lowercase()));
    out
}

pub(in crate::app) use super::place::ListedCollection;

impl LibraryCore {
    /// The collections and sets as the panel shows them, in its order, each
    /// set before what is in it.
    pub(in crate::app) fn listed_collections(&self) -> Vec<ListedCollection> {
        let nodes = tree(
            self.session.collections(),
            self.session.collection_photos(),
            self.smart_counts(),
            self.target(),
        );
        let mut out = Vec::new();
        self.list_nodes(&nodes, &mut out);
        out
    }
    fn list_nodes(&self, nodes: &[CollectionNode], out: &mut Vec<ListedCollection>) {
        // Counts kept while smart collections are worked out again, after a
        // change they may see, are the panel's but not yet true.
        let current = self.smart_current();
        for node in nodes {
            let takes_photos =
                self.session.collections().iter().any(|c| {
                    c.id == node.id && c.kind == CollectionKind::Collection && c.takes_photos
                });
            let (kind, photos, smart) = match node.smart {
                _ if node.set => ("set", Some(self.source_members(node.id).len()), None),
                None => ("collection", Some(node.count), None),
                Some(_) if !current => ("smart", None, Some("pending")),
                Some(SmartCount::Photos(n)) => ("smart", Some(n), Some("ready")),
                Some(SmartCount::Pending) => ("smart", None, Some("pending")),
                Some(SmartCount::Unknown) => ("smart", None, Some("unsupported")),
            };
            out.push(ListedCollection {
                id: node.id,
                name: node.name.clone(),
                kind,
                parent_id: node.parent,
                photos,
                takes_photos,
                smart,
            });
            self.list_nodes(&node.children, out);
        }
    }
}
