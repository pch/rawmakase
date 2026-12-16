//! The magnifier (`view::magnifier`) over the photos the Library shows
//! small: Survey's photos, the grid's thumbnails and the filmstrip's, in the
//! Library and in Develop. There is one loupe. While it follows the pointer,
//! its glass rides beside the pointer over the photo under it. The glass
//! sits on the side of the pointer the window has room on, and is kept
//! inside the window, so over the filmstrip at the window's bottom edge it
//! sits above the pointer. In Survey the wheel over the lens sets its level;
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
//! own pixels; a JPEG, TIFF or PNG with an edit gets no lens. Over the
//! filmstrip's thumbnail of the photo open in Develop, though, the lens that
//! follows the pointer is Develop's, which renders the edit as it stands
//! (`Editor::filmstrip_magnifier_ui`): no preview is stored of an edit
//! under way.
//!
//! All of that maps the pixels read onto the edit's thumbnail. Until that
//! comes in, the views draw the photo as its file holds it ([`Drawn::File`]):
//! for a RAW the camera's own thumbnail, which the edit hasn't cropped or
//! turned. Over it, a developed RAW's lens reads the camera's preview
//! upright, whatever is stored, with the thumbnail drawn as its frame, and
//! marks it as the camera's; a JPEG, TIFF or PNG with an edit gets no lens.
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
    CameraMark, Eyes, Magnifier, Placed, WheelArea, paint_lens_with, view_scale,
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
    scale: Option<f32>,
    /// Where the loupe parked in the grid or Survey was last drawn, and in
    /// which pass, and where it reads the wheel: the grid's own wheel
    /// scrolling stays off there, so the wheel steps the loupe's level alone.
    loupe: Option<(u64, Rect, WheelArea)>,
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
    #[cfg_attr(not(test), expect(dead_code))]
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
            room: None,
            cells: Vec::new(),
            kept: None,
            active: None,
            waits: false,
        }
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
    /// Whether the lens was last drawn over `id`, so its view leaves out its
    /// hover tip, which would sit beside the lens.
    pub(super) fn over(&self, id: PhotoId) -> bool {
        self.shown.as_ref().is_some_and(|s| s.id == id)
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
            self.hover_lens_parked_in(ui, magnifier, target, &cells, room, minimap);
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
        match target {
            // Kept for the parked loupe, which in Develop draws after this.
            Some(target) if parked && target.under == Under::Filmstrip => {
                self.ui.hover_lens.target = Some(target);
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
            }
            Some(target) => self.hover_lens_over(ui, magnifier, target),
            None => {}
        }
        let lib_ui = &mut *self.ui;
        lib_ui.gpu.prune_hover_lens(&lib_ui.hover_lens.regions);
    }
    /// The lens over `target`, once where its pixels come from is known.
    fn hover_lens_over(&mut self, ui: &egui::Ui, magnifier: &mut Magnifier, target: Target) {
        let ctx = ui.ctx();
        let Reading::Ready(read) = self.hover_lens_read(ctx, &target) else {
            return;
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
            return;
        };
        let level = magnifier.level(scale);
        let Some(camera) = self.paint_hover_lens(ui, &target, &read, &placed, level) else {
            return;
        };
        let lens = &mut self.ui.hover_lens;
        lens.scale = Some(scale);
        lens.shown = Some(Shown {
            id: read.photo.id,
            at: target.at,
            scale,
            camera,
        });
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
    /// it can't show.
    fn hover_lens_parked_in(
        &mut self,
        ui: &egui::Ui,
        magnifier: &mut Magnifier,
        target: Option<Target>,
        cells: &[Target],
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
        if lens.active != active {
            lens.active = active;
            lens.kept = active;
        }
        // The pointer is tracked only on the photo it is noted on: on none,
        // as on Survey's ×, the loupe keeps showing where it last was.
        let pointer_on_photo = target.is_some();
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
        // With no photo to show, it names the level the toolbar does, at
        // the zoom of the photo it last showed.
        magnifier.over_scale(lens.scale.unwrap_or(0.));
        let placed = match shows {
            None => magnifier.empty(ui, room, minimap, people),
            Some((target, shows)) => match self.hover_lens_read(ctx, &target) {
                Reading::None => magnifier.empty(ui, room, minimap, people),
                Reading::Pending => {
                    self.ui.hover_lens.waits = true;
                    magnifier.wait(ui, room, minimap, people)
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
                        self.paint_hover_lens(ui, &target, &read, placed, level);
                        self.ui.hover_lens.scale = Some(scale);
                    }
                    placed
                }
            },
        };
        self.ui.hover_lens.loupe = placed.map(|p| (pass, p.bounds(), p.wheel_area()));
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
        self.paint_hover_lens(ui, &target, &read, &placed, level);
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
    /// Where the filmstrip draws `open`, the photo Develop holds, and the
    /// part of it in view, while the pointer is on it this pass and the lens
    /// that follows the pointer is left to Develop to draw
    /// ([`Self::hover_lens_ui`]'s `live`).
    pub(in crate::app) fn hover_lens_live(
        &self,
        ui: &egui::Ui,
        open: PhotoId,
    ) -> Option<[Rect; 2]> {
        self.parked_target(ui.ctx().cumulative_pass_nr())
            .filter(|t| t.id == open && self.ui.hover_lens.over(open))
            .map(|t| [t.at, t.view])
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
            Some((Source::File, None))
        } else {
            let stamp = self.edit_stamp(ctx, photo.id);
            let lens = &mut self.ui.hover_lens;
            let found = lens
                .found
                .as_ref()
                .filter(|(id, f)| *id == photo.id && f.stamp == stamp && f.path == photo.path)
                .map(|(_, f)| f);
            let raw = crate::storage::is_raw(&photo.path);
            match found {
                // Over the camera's thumbnail, the camera's preview, as it
                // is drawn: upright, and not cropped.
                Some(f) if target.drawn == Drawn::File => raw.then(|| {
                    let framing = Framing::default();
                    (
                        Source::Embedded(framing.turn),
                        Some((framing, f.dimensions)),
                    )
                }),
                Some(f) if f.stored => Some((Source::Stored(f.identity.clone()), None)),
                // The edit, smaller, rather than the camera's picture, which
                // an edit can leave far from what the thumbnail shows.
                Some(f) if f.standard => Some((Source::Standard(f.identity.clone()), None)),
                Some(f) if raw => f.framing.map(|framing| {
                    (
                        Source::Embedded(framing.turn),
                        Some((framing, f.dimensions)),
                    )
                }),
                Some(_) => None,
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
            lens.regions
                .request_lens(photo.id, &photo.path, &source, [0.5, 0.5], [1, 1]);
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
    /// paints it, over `target`'s thumbnail until they come in. Whether it
    /// shows the camera's preview, when it is drawn.
    fn paint_hover_lens(
        &mut self,
        ui: &egui::Ui,
        target: &Target,
        read: &Read,
        placed: &Placed,
        level: f32,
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
        let shown = placed.lens(frame, full, level, ppp)?;
        let [x, y, w, h] = shown.region(full);
        let centre = [
            (x as f32 + w as f32 / 2.) / full[0] as f32,
            (y as f32 + h as f32 / 2.) / full[1] as f32,
        ];
        let lib_ui = &mut *self.ui;
        lib_ui
            .hover_lens
            .regions
            .request_lens(photo.id, &photo.path, source, centre, [w, h]);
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
            CameraMark::new(egui::Id::new("hover-lens-camera"), full, dimensions)
        });
        paint_lens_with(
            ui,
            &shown,
            sharp,
            Some((target.fitted, part)),
            full,
            mark.as_ref(),
        );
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
