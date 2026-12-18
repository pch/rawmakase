//! The Library's layout kept across launches and when the catalog is read
//! again: its view, filter bar (with the Metadata filter's choices, strip and
//! columns), sort, grid and whether folders show their subfolders' photos
//! (see [`LibraryLayout`]). Each setting is saved under a stable key, so
//! renaming one in the interface keeps what was saved.
use super::cell::Style;
use super::facets::Attribute;
use super::filter::{EditStatus, Kind, Label, RatingOp};
use super::sort::Sort;
use super::views::View;
use crate::app::preferences::session::LibraryLayout;

/// A setting saved by key.
trait Keyed: Copy + PartialEq + Default + 'static {
    const ALL: &'static [Self];
    fn key(self) -> &'static str;
    /// The setting saved as `key`; the default for one not known.
    fn from_key(key: &str) -> Self {
        Self::ALL
            .iter()
            .copied()
            .find(|v| v.key() == key)
            .unwrap_or_default()
    }
}
impl Keyed for View {
    const ALL: &'static [Self] = &[
        Self::Grid,
        Self::Loupe,
        Self::Compare,
        Self::Survey,
        Self::People,
    ];
    fn key(self) -> &'static str {
        match self {
            Self::Grid => "grid",
            Self::Loupe => "loupe",
            Self::Compare => "compare",
            Self::Survey => "survey",
            Self::People => "people",
        }
    }
}
impl Keyed for Sort {
    const ALL: &'static [Self] = &Sort::ALL;
    fn key(self) -> &'static str {
        match self {
            Self::CaptureTime => "capture_time",
            Self::AddedOrder => "added_order",
            Self::EditTime => "edit_time",
            Self::Rating => "rating",
            Self::Pick => "pick",
            Self::LabelColor => "label_color",
            Self::LabelText => "label_text",
            Self::FileName => "file_name",
            Self::Extension => "extension",
            Self::AspectRatio => "aspect_ratio",
            // Never kept: it is a collection's, kept with the collection.
            Self::Custom => "custom",
        }
    }
}
impl Keyed for Style {
    const ALL: &'static [Self] = &Style::ALL;
    fn key(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Expanded => "expanded",
            Self::Plain => "plain",
        }
    }
}
impl Keyed for RatingOp {
    const ALL: &'static [Self] = &RatingOp::ALL;
    fn key(self) -> &'static str {
        match self {
            Self::AtLeast => "at_least",
            Self::AtMost => "at_most",
            Self::Exactly => "exactly",
        }
    }
}
impl Keyed for Kind {
    const ALL: &'static [Self] = &[Self::All, Self::Masters, Self::Copies];
    fn key(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Masters => "masters",
            Self::Copies => "copies",
        }
    }
}
impl Keyed for EditStatus {
    const ALL: &'static [Self] = &[Self::All, Self::Edited, Self::Unedited];
    fn key(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Edited => "edited",
            Self::Unedited => "unedited",
        }
    }
}
fn label_key(label: &Label) -> String {
    match label {
        Label::Color(name) => name.clone(),
        Label::None => "none".into(),
        Label::Other => "other".into(),
    }
}
fn label_from_key(key: &str) -> Label {
    match key {
        "none" => Label::None,
        "other" => Label::Other,
        name => Label::Color(name.into()),
    }
}

impl<
    C: std::ops::DerefMut<Target = super::LibraryCore>,
    U: std::ops::DerefMut<Target = super::LibraryUi>,
> super::LibraryHost<C, U>
{
    /// Returns to a layout kept from last time, after the source and
    /// selection are restored, so a Loupe, Compare or Survey has its photos.
    pub(crate) fn apply_layout(&mut self, layout: &LibraryLayout) {
        // A collection shown keeps its own order; the folders' comes back
        // when it is left.
        let sort = (Sort::from_key(&layout.sort), layout.reverse);
        if self.folder_sort.is_some() {
            self.folder_sort = Some(sort);
        } else {
            (self.filters.sort, self.filters.reverse) = sort;
        }
        let filters = &mut self.filters;
        filters.query = layout.query.clone();
        filters.flags = layout
            .flags
            .iter()
            .copied()
            .filter(|f| (-1..=1).contains(f))
            .collect();
        filters.rating = layout.rating.filter(|r| (0..=5).contains(r));
        filters.rating_op = RatingOp::from_key(&layout.rating_op);
        filters.labels = layout.labels.iter().map(|l| label_from_key(l)).collect();
        filters.kind = Kind::from_key(&layout.kind);
        filters.edit = EditStatus::from_key(&layout.edit);
        filters.enabled = !layout.filters_off;
        // An attribute this version doesn't know is left out.
        filters.metadata = layout
            .metadata
            .iter()
            .filter_map(|(key, chosen)| {
                let chosen: std::collections::BTreeSet<_> = chosen.iter().cloned().collect();
                Some((Attribute::from_key(key)?, chosen)).filter(|(_, c)| !c.is_empty())
            })
            .collect();
        self.ui.metadata_bar.open = layout.metadata_strip;
        self.ui.metadata_bar.set_columns(&layout.metadata_columns);
        if !layout.keyword_paths {
            self.translate_kept_keyword_names();
        }
        self.ui
            .keyword_sets
            .restore(layout.keyword_set.clone(), &layout.keyword_slots);
        self.ui.cell_style = Style::from_key(&layout.cell_style);
        if let Some(size) = layout.thumb_size.filter(|s| (110. ..=360.).contains(s)) {
            self.ui.thumb_size = size;
        }
        // The folders shown follow, and are filtered once with the rest.
        self.subfolders_shown = !layout.subfolders_hidden;
        if !self.selected_folders.is_empty() {
            self.filters.folder_scope = self.folders_scope(&self.selected_folders);
        }
        self.filter();
        // A view of one photo or more opens only on a photo still shown; the People
        // view shows people, whatever photos are shown.
        let view = View::from_key(&layout.view);
        if view == View::People
            || view != View::Grid
                && self.selection.active.is_some_and(|id| {
                    self.visible
                        .iter()
                        .any(|i| self.session.photos()[*i].id == id)
                })
        {
            self.set_view(view);
        }
    }
}

impl<C: std::ops::Deref<Target = super::LibraryCore>, U: std::ops::Deref<Target = super::LibraryUi>>
    super::LibraryHost<C, U>
{
    /// How the Library shows its photos now, to keep.
    pub(crate) fn layout(&self) -> LibraryLayout {
        let filters = &self.filters;
        LibraryLayout {
            view: self.view().key().into(),
            // The folders' order, not the collection shown's.
            sort: self.folder_sort.map_or(filters.sort, |f| f.0).key().into(),
            reverse: self.folder_sort.map_or(filters.reverse, |f| f.1),
            cell_style: self.ui.cell_style.key().into(),
            thumb_size: Some(self.ui.thumb_size),
            query: filters.query.clone(),
            flags: filters.flags.iter().copied().collect(),
            rating: filters.rating,
            rating_op: filters.rating_op.key().into(),
            labels: filters.labels.iter().map(label_key).collect(),
            kind: filters.kind.key().into(),
            edit: filters.edit.key().into(),
            filters_off: !filters.enabled,
            subfolders_hidden: !self.subfolders_shown,
            metadata: filters
                .metadata
                .iter()
                .filter(|(_, chosen)| !chosen.is_empty())
                .map(|(attribute, chosen)| {
                    (attribute.key().into(), chosen.iter().cloned().collect())
                })
                .collect(),
            metadata_strip: self.ui.metadata_bar.open,
            metadata_columns: self
                .ui
                .metadata_bar
                .columns()
                .iter()
                .map(|a| a.key().into())
                .collect(),
            keyword_paths: true,
            keyword_set: self.ui.keyword_sets.kept().0,
            keyword_slots: self.ui.keyword_sets.kept().1,
        }
    }
}
