//! The magnifier (`view::magnifier`) over the photos the Library shows
//! small: Survey's photos, the grid's thumbnails and the filmstrip's, in the
//! Library and in Develop. There is one loupe. While it follows the pointer,
//! its glass rides beside the pointer over the photo under it. The glass
//! sits on the side of the pointer the window has room on, and is kept
//! inside the window, so over the filmstrip at the window's bottom edge it
//! sits above the pointer. It moves over the photos as over prints on a
//! table: past a photo's edge its glass shows the table and the photos beside
//! it, their previews enlarged as much as the photo's pixels are, so a photo
//! slides into the glass as the pointer nears it. Between the photos, and
//! over one it has nothing of to show, it stays beside the pointer over the
//! table while the pointer is in one of those views, rather than vanishing
//! and coming back on the next photo. In Survey the wheel over the lens sets its level;
//! over the grid and the filmstrip the wheel scrolls them, and the toolbar
//! sets the level.
//!
//! Parked, it parks in the grid or Survey as in a view of one photo, and is
//! moved, resized and stepped by the wheel there as ever; the grid doesn't
//! scroll by the wheel over it. The views note every photo they draw, and
//! the loupe shows one of them ([`super::LibraryHost::hover_lens_parked_in`]):
//! with Stay in Place alone, the photo under its own glass, as Aperture's
//! did; with Track Pointer, the photo the pointer is on at the point it is
//! on, and with Track Eyes its eye. With the pointer on none, it shows the
//! last one it was on, or the active photo since that last changed, so the
//! arrow keys step it through the photos. While it is parked in the view of
//! one photo beside the strip (Develop, the Loupe), the photo under the
//! pointer in the strip shows in that loupe instead
//! ([`super::LibraryHost::hover_lens_parked`]), at the point the pointer is
//! on or with Track Eyes its main subject's eye, and no other lens opens; so
//! it does beside the grid and Survey. Beside Compare, whose parked loupe
//! shows one of the two photos compared, the strip then shows none.
//!
//! It shows the photo's 1:1 pixels as Compare's lens does, read by the same
//! region reader ([`Regions`]): the file of a JPEG, TIFF or PNG without an
//! edit, else the 1:1 preview of its edit when one is stored. Unlike
//! Compare, it never builds one: as in Lightroom, these views never render
//! a 1:1 preview, and a pointer passing over the grid would queue a build of
//! every photo it crossed. Without a stored 1:1 preview, it reads the
//! Standard preview of the edit when one is stored, as one is for a photo
//! Develop leaves edited (`Editor::refresh_left_previews`): smaller than the
//! photo, but the edit the thumbnail shows, where the camera's picture of a
//! photo brightened by stops would be far darker. Without either, a RAW's
//! lens shows the camera's largest embedded preview through the edit's crop
//! and turn, marked as the camera's ([`CameraMark`]), and measured in its
//! own pixels. A JPEG, TIFF or PNG with an edit shows its own file so, at
//! its full size, marked as not the edit, rather than its thumbnail
//! enlarged, which shows nothing worth magnifying. Over the
//! filmstrip's thumbnail of the photo open in Develop, though, the lens that
//! follows the pointer is Develop's, which renders the edit as it stands
//! (`Editor::filmstrip_magnifier_ui`): no preview is stored of an edit
//! under way.
//!
//! All of that maps the pixels read onto the edit's thumbnail. Until that
//! comes in, the views draw the photo as its file holds it ([`Drawn::File`]):
//! for a RAW the camera's own thumbnail, which the edit hasn't cropped or
//! turned. Over it, a developed photo's lens reads the camera's preview, or
//! a JPEG, TIFF or PNG's own file, upright, whatever is stored, with the
//! thumbnail drawn as its frame, and marks it as not the edit.
//!
//! Memory: the three views share one reader, as the pointer is over one
//! photo at a time, so the Library holds at most one photo's pixels for
//! them, decoded off the UI thread: the last photo the lens was over, kept
//! while the magnifier is on so the pointer can cross the gaps between
//! thumbnails without decoding it again, and let go when it is turned off.
//! (The Loupe has a reader of its own, and Compare one per photo.)
//!
//! What was read for another photo, another source (another edit's 1:1
//! preview, or the camera's preview turned another way) or an older edit is
//! never shown: the reader starts again when the photo or source asked for
//! changes, and drops what was on its way. So it does when the edit's
//! thumbnail replaces the camera's and the source changes with it. When it
//! doesn't (an edit that crops but doesn't turn), the pixels read are the
//! same, and each region read is placed by where it lies in them.
use super::compare::{Framing, OneToOne};
use super::people::Shows;
use super::zoom::{Regions, Source};
use crate::app::view::magnifier::{
    CameraMark, Eyes, Magnifier, Placed, Table, WheelArea, paint_lens_on_table, paint_lens_with,
    view_scale,
};
use crate::app::view::minimap::Corner;
use crate::catalog::{Photo, PhotoId};
use eframe::egui::{self, Rect, Vec2};
use std::path::PathBuf;

/// The lens over the photos Survey, the grid and the filmstrip show.
pub(super) struct HoverLens {
    /// The pixels under the lens, read at 1:1 from one photo at a time.
    pub(super) regions: Regions,
    /// The photo under the pointer, as the view that drew it noted it.
    target: Option<Target>,
    /// The photo the pointer was over when the lens was last drawn, whether
    /// or not it could be magnified.
    hovered: Option<PhotoId>,
    /// What the editor last found of a photo's 1:1 preview, the photo's
    /// edit stamp and file it was found at.
    found: Option<(PhotoId, OneToOne)>,
    /// The photo under the pointer whose 1:1 preview is to be looked up, at
    /// its edit stamp, as it was last drawn.
    wants: Option<(PhotoId, u64)>,
    /// The lens as it was last drawn.
    pub(super) shown: Option<Shown>,
    /// The zoom the lens was last drawn at; see [`Shown::scale`].
    pub(super) scale: Option<f32>,
    /// Where the loupe parked in the grid or Survey was last drawn, and in
    /// which pass, and where it reads the wheel: the grid's own wheel
    /// scrolling stays off there, so the wheel steps the loupe's level alone.
    loupe: Option<(u64, Rect, WheelArea)>,
    /// The point on the screen the parked loupe last showed.
    #[cfg(test)]
    pub(super) aimed: Option<egui::Pos2>,
    /// The part of the grid or Survey in view this pass, which the parked
    /// loupe parks in, as the view noted it.
    room: Option<(u64, Rect)>,
    /// Every photo the grid or Survey drew this pass while the loupe is
    /// parked, which it picks the one it shows from.
    cells: Vec<Target>,
    /// The photo the parked loupe in the grid or Survey shows with the
    /// pointer on none, with Track Pointer or Track Eyes: the last one the
    /// pointer was on, or the active one since it last changed.
    kept: Option<PhotoId>,
    /// The active photo when the parked loupe was last drawn, so that a
    /// photo made active shows in it.
    active: Option<PhotoId>,
    /// Whether the parked loupe in the grid or Survey last waited for the
    /// photo under it, its glass empty but for a spinner.
    waits: bool,
    /// The view of photos shown small that has the pointer this pass, and
    /// which view it is, as the view noted it: there the lens that follows
    /// the pointer stays out over the table, off the photos it can show.
    area: Option<(u64, Rect, Under)>,
    /// Whether the lens that follows the pointer was last drawn off the
    /// photos it can show, over the table.
    empty: bool,
    /// The grid, Survey and the filmstrip as drawn this pass, in the pass
    /// they were drawn: the table the lens moves over, which shows in its
    /// glass beside the photo it shows and between photos.
    table: Vec<(u64, Table)>,
    /// The zoom the lens that follows the pointer last showed a photo at, in
    /// glass points per screen point, which it shows the table at between
    /// photos.
    pub(super) zoom: Option<f32>,
    /// The pass in which the pointer is on a control over a photo that keeps
    /// it from the lens, as Survey's ×; see [`super::LibraryHost::withhold_hover_lens`].
    withheld: Option<u64>,
}

/// What a view drew for a photo: its edit's render, or the photo as its
/// file holds it until that comes in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Drawn {
    /// The edit's render, cropped and turned as the edit says.
    Edit,
    /// The photo as its file holds it: for a RAW, the camera's own
    /// thumbnail, upright and uncropped, whatever the edit says.
    File,
}

/// A photo under the pointer in one of the views, this pass.
#[derive(Clone)]
struct Target {
    pass: u64,
    id: PhotoId,
    path: PathBuf,
    /// Where the photo is drawn.
    at: Rect,
    /// The part of it in view, which the lens may sit over.
    view: Rect,
    /// The texture drawn there, which the lens magnifies until its pixels
    /// come in.
    fitted: egui::TextureId,
    /// What that texture shows.
    drawn: Drawn,
    /// The view that drew it.
    under: Under,
}

impl Target {
    /// Whether it is the filmstrip's thumbnail of `id`'s edit, of the shape
    /// `aspect` (width over height), give or take its pixels' rounding.
    fn shows_live(&self, (id, aspect): (PhotoId, f32)) -> bool {
        let drawn = self.at.width() / self.at.height().max(f32::MIN_POSITIVE);
        self.id == id
            && self.under == Under::Filmstrip
            && self.drawn == Drawn::Edit
            && (drawn / aspect - 1.).abs() < 0.02
    }
}

/// Which of the views showing photos small noted the photo under the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Under {
    /// The filmstrip, in the Library or in Develop: beside a view whose
    /// parked loupe shows the photo under the pointer here rather than
    /// another lens opening over it.
    Filmstrip,
    Grid,
    /// Survey, where the wheel over the lens sets its level rather than
    /// scrolling the view.
    Survey,
}

/// Where the 1:1 pixels of the photo under the pointer come from, once that
/// is known, and its size.
struct Read {
    photo: Photo,
    source: Source,
    /// For a RAW's camera preview, how the photo drawn frames it, and the
    /// photo's size as the camera shows it.
    stand_in: Option<(Framing, Option<[u32; 2]>)>,
    /// Where the whole of the image read lies: where the photo is drawn, or
    /// for the camera's preview, that widened by the edit's crop.
    frame: Rect,
    /// The size of the image read.
    full: [u32; 2],
}

impl Read {
    /// What Track Eyes over the lens places faces on: the edit's render, a
    /// RAW's camera preview standing in for it, or the photo as its file
    /// holds it.
    fn shows(&self) -> Shows<'_> {
        match (&self.source, &self.stand_in) {
            (_, Some((framing, _))) => Shows::Framed(*framing),
            (Source::Stored(identity) | Source::Standard(identity), None) => {
                Shows::Rendered(identity)
            }
            _ => Shows::AsFound,
        }
    }
}

/// How far the lookup of a photo's pixels has come.
enum Reading {
    /// The photo has no pixels the lens may show.
    None,
    /// Its 1:1 preview is being looked up, or its size read.
    Pending,
    Ready(Box<Read>),
}

/// The lens as it was last drawn. Only its photo is read outside the
/// tests, which read the rest.
pub(super) struct Shown {
    pub(super) id: PhotoId,
    /// Where the photo under it is drawn.
    #[cfg_attr(not(test), expect(dead_code))]
    pub(super) at: Rect,
    /// The photo's zoom, in screen pixels per pixel of the image read, as the
    /// magnifier's level counts it.
    pub(super) scale: f32,
    /// Whether it shows the camera's preview rather than the edit.
    #[cfg_attr(not(test), expect(dead_code))]
    pub(super) camera: bool,
}

impl HoverLens {
    pub(super) fn new(wake: crate::app::shell::host::Wake) -> Self {
        Self {
            regions: Regions::new(wake),
            target: None,
            hovered: None,
            found: None,
            wants: None,
            shown: None,
            scale: None,
            loupe: None,
            #[cfg(test)]
            aimed: None,
            room: None,
            cells: Vec::new(),
            kept: None,
            active: None,
            waits: false,
            area: None,
            empty: false,
            table: Vec::new(),
            zoom: None,
            withheld: None,
        }
    }
    /// Whether the lens that follows the pointer was last drawn with an
    /// empty glass, off the photos it can show.
    #[cfg(test)]
    pub(super) fn empty_glass(&self) -> bool {
        self.empty
    }
    /// Whether the loupe parked in the grid or Survey last waited for its
    /// photo.
    #[cfg(test)]
    pub(super) fn loupe_waits(&self) -> bool {
        self.waits
    }
    /// Where the loupe parked in the grid or Survey was last drawn: its
    /// glass and bezel.
    #[cfg(test)]
    pub(super) fn loupe(&self) -> Option<Rect> {
        self.loupe.map(|(_, r, _)| r)
    }
    /// Forgets the 1:1 preview found, which may be gone or out of date
    /// (discarded, cleared or rebuilt), and lets go of what was read from
    /// it: it is looked up and read again.
    pub(super) fn forget_one_to_one(&mut self) {
        self.found = None;
        if self.regions.holds() {
            self.regions.release();
        }
    }
    /// The photo whose 1:1 preview was last found.
    pub(super) fn found_photo(&self) -> Option<PhotoId> {
        self.found.as_ref().map(|(id, _)| *id)
    }
    /// The photo the pointer was over when the lens was last drawn.
    #[cfg(test)]
    pub(super) fn hovered(&self) -> Option<PhotoId> {
        self.hovered
    }
    /// What was found of `id`'s 1:1 preview.
    #[cfg(test)]
    pub(super) fn found_for_tests(&self, id: PhotoId) -> Option<OneToOne> {
        self.found
            .as_ref()
            .filter(|(found, _)| *found == id)
            .map(|(_, found)| found.clone())
    }
    /// Whether the lens was last drawn over `id`, or with an empty glass
    /// anywhere, as over its cell off the photo itself, so its view leaves
    /// out its hover tip, which would sit beside the lens.
    pub(super) fn over(&self, id: PhotoId) -> bool {
        self.empty || self.shown.as_ref().is_some_and(|s| s.id == id)
    }
}

impl<
    C: std::ops::DerefMut<Target = super::LibraryCore>,
    U: std::ops::DerefMut<Target = super::LibraryUi>,
> super::LibraryHost<C, U>
{
    /// Notes `photo`, drawn at `at` with `fitted`, which shows what `drawn`
    /// says, as the photo under the pointer in the view `under`, when the
    /// pointer is over the part of it in view and nothing is being dragged.
    /// Its view calls this while its own response to the photo is hovered,
    /// so a badge or button over the photo keeps the pointer.
    pub(super) fn hover_target(
        &mut self,
        ui: &egui::Ui,
        photo: &Photo,
        at: Rect,
        (fitted, drawn): (egui::TextureId, Drawn),
        under: Under,
    ) {
        let ctx = ui.ctx();
        let view = at.intersect(ui.clip_rect());
        let over = ctx.pointer_hover_pos().is_some_and(|p| view.contains(p));
        if !over || ctx.dragged_id().is_some() {
            return;
        }
        self.ui.hover_lens.target = Some(Target {
            pass: ctx.cumulative_pass_nr(),
            id: photo.id,
            path: photo.path.clone(),
            at,
            view,
            fitted,
            drawn,
            under,
        });
    }
    /// Notes `photo`, drawn at `at` with `fitted`, as one the view `under`
    /// (the grid or Survey) shows this pass, for the loupe parked over it to
    /// pick from. Its view calls this for every photo it draws while the
    /// loupe is parked.
    pub(super) fn note_photo(
        &mut self,
        ui: &egui::Ui,
        photo: &Photo,
        at: Rect,
        (fitted, drawn): (egui::TextureId, Drawn),
        under: Under,
    ) {
        let view = at.intersect(ui.clip_rect());
        if !view.is_positive() {
            return;
        }
        self.ui.hover_lens.cells.push(Target {
            pass: ui.ctx().cumulative_pass_nr(),
            id: photo.id,
            path: photo.path.clone(),
            at,
            view,
            fitted,
            drawn,
            under,
        });
    }
    /// Keeps the lens off the pointer this pass: it is on a control over a
    /// photo that keeps the pointer, as Survey's ×. The lens that follows
    /// the pointer stays away, as over the photo itself it would, and Track
    /// Pointer's parked loupe keeps showing where the pointer last was.
    pub(super) fn withhold_hover_lens(&mut self, ui: &egui::Ui) {
        self.ui.hover_lens.withheld = Some(ui.ctx().cumulative_pass_nr());
    }
    /// Notes `area`, the part of the grid, Survey or the filmstrip in view
    /// this pass, once the view has drawn it, as part of the table the lens
    /// moves over, and as where the lens that follows the pointer stays out
    /// between photos, when the pointer is there and nothing is being
    /// dragged.
    pub(super) fn note_lens_area(&mut self, ui: &egui::Ui, area: Rect, under: Under) {
        let ctx = ui.ctx();
        let pass = ctx.cumulative_pass_nr();
        self.ui
            .hover_lens
            .table
            .push((pass, Table::drawn(ui, area)));
        let area = area.intersect(ui.clip_rect());
        if ui.rect_contains_pointer(area) && ctx.dragged_id().is_none() {
            self.ui.hover_lens.area = Some((pass, area, under));
        }
    }
    /// Notes `room`, the part of the grid or Survey in view this pass, as
    /// where the loupe parks.
    pub(super) fn note_parked_room(&mut self, ui: &egui::Ui, room: Rect) {
        self.ui.hover_lens.room = Some((ui.ctx().cumulative_pass_nr(), room));
    }
    /// Whether the pointer is where the loupe parked in the grid or Survey,
    /// as it was last drawn, reads the wheel: there the wheel steps its
    /// level, and the grid leaves it be rather than scrolling under it.
    pub(super) fn parked_loupe_has_pointer(&self, ui: &egui::Ui) -> bool {
        let pass = ui.ctx().cumulative_pass_nr();
        let Some((drawn, _, wheel)) = self.ui.hover_lens.loupe else {
            return false;
        };
        drawn + 1 >= pass
            && ui
                .ctx()
                .pointer_hover_pos()
                .is_some_and(|p| wheel.contains(p))
    }
    /// Draws the lens over the photo noted under the pointer this pass, once
    /// the views that note one are drawn, while the `magnifier` is on; off,
    /// the photo's pixels are let go. Beside a view of one photo whose loupe
    /// is parked (`parked_beside`), the filmstrip's photo is left to that
    /// loupe ([`Self::hover_lens_parked`]): there is one loupe, which the
    /// filmstrip feeds rather than opening another over it. In the grid or
    /// Survey, the parked loupe is drawn here, clear of the `minimap`'s
    /// corner until it is first moved ([`Self::hover_lens_parked_in`]).
    ///
    /// `live` is the photo Develop holds, with its width over its height as
    /// its edit now frames it: over its thumbnail in the filmstrip, the lens
    /// that follows the pointer is Develop's, which renders the edit as it
    /// stands rather than reading a stored preview, which can't be stored of
    /// an edit under way, or the camera's ([`Self::hover_lens_live`]). So it
    /// is only over a thumbnail of the edit of that shape: one not yet
    /// redrawn after a crop or a turn would put the lens elsewhere on the
    /// photo than the pointer is on it.
    pub(in crate::app) fn hover_lens_ui(
        &mut self,
        ui: &egui::Ui,
        magnifier: Option<&mut Magnifier>,
        parked_beside: bool,
        minimap: Corner,
        live: Option<(PhotoId, f32)>,
    ) {
        let pass = ui.ctx().cumulative_pass_nr();
        let lens = &mut self.ui.hover_lens;
        let target = lens.target.take().filter(|t| t.pass == pass);
        let room = lens.room.take().filter(|(p, _)| *p == pass);
        let withheld = lens.withheld == Some(pass);
        let area = lens.area.take().filter(|(p, _, _)| *p == pass && !withheld);
        let mut table: Vec<Table> = std::mem::take(&mut lens.table)
            .into_iter()
            .filter(|(p, _)| *p == pass)
            .map(|(_, item)| item)
            .collect();
        lens.empty = false;
        let mut cells = std::mem::take(&mut lens.cells);
        cells.retain(|c| c.pass == pass);
        lens.hovered = target.as_ref().map(|t| t.id);
        lens.shown = None;
        let Some(magnifier) = magnifier else {
            lens.wants = None;
            lens.loupe = None;
            self.release_hover_lens();
            return;
        };
        // In the grid or Survey, with the loupe parked, there is one loupe,
        // parked in the view; the filmstrip's photo shows in it too.
        if let Some((_, room)) = room
            && !magnifier.follows()
        {
            lens.wants = None;
            let over = area.map(|(_, area, _)| area);
            self.hover_lens_parked_in(ui, magnifier, target, &cells, &table, over, room, minimap);
            let lib_ui = &mut *self.ui;
            lib_ui.gpu.prune_hover_lens(&lib_ui.hover_lens.regions);
            return;
        }
        lens.loupe = None;
        let parked = parked_beside && !magnifier.follows();
        // The Library's Loupe, drawn before this, may have asked for the
        // filmstrip's photo's 1:1 preview for its parked loupe.
        let lens = &mut self.ui.hover_lens;
        if !(parked && target.as_ref().is_some_and(|t| t.under == Under::Filmstrip)) {
            lens.wants = None;
        }
        let shown = match target {
            // Kept for the parked loupe, which in Develop draws after this.
            Some(target) if parked && target.under == Under::Filmstrip => {
                self.ui.hover_lens.target = Some(target);
                true
            }
            // Kept for Develop's lens, which draws after this.
            Some(target) if live.is_some_and(|live| target.shows_live(live)) => {
                self.ui.hover_lens.shown = Some(Shown {
                    id: target.id,
                    at: target.at,
                    scale: 0.,
                    camera: false,
                });
                self.ui.hover_lens.target = Some(target);
                self.ui.hover_lens.table = std::mem::take(&mut table)
                    .into_iter()
                    .map(|t| (pass, t))
                    .collect();
                true
            }
            Some(target) => self.hover_lens_over(ui, magnifier, target, &table),
            None => false,
        };
        // Between photos, or over one it has nothing of to show yet or at
        // all, the lens that follows the pointer stays out over the table, so
        // it doesn't vanish and come back from one photo to the next.
        if !shown && let Some((_, area, under)) = area {
            let pointer = ui.ctx().pointer_hover_pos();
            let lens = &mut self.ui.hover_lens;
            // It shows the table at its level for the photo it last showed,
            // as the toolbar sets it, and in Survey as the wheel there does,
            // as over a photo.
            if let Some(scale) = lens.scale {
                if under == Under::Survey && pointer.is_some_and(|p| area.contains(p)) {
                    magnifier.read_wheel(ui, scale);
                }
                lens.zoom = Some(magnifier.level(scale) / scale).filter(|z| z.is_finite());
            }
            let zoom = lens.zoom;
            self.ui.hover_lens.empty = magnifier
                .table_beside_pointer(ui, pointer, area, &table, zoom)
                .is_some();
        }
        let lib_ui = &mut *self.ui;
        lib_ui.gpu.prune_hover_lens(&lib_ui.hover_lens.regions);
    }
    /// The lens over `target`, once where its pixels come from is known.
    /// Whether it was drawn.
    fn hover_lens_over(
        &mut self,
        ui: &egui::Ui,
        magnifier: &mut Magnifier,
        target: Target,
        table: &[Table],
    ) -> bool {
        let ctx = ui.ctx();
        let Reading::Ready(read) = self.hover_lens_read(ctx, &target) else {
            return false;
        };
        let scale = view_scale(read.frame, read.full, ctx.pixels_per_point());
        let hover = ctx.pointer_hover_pos();
        let wheel = target.under == Under::Survey;
        // Kept in the window: over the filmstrip, at its bottom edge, the
        // glass would otherwise be cut in half.
        let Some(placed) = magnifier
            .under_pointer(ui, hover, read.frame, target.view, scale, wheel)
            .map(|p| p.kept_in(ctx.content_rect()))
        else {
            return false;
        };
        let level = magnifier.level(scale);
        let Some(camera) = self.paint_hover_lens(ui, &target, &read, &placed, level, Some(table))
        else {
            return false;
        };
        let lens = &mut self.ui.hover_lens;
        lens.scale = Some(scale);
        lens.shown = Some(Shown {
            id: read.photo.id,
            at: target.at,
            scale,
            camera,
        });
        true
    }
    /// The loupe parked in the grid or Survey, in their visible `room`,
    /// clear of the `minimap`'s corner until it is first moved, over the
    /// photos they drew this pass, `cells`. Over the filmstrip's photo
    /// `target`, it shows that one at the point the pointer is on, as the
    /// loupe parked beside the strip does. Otherwise, with Stay in Place
    /// alone, it shows the photo under its own glass; with Track Pointer or
    /// Track Eyes, the photo the pointer is on, at that point or its eye,
    /// and with the pointer on none, the last one it was on, or the active
    /// photo since it last changed. Its glass is empty over no photo, or one
    /// it can't show, but with Stay in Place alone it shows what is under it
    /// as over prints on a table, the `table` the views drew: past the
    /// photo's edges the photos beside it, and off any photo, or over one
    /// still to be read, the photos near it at the zoom it last showed one.
    /// Track Pointer follows the pointer onto the table only `over` the
    /// part of a view that has it ([`Self::note_lens_area`]): not under a
    /// menu, nor while something is dragged, nor on Survey's ×.
    #[allow(clippy::too_many_arguments)]
    fn hover_lens_parked_in(
        &mut self,
        ui: &egui::Ui,
        magnifier: &mut Magnifier,
        target: Option<Target>,
        cells: &[Target],
        table: &[Table],
        over: Option<Rect>,
        room: Rect,
        minimap: Corner,
    ) {
        let ctx = ui.ctx();
        let pass = ctx.cumulative_pass_nr();
        let pointer = ctx.pointer_hover_pos();
        let active = self.selection.active;
        let people = self.finds_people();
        let lens = &mut self.ui.hover_lens;
        lens.waits = false;
        // With Track Pointer, the pointer on the table, off the photos and
        // the loupe, in the view the loupe is in, where that view has it.
        let on_loupe = |p: egui::Pos2| lens.loupe.is_some_and(|(_, at, _)| at.contains(p));
        let tracked = pointer.filter(|p| {
            magnifier.tracks_pointer()
                && target.is_none()
                && room.contains(*p)
                && over.is_some_and(|over| over.contains(*p))
                && !on_loupe(*p)
        });
        if lens.active != active {
            lens.active = active;
            lens.kept = active;
            magnifier.leave_table();
        }
        // The pointer is tracked only on the photo it is noted on: on none,
        // as on Survey's ×, the loupe keeps showing where it last was.
        let pointer_on_photo = target.is_some();
        let on_grid_photo = target.as_ref().is_some_and(|t| t.under != Under::Filmstrip);
        let shows = match target {
            Some(t) if t.under == Under::Filmstrip => pointer.map(|p| (t, Some(p))),
            _ if magnifier.shows_under_glass() => {
                let centre = magnifier.parked_centre(room, minimap);
                cells
                    .iter()
                    .find(|c| c.view.contains(centre))
                    .map(|c| (c.clone(), None))
            }
            Some(t) => {
                lens.kept = Some(t.id);
                Some((t, None))
            }
            None => lens
                .kept
                .and_then(|id| cells.iter().find(|c| c.id == id))
                .map(|c| (c.clone(), None)),
        };
        // Showing what is under it, or what the pointer is on, it shows the
        // table there too.
        let on_table = (magnifier.shows_under_glass() || magnifier.tracks_pointer())
            && shows.as_ref().is_none_or(|s| s.1.is_none());
        // Before it has shown a photo, it shows the table at the zoom of the
        // photo nearest it: off any photo, or over one it can't read.
        if on_table && self.ui.hover_lens.scale.is_none() {
            let at = tracked.unwrap_or_else(|| magnifier.parked_centre(room, minimap));
            self.ui.hover_lens.scale = self.nearest_scale(ctx, magnifier, cells, at);
        }
        // With no photo to show, it names the level the toolbar does, at
        // the zoom of the photo it last showed, and shows the table at it.
        magnifier.over_scale(self.ui.hover_lens.scale.unwrap_or(0.));
        // Over no photo, it shows the table where Stay in Place's glass is,
        // or where Track Pointer's pointer is, on the table or on a photo of
        // the grid or Survey still to be read, whose thumbnail shows there
        // until its pixels come. With the pointer withheld from it, as on
        // Survey's ×, it shows where the pointer last was around the photo
        // it shows. Over a photo the filmstrip hands it, at the point the
        // pointer is on in the strip, it never shows the table: as
        // elsewhere, the glass is empty.
        let on_unread = pointer.filter(|_| magnifier.tracks_pointer() && on_grid_photo);
        if let (Some(at), Some((photo, _))) = (tracked.or(on_unread), &shows) {
            magnifier.track_on_table(ui, at, photo.at);
        }
        let last = shows
            .as_ref()
            .filter(|_| magnifier.tracks_pointer())
            .map(|(photo, _)| magnifier.last_point(photo.at));
        let table_aim = match tracked.or(on_unread).or(last) {
            _ if !on_table => None,
            Some(at) => Some(Some(at)),
            None => magnifier.shows_under_glass().then_some(None),
        };
        let off_photo = |magnifier: &mut Magnifier, ui: &egui::Ui| match table_aim {
            Some(aim) => magnifier.over_table(ui, room, minimap, people, table, aim),
            None => magnifier.empty(ui, room, minimap, people),
        };
        let placed = match shows {
            None => off_photo(magnifier, ui),
            Some((target, shows)) => match self.hover_lens_read(ctx, &target) {
                Reading::None => off_photo(magnifier, ui),
                Reading::Pending => {
                    self.ui.hover_lens.waits = true;
                    match on_table {
                        true => off_photo(magnifier, ui),
                        false => magnifier.wait(ui, room, minimap, people),
                    }
                }
                Reading::Ready(read) => {
                    let scale = view_scale(read.frame, read.full, ctx.pixels_per_point());
                    let eyes = self.hover_lens_eyes(magnifier, &target, &read);
                    // Until its faces are placed through its edit, the loupe
                    // waits as while the photo loads.
                    if eyes == Eyes::Placing {
                        let placed = magnifier.wait(ui, room, minimap, people);
                        self.ui.hover_lens.waits = true;
                        self.ui.hover_lens.loupe =
                            placed.map(|p| (pass, p.bounds(), p.wheel_area()));
                        return;
                    }
                    let placed = match shows {
                        Some(p) => Some(
                            magnifier.place_showing(ui, p, target.at, room, scale, minimap, &eyes),
                        ),
                        None => {
                            let hover = pointer.filter(|_| pointer_on_photo);
                            magnifier.place(ui, hover, target.at, room, scale, minimap, &eyes)
                        }
                    };
                    if let Some(placed) = &placed {
                        let level = magnifier.level_of(placed, scale);
                        let table = on_table.then_some(table);
                        self.paint_hover_lens(ui, &target, &read, placed, level, table);
                        self.ui.hover_lens.scale = Some(scale);
                    }
                    placed
                }
            },
        };
        #[cfg(test)]
        {
            self.ui.hover_lens.aimed = placed.as_ref().map(|p| p.aim());
        }
        self.ui.hover_lens.loupe = placed.map(|p| (pass, p.bounds(), p.wheel_area()));
    }
    /// The zoom, in screen pixels per image pixel, of the photo of `cells`
    /// nearest `at`, taking it to be as large as the catalog records or as
    /// the last photo the magnifier showed ([`Magnifier::guess_long`]):
    /// nothing of it is read.
    fn nearest_scale(
        &self,
        ctx: &egui::Context,
        magnifier: &mut Magnifier,
        cells: &[Target],
        at: egui::Pos2,
    ) -> Option<f32> {
        let distance = |c: &Target| c.view.distance_sq_to_pos(at);
        let nearest = cells
            .iter()
            .min_by(|a, b| distance(a).total_cmp(&distance(b)))?;
        let catalog = self.session.catalog();
        let long = magnifier.guess_long(nearest.id, &nearest.path, || {
            let info = catalog.photo_info(nearest.id).ok().flatten()?;
            info.dimensions.map(|(w, h)| w.max(h))
        })?;
        let size = crate::app::view::magnifier::stand_in_size(long, nearest.at.size())?;
        let scale = view_scale(nearest.at, size, ctx.pixels_per_point());
        Some(scale).filter(|s| s.is_finite() && *s > 0.)
    }
    /// The filmstrip's photo under the pointer this pass, other than
    /// `open`, the one the view beside it shows, in that view's parked loupe,
    /// in `view`: the point the pointer is on, or with Track Eyes its main
    /// subject's eye. While its pixels are looked up, the loupe waits with
    /// an empty glass, and it stays empty over a photo it can't show. False,
    /// and nothing drawn, where the pointer isn't on another photo in the
    /// filmstrip, when the loupe shows the photo the view does.
    pub(in crate::app) fn hover_lens_parked(
        &mut self,
        ui: &egui::Ui,
        magnifier: &mut Magnifier,
        open: Option<PhotoId>,
        view: Rect,
        minimap: Corner,
    ) -> bool {
        let pass = ui.ctx().cumulative_pass_nr();
        let Some(target) = self.parked_target(pass).filter(|t| Some(t.id) != open) else {
            return false;
        };
        let target = target.clone();
        let Some(pointer) = ui.ctx().pointer_hover_pos() else {
            return false;
        };
        let people = self.finds_people();
        let read = match self.hover_lens_read(ui.ctx(), &target) {
            Reading::None => {
                magnifier.empty(ui, view, minimap, people);
                return true;
            }
            Reading::Pending => {
                magnifier.wait(ui, view, minimap, people);
                return true;
            }
            Reading::Ready(read) => read,
        };
        let scale = view_scale(read.frame, read.full, ui.ctx().pixels_per_point());
        let eyes = self.hover_lens_eyes(magnifier, &target, &read);
        if eyes == Eyes::Placing {
            magnifier.wait(ui, view, minimap, people);
            return true;
        }
        let placed = magnifier.place_showing(ui, pointer, target.at, view, scale, minimap, &eyes);
        let level = magnifier.level_showing(&placed, scale);
        self.paint_hover_lens(ui, &target, &read, &placed, level, None);
        true
    }
    /// Where the pointer is on the filmstrip's photo `id`, as a fraction of
    /// its thumbnail, while the pointer is on it this pass and a view of one
    /// photo has left it to its parked loupe: the view showing `id` shows
    /// that point of it in its loupe, as of any other photo in the strip.
    pub(in crate::app) fn hover_lens_point_on(&self, ui: &egui::Ui, id: PhotoId) -> Option<Vec2> {
        let target = self.parked_target(ui.ctx().cumulative_pass_nr())?;
        let pointer = ui.ctx().pointer_hover_pos()?;
        (target.id == id).then(|| (pointer - target.at.min) / target.at.size())
    }
    /// Whether the parked loupe of the view showing `open` shows another
    /// photo, of the filmstrip, this pass ([`Self::hover_lens_parked`]).
    pub(in crate::app) fn hover_lens_parks_another(&self, ui: &egui::Ui, open: PhotoId) -> bool {
        self.parked_target(ui.ctx().cumulative_pass_nr())
            .is_some_and(|t| t.id != open)
    }
    /// Where the filmstrip draws `open`, the photo Develop holds, the part of
    /// it in view, and the filmstrip table drawn this pass, while the pointer
    /// is on it and the lens that follows the pointer is left to Develop to
    /// draw ([`Self::hover_lens_ui`]'s `live`).
    pub(in crate::app) fn hover_lens_live(
        &mut self,
        ui: &egui::Ui,
        open: PhotoId,
    ) -> Option<(Rect, Rect, Vec<Table>)> {
        let pass = ui.ctx().cumulative_pass_nr();
        let [at, view] = self
            .parked_target(pass)
            .filter(|t| t.id == open && self.ui.hover_lens.over(open))
            .map(|t| [t.at, t.view])?;
        let table = std::mem::take(&mut self.ui.hover_lens.table)
            .into_iter()
            .filter(|(p, _)| *p == pass)
            .map(|(_, item)| item)
            .collect();
        Some((at, view, table))
    }
    /// Records the view scale and table zoom of the live lens Develop drew
    /// over the open photo in the filmstrip, so the table between photos keeps
    /// that zoom.
    pub(in crate::app) fn note_hover_lens_live_zoom(&mut self, scale: f32, zoom: f32) {
        let lens = &mut self.ui.hover_lens;
        lens.scale = Some(scale);
        lens.zoom = Some(zoom).filter(|z| z.is_finite());
        if let Some(shown) = &mut lens.shown {
            shown.scale = scale;
        }
    }
    /// The photo the pointer was over when the lens was last drawn.
    #[cfg(test)]
    pub(in crate::app) fn hover_lens_hovered(&self) -> Option<PhotoId> {
        self.ui.hover_lens.hovered()
    }
    /// Whether the Library's reader holds or has asked for any photo's pixels.
    #[cfg(test)]
    pub(in crate::app) fn hover_lens_reads_any(&self) -> bool {
        self.ui.hover_lens.regions.holds()
    }
    /// The filmstrip's photo under the pointer this pass, as noted for the
    /// parked loupe, or for Develop's lens over the photo it holds.
    fn parked_target(&self, pass: u64) -> Option<&Target> {
        self.ui
            .hover_lens
            .target
            .as_ref()
            .filter(|t| t.pass == pass && t.under == Under::Filmstrip)
    }
    /// What Track Eyes shows of `target`'s photo, read as `read`, as fractions
    /// of the thumbnail drawn (`target.at`).
    fn hover_lens_eyes(&mut self, magnifier: &Magnifier, target: &Target, read: &Read) -> Eyes {
        self.library_magnifier_eyes(magnifier.tracks_eyes(), target.id, target.at, read.shows())
    }
    /// Where the pixels of `target`'s photo come from, and its size, once
    /// known: its 1:1 preview, looked up by the editor on the next frame, and
    /// its size, read first.
    fn hover_lens_read(&mut self, ctx: &egui::Context, target: &Target) -> Reading {
        let Some(photo) = self.photo(target.id).cloned() else {
            return Reading::None;
        };
        // An offline photo isn't read here, even with a 1:1 preview stored,
        // as in Compare.
        if photo.path != target.path || !self.is_available(&photo.path) {
            return Reading::None;
        }
        // Where the 1:1 pixels come from, and for a RAW's camera preview how
        // the photo drawn frames it, and the photo's size.
        let read = if !self.develops(&photo) {
            Some((Source::stored_or_file(None, photo.orientation), None))
        } else {
            let stamp = self.edit_stamp(ctx, photo.id);
            let lens = &mut self.ui.hover_lens;
            let found = lens
                .found
                .as_ref()
                .filter(|(id, f)| *id == photo.id && f.stamp == stamp && f.path == photo.path)
                .map(|(_, f)| f);
            match found {
                // Over the file's own thumbnail, the file's picture, as it
                // is drawn: upright, and not cropped.
                Some(_) if target.drawn == Drawn::File && photo.orientation.is_some() => {
                    Some((Source::stored_or_file(None, photo.orientation), None))
                }
                Some(f) if target.drawn == Drawn::File => {
                    let framing = Framing::default();
                    Some((
                        Source::Embedded(framing.turn),
                        Some((framing, f.dimensions)),
                    ))
                }
                Some(f) if f.stored => Some((Source::Stored(f.identity.clone()), None)),
                // The edit, smaller, rather than the file's picture, which
                // an edit can leave far from what the thumbnail shows.
                Some(f) if f.standard => Some((Source::Standard(f.identity.clone()), None)),
                // With no preview of the edit, the file's picture: a RAW's
                // camera preview, or a JPEG's own pixels, which say more than
                // its thumbnail enlarged.
                Some(f) => f.framing.map(|framing| {
                    (
                        Source::Embedded(framing.turn),
                        Some((framing, f.dimensions)),
                    )
                }),
                None => {
                    // The editor looks it up on the next frame, which may
                    // have no input to come.
                    lens.wants = Some((photo.id, stamp));
                    ctx.request_repaint();
                    return Reading::Pending;
                }
            }
        };
        let Some((source, stand_in)) = read else {
            return Reading::None;
        };
        let frame = stand_in.map_or(target.at, |(f, _)| f.uncropped(target.at));
        let lens = &mut self.ui.hover_lens;
        lens.regions.poll();
        let full = lens
            .regions
            .full
            .filter(|_| lens.regions.reads(photo.id, &photo.path, &source));
        let Some(full) = full else {
            if lens.regions.lens_unreadable(photo.id, &photo.path, &source) {
                // A stored preview found but gone when read (evicted for the
                // cache's budget, which tells the lens nothing, or unreadable)
                // gives way to the next source down, without a build: a RAW's
                // camera preview stands in again.
                let given_up = lens
                    .found
                    .as_mut()
                    .filter(|(id, _)| *id == photo.id)
                    .and_then(|(_, f)| match source {
                        Source::Stored(_) => Some(&mut f.stored),
                        Source::Standard(_) => Some(&mut f.standard),
                        _ => None,
                    })
                    .filter(|kept| **kept)
                    .map(|kept| *kept = false);
                if given_up.is_some() {
                    ctx.request_repaint();
                    return Reading::Pending;
                }
                // A photo whose size can't be read has nothing to wait for.
                return Reading::None;
            }
            // A pixel of it is read first, to learn its size.
            lens.regions.request_lens(
                photo.id,
                &photo.path,
                &source,
                [0.5, 0.5],
                [1, 1],
                usize::MAX,
            );
            return Reading::Pending;
        };
        Reading::Ready(Box::new(Read {
            photo,
            source,
            stand_in,
            frame,
            full,
        }))
    }
    /// Asks for the pixels the lens `placed` at `level` shows of `read`, and
    /// paints it, over `target`'s thumbnail until they come in. The lens that
    /// follows the pointer is given the `table` it moves over, which shows
    /// past the photo's edges ([`paint_lens_on_table`]). Whether it shows the
    /// camera's preview, when it is drawn.
    fn paint_hover_lens(
        &mut self,
        ui: &egui::Ui,
        target: &Target,
        read: &Read,
        placed: &Placed,
        level: f32,
        table: Option<&[Table]>,
    ) -> Option<bool> {
        let ctx = ui.ctx();
        let ppp = ctx.pixels_per_point();
        let Read {
            photo,
            source,
            stand_in,
            frame,
            full,
        } = read;
        let (frame, full) = (*frame, *full);
        let shown = match table {
            Some(_) => placed.lens_on_table(frame, full, level, ppp)?,
            None => placed.lens(frame, full, level, ppp)?,
        };
        let [x, y, w, h] = shown.region(full);
        let centre = [
            (x as f32 + w as f32 / 2.) / full[0] as f32,
            (y as f32 + h as f32 / 2.) / full[1] as f32,
        ];
        let largest = ctx.input(|i| i.max_texture_side);
        let lib_ui = &mut *self.ui;
        lib_ui.hover_lens.regions.request_lens(
            photo.id,
            &photo.path,
            source,
            centre,
            [w, h],
            largest,
        );
        lib_ui.gpu.prune_hover_lens(&lib_ui.hover_lens.regions);
        let lens = &mut lib_ui.hover_lens;
        let [fw, fh] = full.map(|v| v as f32);
        let reads = lens.regions.reads(photo.id, &photo.path, source);
        let gpu = &mut lib_ui.gpu;
        let sharp =
            lens.regions
                .lens
                .as_mut()
                .filter(|_| reads)
                .and_then(|(buf, [rx, ry, rw, rh])| {
                    let t = gpu.hover_lens_texture(ctx, buf)?;
                    Some((t.id(), [*rx * fw, *ry * fh, *rw * fw, *rh * fh]))
                });
        // The part of the image read that the photo drawn shows: all of it,
        // or for the camera's preview, the edit's crop.
        let part = match stand_in {
            Some((f, _)) => {
                let [l, t, r, b] = f.crop;
                [l * fw, t * fh, (r - l) * fw, (b - t) * fh]
            }
            None => [0., 0., fw, fh],
        };
        let mark = stand_in.map(|(_, dimensions)| {
            let id = egui::Id::new("hover-lens-camera");
            if crate::storage::is_raw(&photo.path) {
                CameraMark::new(id, full, dimensions)
            } else {
                CameraMark::file(id)
            }
        });
        let fitted = Some((target.fitted, part));
        match table {
            Some(table) => {
                let zoom = paint_lens_on_table(
                    ui,
                    &shown,
                    sharp,
                    fitted,
                    full,
                    mark.as_ref(),
                    frame,
                    target.at,
                    target.view,
                    table,
                );
                self.ui.hover_lens.zoom = Some(zoom);
            }
            None => paint_lens_with(ui, &shown, sharp, fitted, full, mark.as_ref()),
        }
        Some(mark.is_some())
    }
    /// Lets go of the photo's pixels: the magnifier is off.
    pub(in crate::app) fn release_hover_lens(&mut self) {
        let lib_ui = &mut *self.ui;
        let lens = &mut lib_ui.hover_lens;
        lens.shown = None;
        lens.wants = None;
        if lens.regions.holds() {
            lens.regions.release();
        }
        lib_ui.gpu.prune_hover_lens(&lens.regions);
    }
    /// A Standard preview of `id` was built: the lens looks again, to read
    /// it in place of the camera's preview.
    pub(in crate::app) fn hover_lens_standard_built(&mut self, id: PhotoId) {
        if self.ui.hover_lens.found_photo() == Some(id) {
            self.ui.hover_lens.forget_one_to_one();
        }
    }
    /// What the editor found of `id`'s 1:1 preview, in place of what was
    /// found of any other photo's.
    pub(in crate::app) fn set_hover_one_to_one(&mut self, id: PhotoId, found: OneToOne) {
        self.ui.hover_lens.found = Some((id, found));
    }
}

impl<C: std::ops::Deref<Target = super::LibraryCore>, U: std::ops::Deref<Target = super::LibraryUi>>
    super::LibraryHost<C, U>
{
    /// The photo under the lens whose 1:1 preview isn't looked up at its
    /// edit as it stands, with its edit stamp: the editor looks it up
    /// (`Editor::hover_one_to_one`), and never builds one.
    pub(in crate::app) fn hover_lens_wants(&self) -> Option<(PhotoId, u64)> {
        let lens = &self.ui.hover_lens;
        let (id, stamp) = lens.wants?;
        let path = &self.photo(id)?.path;
        let fresh = lens
            .found
            .as_ref()
            .is_some_and(|(f_id, f)| *f_id == id && f.stamp == stamp && &f.path == path);
        (!fresh).then_some((id, stamp))
    }
    /// The zoom of the photo the lens was last over, in screen pixels per
    /// pixel of the image read, as the toolbar names the magnifier's level
    /// by. None until it has been shown.
    pub(in crate::app) fn hover_magnifier_view(&self) -> Option<f32> {
        self.ui.hover_lens.scale
    }
}
