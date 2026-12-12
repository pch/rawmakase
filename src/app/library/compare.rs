//! Lightroom's Compare (C): the select and a candidate side by side, to keep
//! the better of two. Left and Right move the candidate along the photos
//! shown, Up makes it the select, Down swaps the two. A click makes a photo
//! active: rating, flag and label keys go to it, and the panels show it.
//! Both are shown at the size of their half, with their edits (see `stage`).
use super::Action;
use super::grid::filter_caption;
use super::loupe::{paint_region, zoomed_rect};
use super::stage::MARGIN;
use super::zoom::Regions;
use crate::app::ui::design::{Tone, inset, space, text};
use crate::app::ui::icons::{self, Icon};
use crate::app::ui::theme;
use crate::app::view::navigator::Zoom;
use crate::catalog::PhotoId;
use eframe::egui::{self, Rect, Vec2};
use std::collections::{HashMap, HashSet};

/// One of the two photos.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Side {
    #[default]
    Select,
    Candidate,
}
impl Side {
    fn name(self) -> &'static str {
        match self {
            Self::Select => "Select",
            Self::Candidate => "Candidate",
        }
    }
    fn index(self) -> usize {
        match self {
            Self::Select => 0,
            Self::Candidate => 1,
        }
    }
    fn other(self) -> Self {
        match self {
            Self::Select => Self::Candidate,
            Self::Candidate => Self::Select,
        }
    }
}

/// One side's zoom, as Lightroom's Compare zooms each photo in place.
pub(super) struct Pane {
    pub zoom: Zoom,
    /// Its photo's pixels in view, read at 1:1.
    pub regions: Regions,
    /// Where the photo was drawn last frame, to place a click on it.
    shown: Option<Rect>,
    /// Dragged this frame, in points, to pan by as it is drawn.
    drag: Vec2,
}
impl Pane {
    fn new(wake: crate::app::shell::host::Wake) -> Self {
        Self {
            zoom: Zoom::default(),
            regions: Regions::new(wake),
            shown: None,
            drag: Vec2::ZERO,
        }
    }
}

/// What Compare found of a zoomed RAW's or edited photo's 1:1 preview.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) struct OneToOne {
    /// The photo's edit stamp and file it was looked up at; a later edit,
    /// or the file renamed, looks again.
    pub stamp: u64,
    pub path: std::path::PathBuf,
    /// What it is stored under (`preview_build::identity`).
    pub identity: String,
    /// Built, for that edit, and kept in the preview cache.
    pub stored: bool,
}

pub(super) struct Compare {
    pub select: Option<PhotoId>,
    /// None when no other photo is shown.
    pub candidate: Option<PhotoId>,
    pub active: Side,
    /// The selection as Compare last set it; one changed since, by undo or
    /// a new virtual copy, is followed.
    synced: Option<super::selection::Selection>,
    /// Undo or redo restored a place: its selection is followed as it is.
    pub restored: bool,
    /// The select's and the candidate's zoom.
    pub panes: [Pane; 2],
    /// Zoom and pan apply to one side alone (Lightroom's Unlink Focus);
    /// linked, the other side follows.
    pub unlinked: bool,
    /// The 1:1 previews of the photos compared, as last looked up.
    pub one_to_one: HashMap<PhotoId, OneToOne>,
    /// The 1:1 previews asked to be built, by photo, file and identity: not
    /// asked again until the photo is zoomed in again.
    pub asked: HashSet<(PhotoId, std::path::PathBuf, String)>,
    /// Whether previews are being built, for the note on a photo waiting.
    pub building: bool,
    /// The zoomed photos that need a 1:1 preview, with their edit stamps,
    /// as last drawn: the editor builds them.
    pub wants: Vec<(PhotoId, u64)>,
    /// Both sides' zoom before the last click on `Side` toggled it, and
    /// when, for a double-click there to undo.
    before_click: Option<([Zoom; 2], f64, Side)>,
    /// The side dragged this frame, whose pan a linked side takes.
    dragged: Option<Side>,
}
impl Compare {
    pub(super) fn new(wake: crate::app::shell::host::Wake) -> Self {
        Self {
            select: None,
            candidate: None,
            active: Side::default(),
            synced: None,
            restored: false,
            panes: [Pane::new(wake.clone()), Pane::new(wake)],
            unlinked: false,
            one_to_one: HashMap::new(),
            asked: HashSet::new(),
            building: false,
            wants: Vec::new(),
            before_click: None,
            dragged: None,
        }
    }
    fn id(&self, side: Side) -> Option<PhotoId> {
        match side {
            Side::Select => self.select,
            Side::Candidate => self.candidate,
        }
    }
    /// Lets go of `side`'s 1:1 pixels.
    fn release_side(&mut self, side: Side) {
        let regions = &mut self.panes[side.index()].regions;
        if regions.holds() {
            regions.release();
        }
    }
    /// Lets go of both sides' 1:1 pixels.
    fn release(&mut self) {
        self.release_side(Side::Select);
        self.release_side(Side::Candidate);
        self.wants.clear();
    }
    /// Converts the 1:1 pixels to `display` from now on.
    pub(super) fn set_display(
        &mut self,
        display: &crate::app::preferences::display_profile::DisplayProfile,
    ) {
        for pane in &mut self.panes {
            pane.regions.set_display(display.clone());
        }
    }
    /// With focus linked, the other side takes `side`'s zoom and pan.
    fn follow(&mut self, side: Side) {
        if !self.unlinked {
            self.copy_zoom(side);
        }
    }
    /// The side other than `from` takes its zoom, level and pan.
    pub(super) fn copy_zoom(&mut self, from: Side) {
        let zoom = self.panes[from.index()].zoom;
        self.panes[from.other().index()].zoom = zoom;
    }
    /// Z or a click: zoomed in at `at` (fractions of the photo; the centre
    /// shown when None), or back to Fit; with focus linked, both sides.
    fn toggle_zoom(&mut self, side: Side, at: Option<[f32; 2]>) {
        let zoom = &mut self.panes[side.index()].zoom;
        if zoom.on {
            zoom.fit();
        } else {
            if let Some(at) = at {
                zoom.pan = at;
            }
            zoom.on = true;
        }
        self.follow(side);
    }
    /// The padlock: linking focus brings the other side to the active one's.
    fn set_linked(&mut self, linked: bool) {
        self.unlinked = !linked;
        if linked {
            self.copy_zoom(self.active);
            self.retry_zoomed();
        }
    }
    /// The photos zoomed in have their 1:1 previews looked up again, and
    /// built should one not be there (failed, stopped or discarded).
    pub(super) fn retry_zoomed(&mut self) {
        let zoomed: Vec<PhotoId> = [Side::Select, Side::Candidate]
            .into_iter()
            .filter(|side| self.panes[side.index()].zoom.on)
            .filter_map(|side| self.id(side))
            .collect();
        self.asked.retain(|(id, ..)| !zoomed.contains(id));
        self.one_to_one.retain(|id, _| !zoomed.contains(id));
    }
}

impl super::LibraryUi {
    /// Lets go of Compare's 1:1 pixels and their textures.
    pub(super) fn release_compare(&mut self) {
        self.compare.release();
        for (i, pane) in self.compare.panes.iter().enumerate() {
            self.gpu.prune_compare_zoom(i, &pane.regions);
        }
    }
    /// Forgets the 1:1 previews Compare found built, as they may be gone or
    /// out of date (cleared, or made with other defaults): they are asked
    /// for again.
    pub(super) fn forget_compare_one_to_one(&mut self) {
        let compare = &mut self.compare;
        compare.one_to_one.clear();
        compare.asked.clear();
        // The photos Compare wants stay, to be looked up again this frame.
        compare.release_side(Side::Select);
        compare.release_side(Side::Candidate);
        for (i, pane) in self.compare.panes.iter().enumerate() {
            self.gpu.prune_compare_zoom(i, &pane.regions);
        }
    }
}

impl<
    C: std::ops::DerefMut<Target = super::LibraryCore>,
    U: std::ops::DerefMut<Target = super::LibraryUi>,
> super::LibraryHost<C, U>
{
    /// C: the active photo as the select, beside the next photo selected
    /// with it, or else the next one shown.
    pub(crate) fn open_compare(&mut self) {
        self.close_people_view();
        let Some(select) = self
            .selection
            .active
            .or_else(|| self.visible.first().map(|i| self.session.photos()[*i].id))
        else {
            return;
        };
        self.ui.loupe.reset();
        // Each Compare starts at Fit, as the Loupe starts again.
        for pane in &mut self.ui.compare.panes {
            pane.zoom.fit();
        }
        self.core.view = super::core::View::Compare;
        // A place restored while Compare was closed is no news to it.
        self.ui.compare.restored = false;
        self.seed_compare(select);
    }
    /// `select` as the select, beside the next photo selected with it, or
    /// else the next one shown; the select is active.
    fn seed_compare(&mut self, select: PhotoId) {
        let others: Vec<PhotoId> = self
            .selected_ids()
            .into_iter()
            .filter(|id| *id != select)
            .collect();
        let at = self
            .visible
            .iter()
            .position(|i| self.session.photos()[*i].id == select);
        let after = |id: &PhotoId| {
            let position = self
                .visible
                .iter()
                .position(|i| self.session.photos()[*i].id == *id);
            position > at
        };
        let candidate = others
            .iter()
            .find(|id| after(id))
            .or(others.first())
            .copied()
            .or_else(|| self.next_candidate(select, None, 1))
            .or_else(|| self.next_candidate(select, None, -1));
        self.ui.compare.select = Some(select);
        self.ui.compare.candidate = candidate;
        self.ui.compare.active = Side::Select;
        self.sync_compare_selection();
    }
    /// Esc or G: back to the grid, with both photos selected.
    pub(crate) fn close_compare(&mut self) {
        self.ui.release_compare();
        if self.compare_open() {
            self.core.view = super::core::View::Grid;
            self.scroll_to_active = true;
        }
    }
    /// The photo `by` steps from `from` (or from the select) among those
    /// shown, passing over the select; None at either end.
    fn next_candidate(&self, select: PhotoId, from: Option<PhotoId>, by: isize) -> Option<PhotoId> {
        let ids: Vec<PhotoId> = self
            .visible
            .iter()
            .map(|i| self.session.photos()[*i].id)
            .collect();
        let from = from.filter(|id| ids.contains(id)).unwrap_or(select);
        let mut at = ids.iter().position(|id| *id == from)? as isize;
        loop {
            at += by.signum();
            let id = *ids.get(usize::try_from(at).ok()?)?;
            if id != select {
                return Some(id);
            }
        }
    }
    /// Left or Right: the candidate before or after, which becomes active.
    pub(super) fn step_candidate(&mut self, by: isize) {
        let Some(select) = self.ui.compare.select else {
            return;
        };
        if let Some(next) = self.next_candidate(select, self.ui.compare.candidate, by) {
            self.ui.compare.candidate = Some(next);
            self.ui.compare.active = Side::Candidate;
            self.sync_compare_selection();
        }
    }
    /// Up: the candidate becomes the select, beside the next candidate.
    pub(super) fn make_select(&mut self) {
        let Some(chosen) = self.ui.compare.candidate else {
            return;
        };
        self.ui.compare.select = Some(chosen);
        self.ui.compare.candidate = self
            .next_candidate(chosen, None, 1)
            .or_else(|| self.next_candidate(chosen, None, -1));
        self.ui.compare.active = Side::Candidate;
        self.sync_compare_selection();
    }
    /// Down: the select and candidate change places; the active photo stays.
    pub(super) fn swap_compare(&mut self) {
        if self.ui.compare.candidate.is_none() {
            return;
        }
        let compare = &mut self.ui.compare;
        std::mem::swap(&mut compare.select, &mut compare.candidate);
        compare.active = match compare.active {
            Side::Select => Side::Candidate,
            Side::Candidate => Side::Select,
        };
        self.sync_compare_selection();
    }
    /// A filmstrip click: the select activates its side; any other photo
    /// becomes the candidate, as in Lightroom.
    pub(super) fn compare_pick(&mut self, id: PhotoId) {
        if Some(id) == self.ui.compare.select {
            self.activate(Side::Select);
        } else {
            self.ui.compare.candidate = Some(id);
            self.activate(Side::Candidate);
        }
    }
    fn activate(&mut self, side: Side) {
        if self.ui.compare.id(side).is_some() {
            self.ui.compare.active = side;
            self.sync_compare_selection();
        }
    }
    /// Selects the two photos, with the active one active, so the panels,
    /// the filmstrip and the keys follow Compare.
    pub(super) fn sync_compare_selection(&mut self) {
        let active = self
            .ui
            .compare
            .id(self.ui.compare.active)
            .or(self.ui.compare.select);
        self.selection.selected = [self.ui.compare.select, self.ui.compare.candidate]
            .into_iter()
            .flatten()
            .collect();
        self.selection.active = active;
        self.selection.anchor = active;
        self.ui.compare.synced = Some(self.selection.clone());
    }
    /// A rating, flag or label key in Compare: the active photo only. With
    /// Shift, the candidate moves on.
    pub(crate) fn edit_compared(
        &mut self,
        edit: crate::app::library::photo_metadata::Edit,
        advance: bool,
    ) -> anyhow::Result<()> {
        let Some(id) = self.ui.compare.id(self.ui.compare.active) else {
            return Ok(());
        };
        let recorded = self.changes.metadata.len();
        self.edit_metadata(id, edit, false)?;
        // The selection the edit left is Compare's own to reconcile, not
        // another command's to follow.
        self.ui.compare.synced = Some(self.selection.clone());
        // A photo the filter now hides has already given way to the next.
        let hidden = !self.is_shown(id);
        self.keep_compared_shown();
        if advance && !hidden {
            self.step_candidate(1);
        }
        self.sync_compare_selection();
        // Redo returns to the pair the edit left.
        let place = self.place();
        if self.changes.metadata.len() > recorded
            && let Some(command) = self.changes.metadata.last_mut()
        {
            command.place_after = place;
        }
        Ok(())
    }
    fn is_shown(&self, id: PhotoId) -> bool {
        self.visible
            .iter()
            .any(|i| self.session.photos()[*i].id == id)
    }
    /// Keeps Compare to the selection and the photos shown. A selection
    /// another command changed (undo, a menu, a new virtual copy) is
    /// followed, keeping the select while it is shown. A photo removed, or
    /// hidden by another source or filter, gives way: the candidate to the
    /// next photo shown, the select to the candidate, both to the photos
    /// shown. The active photo stays active wherever it is. Returns the
    /// select; None when nothing is shown.
    pub(super) fn keep_compared_shown(&mut self) -> Option<PhotoId> {
        self.sync_ui();
        let active = self.ui.compare.id(self.ui.compare.active);
        // A filter or source that hid the active photo pruned the selection
        // and moved it off that photo; that is reconciled below, keeping its
        // role. Any other change, such as undo restoring a place or a removed
        // copy's master being selected, is followed.
        let hidden = active.is_some_and(|id| self.photo(id).is_some() && !self.is_shown(id));
        let pruned = self
            .ui
            .compare
            .synced
            .as_ref()
            .is_some_and(|synced| self.selection.selected.is_subset(&synced.selected));
        let restored = std::mem::take(&mut self.ui.compare.restored);
        if self.ui.compare.synced.as_ref() != Some(&self.selection)
            && (restored || !(hidden && pruned))
        {
            self.follow_selection();
        }
        let (active, side) = (
            self.ui.compare.id(self.ui.compare.active),
            self.ui.compare.active,
        );
        if self
            .ui
            .compare
            .candidate
            .is_some_and(|id| !self.is_shown(id))
        {
            self.ui.compare.candidate = None;
        }
        if self.ui.compare.select.is_some_and(|id| !self.is_shown(id)) {
            self.ui.compare.select = self.ui.compare.candidate.take();
        }
        if self.ui.compare.select.is_none() {
            self.ui.compare.select = self.visible.first().map(|i| self.session.photos()[*i].id);
        }
        let select = self.ui.compare.select?;
        if self.ui.compare.candidate.is_none() {
            self.ui.compare.candidate = self
                .next_candidate(select, None, 1)
                .or_else(|| self.next_candidate(select, None, -1));
        }
        // The active photo where it is now; one hidden passes its role on.
        self.ui.compare.active = if active == Some(select) {
            Side::Select
        } else if active.is_some() && active == self.ui.compare.candidate {
            Side::Candidate
        } else if active.is_some_and(|id| !self.is_shown(id)) && self.ui.compare.id(side).is_some()
        {
            side
        } else {
            Side::Select
        };
        Some(select)
    }
    /// Takes up a selection another command made: the select stays while
    /// it is shown, beside the active photo or another one selected;
    /// otherwise Compare starts again from the active photo.
    fn follow_selection(&mut self) {
        let Some(active) = self.selection.active.filter(|id| self.is_shown(*id)) else {
            return;
        };
        let Some(select) = self.ui.compare.select.filter(|id| self.is_shown(*id)) else {
            self.seed_compare(active);
            return;
        };
        if active == select {
            let other = self
                .selected_ids()
                .into_iter()
                .find(|id| *id != select && self.is_shown(*id));
            self.ui.compare.candidate = other.or(self.ui.compare.candidate);
            self.ui.compare.active = Side::Select;
        } else {
            self.ui.compare.candidate = Some(active);
            self.ui.compare.active = Side::Candidate;
        }
        self.sync_compare_selection();
    }
    pub(super) fn compare_keys(
        &mut self,
        keys: &crate::app::shell::frame_keys::FrameKeys,
        presses: &[crate::app::shell::keymap::Press],
    ) {
        use crate::app::shell::commands::registry::bindings as b;
        for press in presses {
            // B, Cmd+B and Cmd+Shift+B, for the active photo, once per press.
            if let Some(command) =
                super::selection::quick_command(keys, press, &super::selection::QUICK_COMPARE)
            {
                let ids = self.selection.active.into_iter().collect();
                self.quick_key(command, ids)
            } else if keys.is(press, &b::COMPARE_PREVIOUS) {
                self.step_candidate(-1)
            } else if keys.is(press, &b::COMPARE_NEXT) {
                self.step_candidate(1)
            } else if keys.is(press, &b::COMPARE_MAKE_SELECT) {
                self.make_select()
            } else if keys.is(press, &b::COMPARE_SWAP) {
                self.swap_compare()
            } else if keys.is(press, &b::COMPARE_ZOOM) {
                self.toggle_compare_zoom()
            } else if keys.is(press, &b::COMPARE_CLOSE) {
                self.close_compare()
            } else if keys.is(press, &b::COMPARE_LOUPE) {
                self.open_loupe()
            } else if keys.is(press, &b::COMPARE_SURVEY) {
                self.open_survey()
            } else {
                continue;
            }
            keys.take_press(press);
        }
    }
    /// Compare in place of the grid: the two photos, with a toolbar.
    pub(super) fn compare(&mut self, ui: &mut egui::Ui, chrome: bool) -> Action {
        let palette = theme::palette(ui.ctx());
        if self.keep_compared_shown().is_none() {
            self.close_compare();
            return Action::None;
        }
        self.sync_compare_selection();
        // On the photo's backdrop, as the view above it.
        if chrome {
            egui::Panel::bottom("library-compare-toolbar")
                .frame(
                    egui::Frame::new()
                        .fill(palette.photo_backdrop())
                        .inner_margin(inset::BAR),
                )
                .show_separator_line(false)
                .show(ui, |ui| self.compare_toolbar(ui));
            // Done, or a view button, left Compare.
            if !self.compare_open() {
                self.ui.release_compare();
                return Action::None;
            }
        }
        let area = ui.available_rect_before_wrap();
        ui.allocate_rect(area, egui::Sense::hover());
        ui.painter().rect_filled(area, 0., palette.photo_backdrop());
        let inner = area.shrink(MARGIN);
        let half = Vec2::new((inner.width() - MARGIN) / 2., inner.height());
        let panes = [
            (Side::Select, Rect::from_min_size(inner.min, half)),
            (
                Side::Candidate,
                Rect::from_min_size(inner.min + Vec2::new(half.x + MARGIN, 0.), half),
            ),
        ];
        let compared = [self.ui.compare.select, self.ui.compare.candidate];
        self.ui
            .compare
            .one_to_one
            .retain(|id, _| compared.contains(&Some(*id)));
        self.ui.compare.wants.clear();
        if compared[1].is_none() {
            let lib_ui = &mut *self.ui;
            lib_ui.compare.release_side(Side::Candidate);
            let regions = &lib_ui.compare.panes[Side::Candidate.index()].regions;
            lib_ui
                .gpu
                .prune_compare_zoom(Side::Candidate.index(), regions);
        }
        // Both sides take their clicks and drags first, so a linked side
        // follows in the same frame.
        for (side, rect) in panes {
            if self.compare_input(ui, side, rect) {
                return Action::None;
            }
        }
        self.begin_preview_slot(super::PreviewSlot::Compare);
        self.begin_screen_slot(super::ScreenSlot::Compare);
        for (side, rect) in panes {
            self.compare_pane(ui, side, rect);
        }
        // A linked side takes the dragged side's pan, as kept within its
        // photo: the same point of both stays in the middle, whatever their
        // sizes.
        let compare = &mut self.ui.compare;
        if let Some(side) = compare.dragged.take()
            && !compare.unlinked
        {
            let pan = compare.panes[side.index()].zoom.pan;
            let other = &mut compare.panes[side.other().index()].zoom;
            if other.on && other.pan != pan {
                other.pan = pan;
                ui.ctx().request_repaint();
            }
        }
        self.commit_preview_slot(super::PreviewSlot::Compare, 0);
        self.commit_screen_slot(super::ScreenSlot::Compare);
        Action::None
    }
    fn compare_toolbar(&mut self, ui: &mut egui::Ui) {
        let palette = theme::palette(ui.ctx());
        let button = |ui: &mut egui::Ui, text: &str, hover: &str, enabled: bool| {
            ui.add_enabled(
                enabled,
                egui::Button::new(egui::RichText::new(text).size(text::SMALL)).small(),
            )
            .on_hover_text(hover)
            .clicked()
        };
        ui.horizontal(|ui| {
            self.view_buttons(ui);
            ui.add_space(space::L);
            let two = self.ui.compare.candidate.is_some();
            if button(ui, "Swap", "Swap the select and the candidate (Down)", two) {
                self.swap_compare();
            }
            if button(ui, "Make Select", "Make the candidate the select (Up)", two) {
                self.make_select();
            }
            ui.add_space(space::L);
            let linked = !self.ui.compare.unlinked;
            if focus_lock(ui, linked).clicked() {
                self.ui.compare.set_linked(!linked);
            }
            if button(
                ui,
                "Sync",
                "Zoom the candidate as the select is zoomed",
                two && self.ui.compare.unlinked,
            ) {
                self.ui.compare.copy_zoom(Side::Select);
                self.ui.compare.retry_zoomed();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if button(ui, "Done", "Back to the grid (Esc)", true) {
                    self.close_compare();
                }
                ui.label(filter_caption(
                    &palette,
                    "Left / Right change the candidate",
                ));
            });
        });
    }
    /// Outside the Library, Compare holds none of its 1:1 pixels.
    pub(in crate::app) fn release_compare_zoom(&mut self) {
        self.ui.release_compare();
    }
    /// The zoomed RAWs and edited photos whose 1:1 preview isn't looked up
    /// at their edit as it stands, with their edit stamps; `building` says
    /// whether previews are being built meanwhile.
    pub(in crate::app) fn compare_wants_one_to_one(
        &mut self,
        building: bool,
    ) -> Vec<(PhotoId, u64)> {
        self.ui.compare.building = building;
        let compare = &self.ui.compare;
        compare
            .wants
            .iter()
            .filter(|(id, stamp)| {
                let path = self.photo(*id).map(|p| &p.path);
                compare
                    .one_to_one
                    .get(id)
                    .is_none_or(|found| found.stamp != *stamp || Some(&found.path) != path)
            })
            .copied()
            .collect()
    }
    /// What the editor found of `id`'s 1:1 preview; one it `asked` to be
    /// built isn't asked for again.
    pub(in crate::app) fn set_compare_one_to_one(
        &mut self,
        id: PhotoId,
        found: OneToOne,
        asked: bool,
    ) {
        let compare = &mut self.ui.compare;
        if asked {
            compare
                .asked
                .insert((id, found.path.clone(), found.identity.clone()));
        }
        compare.one_to_one.insert(id, found);
    }
    /// Whether `id`'s 1:1 preview of `path` under `identity` was asked to be
    /// built.
    pub(in crate::app) fn compare_asked(
        &self,
        id: PhotoId,
        path: &std::path::Path,
        identity: &str,
    ) -> bool {
        self.ui
            .compare
            .asked
            .contains(&(id, path.to_owned(), identity.to_owned()))
    }
    /// A 1:1 preview of `id` was built, or not: it is looked up again, and a
    /// side that found none reads it again.
    pub(in crate::app) fn compare_one_to_one_built(&mut self, id: PhotoId) {
        let compare = &mut self.ui.compare;
        compare.one_to_one.remove(&id);
        for pane in &mut compare.panes {
            // An error come in since the last frame counts too, and one
            // still on its way would come in after the rebuild.
            pane.regions.poll();
            let failing = pane.regions.error.is_some() || pane.regions.pending();
            if pane.regions.photo == Some(id) && failing {
                pane.regions.release();
            }
        }
    }
    /// Z: the active side zooms in at the middle of what it shows, or back
    /// to Fit; with focus linked, both sides.
    pub(super) fn toggle_compare_zoom(&mut self) {
        let side = self.ui.compare.active;
        self.ui.compare.before_click = None;
        self.ui.compare.toggle_zoom(side, None);
        self.ui.compare.retry_zoomed();
    }
    /// A click on `side`'s photo makes it active and zooms in at the point
    /// clicked, or back to Fit, as Lightroom's Compare does; a drag pans the
    /// zoomed photo; a double-click opens it in the Loupe, its first click's
    /// zoom undone. Returns whether the Loupe opened.
    fn compare_input(&mut self, ui: &mut egui::Ui, side: Side, rect: Rect) -> bool {
        let id = egui::Id::new(("library-compare", side.name()));
        let response = ui.interact(rect, id, egui::Sense::click_and_drag());
        if self.ui.compare.id(side).is_none() {
            return false;
        }
        let now = ui.ctx().input(|i| i.time);
        // The caption below only makes the photo active.
        let area = super::stage::image_area(rect);
        let on_area = |pos: Option<egui::Pos2>| pos.is_some_and(|pos| area.contains(pos));
        let compare = &mut self.ui.compare;
        if response.double_clicked() || response.triple_clicked() {
            if let Some((before, ..)) = compare
                .before_click
                .take()
                .filter(|(_, at, clicked)| now - at < 1. && *clicked == side)
            {
                for (pane, zoom) in compare.panes.iter_mut().zip(before) {
                    pane.zoom = zoom;
                }
            }
            self.activate(side);
            self.open_loupe();
            return true;
        }
        let pane = &mut compare.panes[side.index()];
        let pressed_on_area = on_area(ui.ctx().input(|i| i.pointer.press_origin()));
        if response.dragged() && pane.zoom.on && pressed_on_area {
            pane.drag += response.drag_delta();
            compare.dragged = Some(side);
        }
        if response.clicked() {
            let pos = response.interact_pointer_pos();
            let pane = &compare.panes[side.index()];
            let at = pos
                .zip(pane.shown)
                .filter(|(pos, shown)| shown.contains(*pos))
                .map(|(pos, shown)| {
                    [
                        ((pos.x - shown.left()) / shown.width()).clamp(0., 1.),
                        ((pos.y - shown.top()) / shown.height()).clamp(0., 1.),
                    ]
                });
            // Zooming in starts on the photo, not in the margin around it.
            if on_area(pos) && (pane.zoom.on || at.is_some()) {
                compare.before_click = Some((compare.panes.each_ref().map(|p| p.zoom), now, side));
                compare.toggle_zoom(side, at);
                compare.retry_zoomed();
            } else {
                compare.before_click = None;
            }
            self.activate(side);
        }
        false
    }
    /// One photo of the two, fitted to `rect` with its caption below, or
    /// zoomed: its 1:1 pixels in view over its preview enlarged.
    fn compare_pane(&mut self, ui: &mut egui::Ui, side: Side, rect: Rect) {
        let photo = self
            .ui
            .compare
            .id(side)
            .and_then(|id| self.photo(id))
            .cloned();
        let Some(photo) = photo else {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "No other photo to compare",
                egui::FontId::proportional(text::LABEL),
                theme::palette(ui.ctx()).tone(Tone::FAINT),
            );
            return;
        };
        let i = side.index();
        let ppp = ui.ctx().pixels_per_point();
        let area = super::stage::image_area(rect);
        let zoomed = self.ui.compare.panes[i].zoom.on;
        // Where the 1:1 pixels come from: the file of a JPEG, TIFF or PNG
        // without an edit, else the photo's 1:1 preview of its edit.
        let source = if !zoomed {
            Err(None)
        } else if !self.is_available(&photo.path) {
            // shortcut: an offline photo doesn't zoom here, even with a 1:1
            // preview stored; reuse the Loupe's `loupe_stored` lookup if asked.
            Err(Some("Offline: zooming in needs the original".to_owned()))
        } else if !self.develops(&photo) {
            Ok(None)
        } else {
            let stamp = self.edit_stamp(ui.ctx(), photo.id);
            let compare = &mut self.ui.compare;
            compare.wants.push((photo.id, stamp));
            let found = compare
                .one_to_one
                .get(&photo.id)
                .filter(|found| found.stamp == stamp && found.path == photo.path);
            match found {
                Some(found) if found.stored => Ok(Some(found.identity.clone())),
                Some(found)
                    if !(compare.building
                        && compare.asked.contains(&(
                            photo.id,
                            photo.path.clone(),
                            found.identity.clone(),
                        ))) =>
                {
                    // Failed or stopped: the top bar said why.
                    Err(Some("No 1:1 preview: zoom in again to build it".to_owned()))
                }
                Some(_) => Err(Some("Building the 1:1 preview…".to_owned())),
                None => {
                    // Not looked up at this edit yet: the editor does that on
                    // the next frame, which may have no input to come.
                    ui.ctx().request_repaint();
                    Err(Some("Building the 1:1 preview…".to_owned()))
                }
            }
        };
        let pane = &mut self.ui.compare.panes[i];
        if source.is_err() && pane.regions.holds() {
            pane.regions.release();
        }
        // A region come in since the last frame, which a wake drew this one
        // for, is shown now.
        pane.regions.poll();
        let full = match &source {
            Ok(stored) if pane.regions.reads(photo.id, stored.as_deref()) => pane.regions.full,
            _ => None,
        };
        let drag = std::mem::take(&mut pane.drag);
        let at = full.map(|full| zoomed_rect(area, full, ppp, &mut pane.zoom, drag));
        let note = match &source {
            Ok(stored) => {
                let level = pane.zoom.level;
                // The image pixels that fill the view at this level.
                let size =
                    [area.width(), area.height()].map(|side| (side * ppp / level).ceil() as u32);
                pane.regions.request(
                    photo.id,
                    &photo.path,
                    stored.as_deref(),
                    pane.zoom.pan,
                    size,
                    level,
                );
                match &pane.regions.error {
                    Some(e) => Some(format!("Zoom unavailable: {e}")),
                    None if pane.regions.pending() || at.is_none() => Some("Loading…".to_owned()),
                    None => None,
                }
            }
            Err(note) => note.clone(),
        };
        let active = self.ui.compare.active == side;
        // Compare's own note stands in for the stage's, not beside it.
        let shown = self.stage_photo(
            ui,
            rect,
            &photo,
            Some(side.name()),
            active,
            super::PreviewSlot::Compare,
            super::ScreenSlot::Compare,
            at,
            note.is_none(),
        );
        let lib_ui = &mut *self.ui;
        let pane = &mut lib_ui.compare.panes[i];
        // A click places itself on the photo at Fit.
        if at.is_none() {
            pane.shown = shown;
        }
        lib_ui.gpu.prune_compare_zoom(i, &pane.regions);
        if source.is_ok()
            && let Some(at) = at
            && let Some((region, part)) = &mut pane.regions.region
            && let Some(texture) = lib_ui.gpu.compare_zoom_texture(i, ui.ctx(), region)
        {
            paint_region(&ui.painter().with_clip_rect(area), texture, at, *part);
        }
        if let Some(note) = note {
            ui.painter().with_clip_rect(area).text(
                area.left_bottom() + Vec2::new(12., -10.),
                egui::Align2::LEFT_BOTTOM,
                note,
                egui::FontId::proportional(text::SMALL),
                theme::palette(ui.ctx()).tone(Tone::LABEL),
            );
        }
        // Panning starts on the photo, not on its caption below.
        let pannable = at
            .is_some_and(|at| at.width() > area.width() + 0.5 || at.height() > area.height() + 0.5);
        let dragged = ui
            .ctx()
            .is_being_dragged(egui::Id::new(("library-compare", side.name())))
            && ui
                .ctx()
                .input(|i| i.pointer.press_origin())
                .is_some_and(|pos| area.contains(pos));
        let over_photo = at.is_some_and(|at| ui.rect_contains_pointer(at.intersect(area)));
        if pannable && (dragged || over_photo) {
            ui.ctx().set_cursor_icon(if dragged {
                egui::CursorIcon::Grabbing
            } else {
                egui::CursorIcon::Grab
            });
        }
    }
}

/// Lightroom's Link Focus padlock: closed while zooming and panning one photo
/// does the same to the other, open while each zooms alone.
fn focus_lock(ui: &mut egui::Ui, linked: bool) -> egui::Response {
    let (icon, label, hint) = if linked {
        (
            Icon::FocusLinked,
            "Focus linked",
            "Unlink focus: zoom each photo alone",
        )
    } else {
        (
            Icon::FocusUnlinked,
            "Focus unlinked",
            "Link focus: zoom both photos together",
        )
    };
    // As tall as the `.small()` text buttons beside it: one line of their text.
    let height = ui
        .painter()
        .layout_no_wrap(
            String::new(),
            egui::FontId::proportional(text::SMALL),
            egui::Color32::PLACEHOLDER,
        )
        .size()
        .y;
    let response = ui.add_sized(
        [22., height],
        egui::Button::new(egui::RichText::new("").size(text::SMALL))
            .small()
            .selected(linked),
    );
    let ink = if linked {
        ui.visuals().selection.stroke.color
    } else {
        ui.style().interact(&response).fg_stroke.color
    };
    icons::paint_at(ui.painter(), icon, response.rect.center(), height, ink);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    response.on_hover_text(hint)
}

impl<C: std::ops::Deref<Target = super::LibraryCore>, U: std::ops::Deref<Target = super::LibraryUi>>
    super::LibraryHost<C, U>
{
    /// Compare's select and candidate, and which is active, for the keyboard
    /// shortcut pins.
    // The pins don't run on Windows (`shell::workspace`).
    #[cfg(all(test, not(target_os = "windows")))]
    pub(in crate::app) fn compared(&self) -> (Option<PhotoId>, Option<PhotoId>, &'static str) {
        (
            self.ui.compare.select,
            self.ui.compare.candidate,
            self.ui.compare.active.name(),
        )
    }
}
