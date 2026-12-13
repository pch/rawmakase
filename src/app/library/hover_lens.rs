//! The magnifier (`view::magnifier`) over the photos the Library shows
//! small: Survey's photos, the grid's thumbnails and the filmstrip's, in the
//! Library and in Develop. Its glass rides beside the pointer over the photo
//! under it, whatever mode the magnifier's menu chose, as a parked loupe
//! belongs to a view of one photo. In Survey the wheel over it sets its
//! level; over the grid and the filmstrip the wheel scrolls them, and the
//! toolbar sets the level. The glass sits on the side of the pointer the
//! window has room on, and is kept inside the window, so over the filmstrip
//! at the window's bottom edge it sits above the pointer.
//!
//! It shows the photo's 1:1 pixels as Compare's lens does, read by the same
//! region reader ([`Regions`]): the file of a JPEG, TIFF or PNG without an
//! edit, else the 1:1 preview of its edit when one is stored. Unlike
//! Compare, it never builds one: as in Lightroom, these views never render
//! a 1:1 preview, and a pointer passing over the grid would queue a build of
//! every photo it crossed. Without a stored 1:1 preview, a RAW's lens shows
//! the camera's largest embedded preview through the edit's crop and turn,
//! marked as the camera's ([`CameraMark`]), and measured in its own pixels;
//! a JPEG, TIFF or PNG with an edit gets no lens.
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
use super::zoom::{Regions, Source};
use crate::app::view::magnifier::{CameraMark, Magnifier, paint_lens_with, view_scale};
use crate::catalog::{Photo, PhotoId};
use eframe::egui::{self, Rect};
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
    /// Whether the wheel over the lens sets its level, rather than scrolling
    /// the view.
    wheel: bool,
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
        }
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
    /// says, as the photo under the pointer, when the pointer is over the part of it in view and nothing
    /// is being dragged. Its view calls this while its own response to the
    /// photo is hovered, so a badge or button over the photo keeps the
    /// pointer. With `wheel`, the wheel over the lens sets its level.
    pub(super) fn hover_target(
        &mut self,
        ui: &egui::Ui,
        photo: &Photo,
        at: Rect,
        (fitted, drawn): (egui::TextureId, Drawn),
        wheel: bool,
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
            wheel,
        });
    }
    /// Draws the lens over the photo noted under the pointer this pass, once
    /// the views that note one are drawn, while the `magnifier` is on; off,
    /// the photo's pixels are let go.
    pub(in crate::app) fn hover_lens_ui(
        &mut self,
        ui: &egui::Ui,
        magnifier: Option<&mut Magnifier>,
    ) {
        let pass = ui.ctx().cumulative_pass_nr();
        let lens = &mut self.ui.hover_lens;
        let target = lens.target.take().filter(|t| t.pass == pass);
        lens.hovered = target.as_ref().map(|t| t.id);
        lens.shown = None;
        lens.wants = None;
        let Some(magnifier) = magnifier else {
            self.release_hover_lens();
            return;
        };
        if let Some(target) = target {
            self.hover_lens_over(ui, magnifier, target);
        }
        let lib_ui = &mut *self.ui;
        lib_ui.gpu.prune_hover_lens(&lib_ui.hover_lens.regions);
    }
    /// The lens over `target`, once where its pixels come from is known.
    fn hover_lens_over(&mut self, ui: &egui::Ui, magnifier: &mut Magnifier, target: Target) {
        let ctx = ui.ctx();
        let Some(photo) = self.photo(target.id).cloned() else {
            return;
        };
        // An offline photo isn't read here, even with a 1:1 preview stored,
        // as in Compare.
        if photo.path != target.path || !self.is_available(&photo.path) {
            return;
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
                Some(f) if raw => Some((
                    Source::Embedded(f.framing.turn),
                    Some((f.framing, f.dimensions)),
                )),
                Some(_) => None,
                None => {
                    // The editor looks it up on the next frame, which may
                    // have no input to come.
                    lens.wants = Some((photo.id, stamp));
                    ctx.request_repaint();
                    None
                }
            }
        };
        let Some((source, stand_in)) = read else {
            return;
        };
        let framing: Option<Framing> = stand_in.map(|(framing, _)| framing);
        // Where the whole of the image read lies: where the photo is drawn,
        // or for the camera's preview, that widened by the edit's crop.
        let frame = framing.map_or(target.at, |f| f.uncropped(target.at));
        let lens = &mut self.ui.hover_lens;
        lens.regions.poll();
        let full = lens
            .regions
            .full
            .filter(|_| lens.regions.reads(photo.id, &source));
        let Some(full) = full else {
            // A pixel of it is read first, to learn its size.
            lens.regions
                .request_lens(photo.id, &photo.path, &source, [0.5, 0.5], [1, 1]);
            return;
        };
        let ppp = ctx.pixels_per_point();
        let scale = view_scale(frame, full, ppp);
        let hover = ctx.pointer_hover_pos();
        // Kept in the window: over the filmstrip, at its bottom edge, the
        // glass would otherwise be cut in half.
        let Some(placed) = magnifier
            .under_pointer(ui, hover, frame, target.view, scale, target.wheel)
            .map(|p| p.kept_in(ctx.content_rect()))
        else {
            return;
        };
        let level = magnifier.level(scale);
        let Some(shown) = placed.lens(frame, full, level, ppp) else {
            return;
        };
        let [x, y, w, h] = shown.region(full);
        let centre = [
            (x as f32 + w as f32 / 2.) / full[0] as f32,
            (y as f32 + h as f32 / 2.) / full[1] as f32,
        ];
        lens.regions
            .request_lens(photo.id, &photo.path, &source, centre, [w, h]);
        let lib_ui = &mut *self.ui;
        lib_ui.gpu.prune_hover_lens(&lib_ui.hover_lens.regions);
        let lens = &mut lib_ui.hover_lens;
        let [fw, fh] = full.map(|v| v as f32);
        let reads = lens.regions.reads(photo.id, &source);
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
        let part = match framing {
            Some(f) => {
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
        lens.scale = Some(scale);
        lens.shown = Some(Shown {
            id: photo.id,
            at: target.at,
            scale,
            camera: mark.is_some(),
        });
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
