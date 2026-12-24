//! Lightroom's Compare (C): the select and a candidate side by side, to keep
//! the better of two. Left and Right move the candidate along the photos
//! shown, Up makes it the select, Down swaps the two. A click makes a photo
//! active: rating, flag and label keys go to it, and the panels show it.
//! Both are shown at the size of their half, with their edits (see `stage`).
//!
//! The magnifier (`view::magnifier`) works here at any zoom: its lens shows
//! a photo's 1:1 pixels, read as the zoomed view reads them, from the file of
//! a JPEG, TIFF or PNG without an edit, else from the 1:1 preview of its edit,
//! which is built for both photos while the magnifier is on. While a RAW's
//! is still being built, the lens shows the camera's embedded preview in its
//! place, through the edit's crop and turn, with a camera mark in its heel
//! (`view::magnifier::CameraMark`); its level then counts the preview's own
//! pixels, as it is often much smaller than the photo. Until the screen
//! preview of the edit comes in, the stage draws the camera's own thumbnail,
//! which the edit hasn't cropped or turned; over it, the lens reads the
//! camera's preview upright and whole, as it is drawn, even with a 1:1
//! preview stored. With focus
//! linked, the lens over one photo is shown over the same point of the other
//! too. Parked, there is one loupe, which moves anywhere over the two
//! photos as in a view of one: with Stay in Place alone it shows the photo
//! under its glass; with Track Pointer or Track Eyes, the photo the pointer
//! is on, and with the pointer on neither, the one it was last on, or the
//! active photo since that last changed.
//! How a photo's 1:1 preview is found (`Editor::look_up_one_to_one`) is
//! shared with the magnifier over Survey, the grid and the filmstrip, which
//! looks it up but never builds it (`library::hover_lens`).
use super::Action;
use super::grid::filter_caption;
use super::hover_lens::Drawn;
use super::loupe::{paint_region, zoomed_rect};
use super::stage::MARGIN;
use super::zoom::{Regions, Source, Turn};
use crate::app::ui::design::{Tone, space, text};
use crate::app::ui::icons::{self, Icon};
use crate::app::ui::theme;
use crate::app::view::navigator::{Zoom, scroll_pan};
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
    /// Its photo's pixels in view, and under the magnifier, read at 1:1. Its
    /// full decode is held while it is zoomed in or the magnifier is on.
    pub regions: Regions,
    /// Where the photo was drawn last frame at Fit, to place a click on it.
    shown: Option<Rect>,
    /// Dragged or scrolled this frame, in points, to pan by before it is drawn.
    drag: Vec2,
    /// The photo last drawn here zoomed in, and its size at 1:1, in pixels:
    /// none while it is at Fit or its pixels are still to come.
    zoomed: Option<(PhotoId, [u32; 2])>,
    /// What the magnifier reads this frame, and where.
    pub lens: Option<LensSource>,
    /// The view's zoom, in screen pixels per image pixel, as the magnifier
    /// last measured it, once the photo's 1:1 size is known.
    scale: Option<f32>,
    /// Where its photo was last seen by the magnifier, which the parked
    /// loupe's room keeps while the next photo here loads.
    seen: Option<Rect>,
}
impl Pane {
    fn new(wake: crate::app::shell::host::Wake) -> Self {
        Self {
            zoom: Zoom::default(),
            regions: Regions::new(wake),
            shown: None,
            drag: Vec2::ZERO,
            zoomed: None,
            lens: None,
            scale: None,
            seen: None,
        }
    }
}

/// A side's photo as the magnifier reads it this frame: where its 1:1 pixels
/// come from, where it is drawn and the texture drawn there, which the lens
/// magnifies until its region comes in.
pub(super) struct LensSource {
    id: PhotoId,
    path: std::path::PathBuf,
    source: Source,
    /// While the camera's preview stands in for a RAW's 1:1 preview being
    /// built: how the edit frames the photo, and the photo's size.
    stand_in: Option<StandIn>,
    /// Where the photo is drawn, at Fit or zoomed in.
    pub at: Rect,
    /// The part of the pane the photo is seen through.
    area: Rect,
    fitted: egui::TextureId,
}

impl LensSource {
    /// Where the whole of the image the lens reads lies: where the photo is
    /// drawn, or for the camera's preview, that widened by the edit's crop.
    fn frame(&self) -> Rect {
        self.stand_in
            .as_ref()
            .map_or(self.at, |s| s.framing.uncropped(self.at))
    }
    /// The part of that image the photo drawn shows, `[x, y, w, h]` in the
    /// pixels of an image `size` pixels across: all of it, or for the
    /// camera's preview, the edit's crop.
    fn shown(&self, size: [u32; 2]) -> [f32; 4] {
        let [w, h] = size.map(|v| v as f32);
        match &self.stand_in {
            Some(s) => {
                let [l, t, r, b] = s.framing.crop;
                [l * w, t * h, (r - l) * w, (b - t) * h]
            }
            None => [0., 0., w, h],
        }
    }
}

/// What Track Eyes over a side's lens places faces on, owned so that it
/// outlives the borrow of Compare's state: see [`super::people::Shows`].
enum LensShows {
    AsFound,
    Framed(Framing),
    Rendered(String),
}

impl LensSource {
    /// What Track Eyes places faces on: the edit's 1:1 render, a RAW's camera
    /// preview standing in for it, or the photo as its file holds it.
    fn shows(&self) -> LensShows {
        match (&self.source, &self.stand_in) {
            (_, Some(stand_in)) => LensShows::Framed(stand_in.framing),
            (Source::Stored(identity), None) => LensShows::Rendered(identity.clone()),
            _ => LensShows::AsFound,
        }
    }
}

/// A RAW's camera preview standing in for its 1:1 preview in the lens.
#[derive(Clone, Copy, Debug)]
struct StandIn {
    framing: Framing,
    /// The photo's size, when known, to tell a reduced preview.
    dimensions: Option<[u32; 2]>,
}

/// How a photo's edit frames it, as far as the camera's preview standing in
/// for its 1:1 preview follows: its turn and flips, and its crop.
/// Straightening, Upright, the Transform sliders and lens corrections are
/// not followed, so over an angled crop or a transformed photo the lens shows
/// a point near the one under the pointer, not that point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) struct Framing {
    pub turn: Turn,
    /// Left, top, right and bottom, as fractions of the turned photo
    /// (`Recipe::crop`).
    pub crop: [f32; 4],
}
impl Default for Framing {
    fn default() -> Self {
        Self {
            turn: Turn::default(),
            crop: [0., 0., 1., 1.],
        }
    }
}
impl Framing {
    pub(in crate::app) fn of(recipe: &crate::model::recipe::Recipe) -> Self {
        Self {
            turn: Turn {
                quarters: recipe.rotation % 4,
                flip_x: recipe.flip_x,
                flip_y: recipe.flip_y,
            },
            crop: recipe.crop,
        }
    }
    /// Where the whole turned photo lies when its crop is drawn at `shown`.
    pub(super) fn uncropped(&self, shown: Rect) -> Rect {
        let [l, t, r, b] = self.crop;
        let size = Vec2::new(
            shown.width() / (r - l).max(1e-3),
            shown.height() / (b - t).max(1e-3),
        );
        Rect::from_min_size(shown.min - Vec2::new(l * size.x, t * size.y), size)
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
    /// A Standard preview of that edit is kept in the preview cache, which
    /// the magnifier over the Library's small photos reads when no 1:1
    /// preview is.
    pub standard: bool,
    /// How that edit frames the photo, which the camera's preview follows
    /// while the 1:1 preview is built. None where that isn't known (a
    /// Lightroom edit's): the camera's preview doesn't stand in then.
    pub framing: Option<Framing>,
    /// The photo's size as the camera shows it, before its edit
    /// (`PhotoInfo::dimensions`), when known.
    pub dimensions: Option<[u32; 2]>,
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
    /// The side dragged or scrolled this frame, whose pan a linked side takes.
    dragged: Option<Side>,
    /// The magnifier was on as Compare was last drawn: both photos' 1:1
    /// pixels are read, as when zoomed in. Off once Compare is left, so that
    /// coming back with the magnifier on asks for them again, as turning it
    /// on does.
    magnifying: bool,
    /// The parked loupe tracking the pointer or an eye: the side it shows,
    /// the active side when it last looked, so that a newly active photo
    /// shows in it, and where it was last drawn, so that the pointer on it
    /// doesn't move it to the photo under it.
    parked: (Side, Side, Option<Rect>),
    /// Whether the parked loupe last waited for the photo under it, its
    /// glass empty but for a spinner.
    parked_waits: bool,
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
            magnifying: false,
            parked: (Side::Select, Side::Select, None),
            parked_waits: false,
        }
    }
    /// Whether the parked loupe last waited for the photo under it.
    #[cfg(test)]
    pub(super) fn parked_waits(&self) -> bool {
        self.parked_waits
    }
    /// The side the parked loupe last showed.
    #[cfg(test)]
    pub(super) fn parked_side_for_test(&self) -> &'static str {
        self.parked.0.name()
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
    /// The size, in points, that `side`'s photo is drawn at zoomed in; none
    /// while its pixels are still to come.
    fn zoomed_size(&self, side: Side, ppp: f32) -> Option<Vec2> {
        let pane = &self.panes[side.index()];
        let (_, size) = pane
            .zoomed
            .filter(|(id, _)| pane.zoom.on && self.id(side) == Some(*id))?;
        Some(Vec2::new(size[0] as f32, size[1] as f32) * pane.zoom.level / ppp)
    }
    /// How far `side`'s place reaches, as the size in points of the photo
    /// whose edges stop it: its own, `size`, or with focus linked the larger
    /// of the two on each axis. A smaller photo stays within its own edges as
    /// it is drawn, and the place they share is kept.
    fn reach(&self, side: Side, size: Vec2, ppp: f32) -> Vec2 {
        self.zoomed_size(side.other(), ppp)
            .filter(|_| !self.unlinked)
            .map_or(size, |other| size.max(other))
    }
    /// Pans by this frame's drag or scroll, before either photo is drawn in
    /// its `view` points in size, so both move together. The photo under the
    /// pointer follows it; along a side that photo fits its view, the other
    /// one does. A photo whose pixels are still to come isn't panned.
    fn pan_dragged(&mut self, view: Vec2, ppp: f32) {
        let Some(side) = self.dragged.take() else {
            return;
        };
        let drag = std::mem::take(&mut self.panes[side.index()].drag);
        let Some(size) = self.zoomed_size(side, ppp) else {
            return;
        };
        let reach = self.reach(side, size, ppp);
        let moved = [0, 1].map(|i| {
            if size[i] > view[i] {
                drag[i] * reach[i] / size[i]
            } else {
                drag[i]
            }
        });
        let zoom = &mut self.panes[side.index()].zoom;
        // A click can have left the place past the edge it is drawn at.
        zoom.pan_by([0.; 2], reach.into(), view.into());
        zoom.pan_by(moved, reach.into(), view.into());
        let pan = zoom.pan;
        let other = &mut self.panes[side.other().index()].zoom;
        if !self.unlinked && other.on {
            other.pan = pan;
        }
    }
    /// The padlock: linking focus brings the other side to the active one's.
    fn set_linked(&mut self, linked: bool) {
        self.unlinked = !linked;
        if linked {
            self.copy_zoom(self.active);
            self.retry_zoomed();
        }
    }
    /// The photos zoomed in, or both while the magnifier is on, have their
    /// 1:1 previews looked up again, and built should one not be there
    /// (failed, stopped or discarded).
    pub(super) fn retry_zoomed(&mut self) {
        let zoomed: Vec<PhotoId> = [Side::Select, Side::Candidate]
            .into_iter()
            .filter(|side| self.magnifying || self.panes[side.index()].zoom.on)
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
        self.compare.magnifying = false;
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
    /// Compare's two photos, under its toolbar, which the editor draws
    /// (`Editor::library_compare_toolbar`) as it holds the magnifier's
    /// controls. With the `magnifier` on, its lens is drawn over them.
    pub(super) fn compare(
        &mut self,
        ui: &mut egui::Ui,
        magnifier: Option<&mut crate::app::view::magnifier::Magnifier>,
        minimap: crate::app::view::minimap::Corner,
    ) -> Action {
        let palette = theme::palette(ui.ctx());
        if self.keep_compared_shown().is_none() {
            self.close_compare();
            return Action::None;
        }
        self.sync_compare_selection();
        // Turned on, both photos' 1:1 previews are asked for again, as
        // zooming in asks for them.
        let magnifying = magnifier.is_some();
        if magnifying != self.ui.compare.magnifying {
            self.ui.compare.magnifying = magnifying;
            if magnifying {
                self.ui.compare.retry_zoomed();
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
        // Both sides take their clicks, drags and scrolls before either is
        // drawn, so a linked side follows in the same frame.
        let lens_follows = magnifier.as_ref().is_some_and(|m| m.follows());
        for (side, rect) in panes {
            if self.compare_input(ui, side, rect, lens_follows) {
                return Action::None;
            }
        }
        let view = super::stage::image_area(panes[0].1).size();
        let ppp = ui.ctx().pixels_per_point();
        self.ui.compare.pan_dragged(view, ppp);
        self.begin_preview_slot(super::PreviewSlot::Compare);
        self.begin_screen_slot(super::ScreenSlot::Compare);
        for (side, rect) in panes {
            self.compare_pane(ui, side, rect);
        }
        if let Some(magnifier) = magnifier {
            self.compare_lenses(ui, magnifier, panes.map(|(_, rect)| rect), minimap);
        }
        self.commit_preview_slot(super::PreviewSlot::Compare, 0);
        self.commit_screen_slot(super::ScreenSlot::Compare);
        Action::None
    }
    /// The toolbar's left part: the view buttons, the select's and
    /// candidate's commands, and the focus they share. The magnifier's
    /// controls follow it, and then [`Self::compare_toolbar_end`].
    pub(in crate::app) fn compare_toolbar_start(&mut self, ui: &mut egui::Ui) {
        let button = |ui: &mut egui::Ui, text: &str, hover: &str, enabled: bool| {
            ui.add_enabled(
                enabled,
                egui::Button::new(egui::RichText::new(text).size(text::SMALL)).small(),
            )
            .on_hover_text(hover)
            .clicked()
        };
        {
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
        }
    }
    /// The toolbar's right part, laid out right to left: Done, and the keys
    /// that change the candidate.
    pub(in crate::app) fn compare_toolbar_end(&mut self, ui: &mut egui::Ui) {
        let palette = theme::palette(ui.ctx());
        let done = ui
            .add(egui::Button::new(egui::RichText::new("Done").size(text::SMALL)).small())
            .on_hover_text("Back to the grid (Esc)")
            .clicked();
        if done {
            self.close_compare();
        }
        ui.label(filter_caption(
            &palette,
            "Left / Right change the candidate",
        ));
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
        // The lens over Survey, the grid and the filmstrip looks it up again
        // too, to read it in place of the camera's preview.
        if self
            .ui
            .hover_lens
            .found_photo()
            .is_some_and(|found| found == id)
        {
            self.ui.hover_lens.forget_one_to_one();
        }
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
    /// clicked, or back to Fit, as Lightroom's Compare does; a drag or a
    /// two-finger scroll pans the zoomed photo; a double-click opens it in the
    /// Loupe, its first click's zoom undone. `lens_follows` says that the
    /// magnifier is on and its lens follows the pointer. Returns whether the
    /// Loupe opened.
    fn compare_input(
        &mut self,
        ui: &mut egui::Ui,
        side: Side,
        rect: Rect,
        lens_follows: bool,
    ) -> bool {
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
        // The lens shows over the photo alone, once its 1:1 size is known.
        let under_lens = lens_follows
            && pane.scale.is_some()
            && pane.lens.as_ref().is_some_and(|lens| {
                let seen = lens.at.intersect(lens.area);
                response.hover_pos().is_some_and(|pos| seen.contains(pos))
            });
        let scrolled = scroll_pan(ui, &response, under_lens);
        if scrolled != Vec2::ZERO && pane.zoom.on && on_area(response.hover_pos()) {
            pane.drag += scrolled;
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
        self.ui.compare.panes[side.index()].lens = None;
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
        let magnifying = self.ui.compare.magnifying;
        // What turns the 1:1 pixels on, for the notes on them.
        let (verb, again) = if zoomed {
            ("zooming in", "zoom in again")
        } else {
            ("magnifying", "show the magnifier again")
        };
        // Where the 1:1 pixels come from: the file of a JPEG, TIFF or PNG
        // without an edit, else the photo's 1:1 preview of its edit. While a
        // RAW's is built, the lens reads the camera's preview.
        let mut stand_in = None;
        // A RAW's size as the camera shows it, once its 1:1 preview is
        // looked up, for the camera mark.
        let mut dimensions = None;
        let source = if !zoomed && !magnifying {
            Err(None)
        } else if !self.is_available(&photo.path) {
            // shortcut: an offline photo doesn't zoom here, even with a 1:1
            // preview stored; reuse the Loupe's `loupe_stored` lookup if asked.
            Err(Some(format!("Offline: {verb} needs the original")))
        } else if !self.develops(&photo) {
            Ok(Source::stored_or_file(None, photo.orientation))
        } else {
            let stamp = self.edit_stamp(ui.ctx(), photo.id);
            let compare = &mut self.ui.compare;
            compare.wants.push((photo.id, stamp));
            let found = compare
                .one_to_one
                .get(&photo.id)
                .filter(|found| found.stamp == stamp && found.path == photo.path);
            dimensions = found.and_then(|found| found.dimensions);
            match found {
                Some(found) if found.stored => Ok(Source::Stored(found.identity.clone())),
                Some(found)
                    if !(compare.building
                        && compare.asked.contains(&(
                            photo.id,
                            photo.path.clone(),
                            found.identity.clone(),
                        ))) =>
                {
                    // Failed or stopped: the top bar said why.
                    Err(Some(format!("No 1:1 preview: {again} to build it")))
                }
                Some(found) => {
                    if magnifying
                        && crate::storage::is_raw(&photo.path)
                        && let Some(framing) = found.framing
                    {
                        stand_in = Some(StandIn {
                            framing,
                            dimensions: found.dimensions,
                        });
                    }
                    Err(Some("Building the 1:1 preview…".to_owned()))
                }
                None => {
                    // Not looked up at this edit yet: the editor does that on
                    // the next frame, which may have no input to come.
                    ui.ctx().request_repaint();
                    Err(Some("Building the 1:1 preview…".to_owned()))
                }
            }
        };
        let pane = &mut self.ui.compare.panes[i];
        if source.is_err() && stand_in.is_none() && pane.regions.holds() {
            pane.regions.release();
        }
        if !magnifying {
            pane.regions.release_lens();
        }
        // A region come in since the last frame, which a wake drew this one
        // for, is shown now.
        pane.regions.poll();
        let full = match &source {
            Ok(source) if pane.regions.reads(photo.id, &photo.path, source) => pane.regions.full,
            _ => None,
        };
        // Drawn within its own edges. The place it shares with a larger photo
        // can lie past them, and stays there.
        let mut within = pane.zoom;
        let at = full
            .filter(|_| zoomed)
            .map(|full| zoomed_rect(area, full, ppp, &mut within, Vec2::ZERO));
        pane.zoomed = full.filter(|_| zoomed).map(|full| (photo.id, full));
        let note = match &source {
            // At Fit, the magnifier reads them, and its lens stands in from
            // the photo shown until they come.
            Ok(_) if !zoomed => None,
            Ok(source) => {
                let level = pane.zoom.level;
                // The image pixels that fill the view at this level.
                let size =
                    [area.width(), area.height()].map(|side| (side * ppp / level).ceil() as u32);
                pane.regions
                    .request(photo.id, &photo.path, source, within.pan, size, level);
                match &pane.regions.error {
                    Some(e) => Some(format!("Zoom unavailable: {e}")),
                    None if super::loupe::loading(&pane.regions) || at.is_none() => {
                        Some("Loading…".to_owned())
                    }
                    None => None,
                }
            }
            Err(note) => note.clone(),
        };
        let active = self.ui.compare.active == side;
        // Compare's own note stands in for the stage's, not beside it, and
        // zoomed in it alone says whether pixels are still to come.
        let shown = self.stage_photo(
            ui,
            rect,
            &photo,
            Some(side.name()),
            active,
            super::PreviewSlot::Compare,
            super::ScreenSlot::Compare,
            at,
            note.is_none() && at.is_none(),
        );
        let lib_ui = &mut *self.ui;
        let pane = &mut lib_ui.compare.panes[i];
        // A click places itself on the photo at Fit.
        if at.is_none() {
            pane.shown = shown.map(|(at, _, _)| at);
        }
        let read = match (&source, stand_in) {
            (Ok(source), _) => Some((source.clone(), None)),
            (Err(_), Some(s)) => Some((Source::Embedded(s.framing.turn), Some(s))),
            (Err(_), None) => None,
        };
        // Until the screen preview of its edit comes in, the stage draws a
        // developed photo as its file holds it: for a RAW, the camera's own
        // thumbnail, which the edit hasn't cropped or turned. Over it, a
        // RAW's lens reads the camera's preview as it is drawn, upright and
        // whole, and a JPEG, TIFF or PNG with an edit gets none. Not while
        // the zoomed view reads the 1:1 pixels, as the two read one source.
        let over_file = matches!(shown, Some((_, _, Drawn::File)))
            && (!zoomed || source.is_err())
            && !matches!(source, Ok(Source::File | Source::Oriented(_)));
        let read = match read {
            Some(_) if over_file && photo.orientation.is_some() => {
                Some((Source::stored_or_file(None, photo.orientation), None))
            }
            Some(_) if over_file && !crate::storage::is_raw(&photo.path) => None,
            Some(_) if over_file => {
                let s = StandIn {
                    framing: Framing::default(),
                    dimensions,
                };
                Some((Source::Embedded(s.framing.turn), Some(s)))
            }
            read => read,
        };
        pane.lens = read
            .zip(shown)
            .map(|((source, stand_in), (at, fitted, _))| LensSource {
                id: photo.id,
                path: photo.path.clone(),
                source,
                stand_in,
                at,
                area,
                fitted,
            });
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
        let pannable = at.is_some_and(|at| {
            let reach = lib_ui.compare.reach(side, at.size(), ppp);
            reach.x > area.width() + 0.5 || reach.y > area.height() + 0.5
        });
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
    /// The magnifier over the photos, once both are drawn in `panes`: under
    /// the pointer over one photo, and with focus linked over the same point
    /// of the other; or one loupe parked anywhere over the two
    /// ([`Self::compare_parked_side`]). Each lens reads its photo's 1:1
    /// pixels in its own lane, and until they come magnifies the photo as
    /// shown.
    fn compare_lenses(
        &mut self,
        ui: &egui::Ui,
        magnifier: &mut crate::app::view::magnifier::Magnifier,
        panes: [Rect; 2],
        minimap: crate::app::view::minimap::Corner,
    ) {
        use crate::app::view::magnifier::{
            CameraMark, Eyes, Placed, hide_cue, paint_lens_with, view_scale,
        };
        let ctx = ui.ctx();
        let ppp = ctx.pixels_per_point();
        // Parked over the photos as they are seen, rather than the panes,
        // which are taller than a landscape photo at Fit, so that its home
        // is over a photo. A side whose photo is loading keeps the last
        // one's place there, or until it has had one, its pane's: the loupe
        // doesn't move as the photos come in.
        let compare = &mut self.ui.compare;
        for (side, pane) in [Side::Select, Side::Candidate].into_iter().zip(&panes) {
            let has_photo = compare.id(side).is_some();
            let p = &mut compare.panes[side.index()];
            p.seen = match &p.lens {
                Some(l) => Some(l.at.intersect(l.area)),
                None if has_photo => p
                    .seen
                    .map(|seen| seen.intersect(*pane))
                    .filter(|seen| seen.is_positive())
                    .or(Some(*pane)),
                None => None,
            };
        }
        let seen = compare
            .panes
            .iter()
            .filter_map(|p| p.seen)
            .reduce(Rect::union);
        let room = seen.unwrap_or(panes[0].union(panes[1]));
        let parked = (!magnifier.follows())
            .then(|| self.compare_parked_side(ui, magnifier, panes, room, minimap));
        // What Track Eyes shows there, looked up before Compare's state is
        // held.
        let eyes = parked
            .and_then(|side| self.ui.compare.panes[side.index()].lens.as_ref())
            .map(|l| (l.id, l.at, l.shows()))
            .map(|(id, at, shows)| {
                let shows = match &shows {
                    LensShows::Framed(framing) => super::people::Shows::Framed(*framing),
                    LensShows::Rendered(identity) => super::people::Shows::Rendered(identity),
                    LensShows::AsFound => super::people::Shows::AsFound,
                };
                self.library_magnifier_eyes(magnifier.tracks_eyes(), id, at, shows)
            })
            .unwrap_or_default();
        let people = self.finds_people();
        let lib_ui = &mut *self.ui;
        let compare = &mut lib_ui.compare;
        let linked = !compare.unlinked;
        // Each side that can be magnified, with its photo's 1:1 size. Until
        // that is known, a pixel of it is read to learn it.
        let mut ready: [Option<[u32; 2]>; 2] = [None, None];
        // Those whose size can't be read, which have nothing to wait for.
        let mut unreadable = [false; 2];
        for ((pane, ready), unreadable) in compare
            .panes
            .iter_mut()
            .zip(&mut ready)
            .zip(&mut unreadable)
        {
            pane.regions.poll();
            let Some(lens) = &pane.lens else {
                pane.scale = None;
                continue;
            };
            match pane
                .regions
                .full
                .filter(|_| pane.regions.reads(lens.id, &lens.path, &lens.source))
            {
                Some(full) => {
                    pane.scale = Some(view_scale(lens.frame(), full, ppp));
                    *ready = Some(full);
                }
                None if pane
                    .regions
                    .lens_unreadable(lens.id, &lens.path, &lens.source) =>
                {
                    pane.scale = None;
                    *unreadable = true;
                }
                None => {
                    pane.scale = None;
                    let (id, path) = (lens.id, lens.path.clone());
                    let source = lens.source.clone();
                    pane.regions
                        .request_lens(id, &path, &source, [0.5, 0.5], [1, 1], usize::MAX);
                }
            }
        }
        let mut placed: [Option<Placed>; 2] = [None, None];
        if let Some(side) = parked {
            let pane = &compare.panes[side.index()];
            // With no photo to show, it names the level the toolbar does.
            if let Some(scale) = compare.panes.iter().find_map(|p| p.scale) {
                magnifier.over_scale(scale);
            }
            let waits = match (&pane.lens, pane.scale) {
                (Some(_), Some(_)) => eyes == Eyes::Placing,
                (Some(_), None) => !unreadable[side.index()],
                (None, _) => false,
            };
            compare.parked_waits = waits;
            let drawn = match (&pane.lens, pane.scale) {
                // Until its faces are placed through its edit, the loupe
                // waits as while the photo loads.
                (Some(_), Some(_)) if eyes == Eyes::Placing => magnifier
                    .wait(ui, room, minimap, people)
                    .map(|p| p.bounds()),
                (Some(lens), Some(scale)) => {
                    let area = lens.area;
                    let hover = ctx
                        .pointer_hover_pos()
                        .filter(|p| area.contains(*p) && ui.rect_contains_pointer(area));
                    placed[side.index()] =
                        magnifier.place(ui, hover, lens.at, room, scale, minimap, &eyes);
                    placed[side.index()].as_ref().map(Placed::bounds)
                }
                // Until the photo's size is read, the loupe stays where it
                // was, and only its glass waits.
                (Some(_), None) if waits => magnifier
                    .wait(ui, room, minimap, people)
                    .map(|p| p.bounds()),
                (Some(_), None) | (None, _) => magnifier
                    .empty(ui, room, minimap, people)
                    .map(|p| p.bounds()),
            };
            compare.parked.0 = side;
            compare.parked.2 = drawn;
        } else {
            compare.parked_waits = false;
            compare.parked.2 = None;
            // A drag that pans hides the lens, as in the Loupe.
            let panning = [Side::Select, Side::Candidate]
                .iter()
                .any(|side| ctx.is_being_dragged(egui::Id::new(("library-compare", side.name()))));
            let hover = ctx.pointer_hover_pos();
            if panning {
                hide_cue(ctx);
            } else if let Some(pos) = hover {
                for side in [Side::Select, Side::Candidate] {
                    let i = side.index();
                    let pane = &compare.panes[i];
                    let (Some(lens), Some(scale)) = (&pane.lens, pane.scale) else {
                        continue;
                    };
                    if !lens.area.contains(pos) || !ui.rect_contains_pointer(lens.area) {
                        continue;
                    }
                    let (at, area) = (lens.at, lens.area);
                    // Following the pointer, it tracks no eyes.
                    let none = Default::default();
                    placed[i] = magnifier.place(ui, hover, at, area, scale, minimap, &none);
                    // The other photo's lens, at the same point of it.
                    let other = &compare.panes[side.other().index()];
                    if linked
                        && let Some(shown) = &placed[i]
                        && let Some(to) = other.lens.as_ref().filter(|_| other.scale.is_some())
                    {
                        placed[side.other().index()] = shown.mirrored(at, to.at, to.area);
                    }
                    break;
                }
            }
        }
        for (i, (placed, full)) in placed.iter().zip(ready).enumerate() {
            let pane = &mut compare.panes[i];
            let (Some(placed), Some(full), Some(source), Some(scale)) =
                (placed, full, &pane.lens, pane.scale)
            else {
                continue;
            };
            let level = magnifier.level_of(placed, scale);
            let Some(lens) = placed.lens(source.frame(), full, level, ppp) else {
                continue;
            };
            let [x, y, w, h] = lens.region(full);
            let centre = [
                (x as f32 + w as f32 / 2.) / full[0] as f32,
                (y as f32 + h as f32 / 2.) / full[1] as f32,
            ];
            let (id, path, fitted) = (source.id, source.path.clone(), source.fitted);
            let read = source.source.clone();
            let shown = source.shown(full);
            let mark = source.stand_in.map(|s| {
                CameraMark::new(egui::Id::new(("magnifier-camera", i)), full, s.dimensions)
            });
            let largest = ui.ctx().input(|i| i.max_texture_side);
            pane.regions
                .request_lens(id, &path, &read, centre, [w, h], largest);
            lib_ui.gpu.prune_compare_zoom(i, &pane.regions);
            let [fw, fh] = full.map(|v| v as f32);
            let reads = pane.regions.reads(id, &path, &read);
            let sharp =
                pane.regions
                    .lens
                    .as_mut()
                    .filter(|_| reads)
                    .and_then(|(buf, [rx, ry, rw, rh])| {
                        let t = lib_ui.gpu.compare_lens_texture(i, ctx, buf)?;
                        Some((t.id(), [*rx * fw, *ry * fh, *rw * fw, *rh * fh]))
                    });
            paint_lens_with(ui, &lens, sharp, Some((fitted, shown)), full, mark.as_ref());
        }
    }
    /// The side whose photo the parked loupe shows, in the two `panes`,
    /// over which it moves in `room`. With Stay in Place alone, the one
    /// whose half its glass is in, the gap between them split down the
    /// middle. With Track Pointer or Track Eyes, the one whose photo the
    /// pointer is on, unless it is on the loupe; with the pointer on neither,
    /// the one it was last on, or the active photo since that last changed.
    fn compare_parked_side(
        &mut self,
        ui: &egui::Ui,
        magnifier: &crate::app::view::magnifier::Magnifier,
        panes: [Rect; 2],
        room: Rect,
        minimap: crate::app::view::minimap::Corner,
    ) -> Side {
        if magnifier.shows_under_glass() {
            let centre = magnifier.parked_centre(room, minimap);
            let middle = (panes[0].right() + panes[1].left()) / 2.;
            return if centre.x < middle {
                Side::Select
            } else {
                Side::Candidate
            };
        }
        let compare = &mut self.ui.compare;
        // A pane with no photo, as with nothing else to compare, has nothing
        // to track: the loupe keeps showing the photo it showed.
        let shown = [compare.select.is_some(), compare.candidate.is_some()];
        // The pointer is on a photo where it was last seen, or for one that is
        // loading, the last one's place: on its pane's margin, it is on
        // neither photo, as in Develop.
        let seen = [compare.panes[0].seen, compare.panes[1].seen];
        let (kept, active, loupe) = &mut compare.parked;
        if *active != compare.active {
            *active = compare.active;
            *kept = compare.active;
        }
        let pointer = ui
            .ctx()
            .pointer_hover_pos()
            .filter(|p| !loupe.is_some_and(|l| l.contains(*p)));
        if let Some(side) = pointer.and_then(|p| {
            [Side::Select, Side::Candidate].into_iter().find(|side| {
                let i = side.index();
                shown[i]
                    && seen[i].is_some_and(|seen| seen.contains(p))
                    && ui.rect_contains_pointer(panes[i])
            })
        }) {
            *kept = side;
        }
        if !shown[kept.index()] && shown[kept.other().index()] {
            *kept = kept.other();
        }
        *kept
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
    /// The zoom, in screen pixels per image pixel, as the magnifier measures
    /// it, of the photo the parked loupe shows, or with no loupe parked, of
    /// the active photo; else the other's. The toolbar names its level by it,
    /// and its menu chooses one at it. None until either photo's 1:1 size is
    /// known.
    pub(in crate::app) fn compare_magnifier_view(&self) -> Option<f32> {
        let compare = &self.ui.compare;
        let side = match compare.parked {
            (shown, _, Some(_)) => shown,
            _ => compare.active,
        };
        compare.panes[side.index()]
            .scale
            .or(compare.panes[side.other().index()].scale)
    }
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
