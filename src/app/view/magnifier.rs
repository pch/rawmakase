//! The magnifier, Aperture's loupe (named apart from Lightroom's Loupe view, the
//! Library's single photo): a lens over the photo in Develop or the Library's
//! Loupe that shows what is under it at 100% or more, so focus and noise can be
//! checked without zooming in and losing the framing. It works at any zoom; its
//! level is in image pixels, not relative to the view's, but while its menu's
//! Adapt to Zoom Changes is on, as it is by default, a change of the view's
//! zoom sets it to magnify the view at least twice and at most six times:
//! zoomed in to 150%, a lens set to 1× shows 4×, and over a photo fitted at
//! 12% it shows 0.5×. A level then chosen by the wheel or the menu is kept,
//! higher or lower, until the zoom changes again. Shift+Z or the toolbar shows
//! or hides it.
//!
//! Its menu offers four modes ([`Mode`]), and each photo view keeps the one
//! chosen in it ([`Screen`]): the lens may follow the pointer over the grid,
//! track eyes in the Loupe and stay in place in Develop, launch after
//! launch. By default, Follow
//! Pointer, the glass rides beside the pointer, above and to its right or on
//! another side where the window hasn't room, and shows what the pointer,
//! drawn as a crosshair, is on; while the magnifier is on, a small loupe rides beside the
//! pointer wherever the glass itself isn't shown, so turning it on away from
//! the photo visibly does something. With Stay in Place, the loupe is parked
//! in the view as Aperture's was, and stays there while sliders change the
//! edit under it and the photo pans under it. Dragging its body moves it, and
//! while it is held the glass widens to the view's own zoom, where it is clear
//! glass over the photo, with a circle on what it will magnify when let go. The grip in its heel resizes
//! it, and the level in its heel opens the toolbar's menu. With Stay in
//! Place, Track Pointer, the parked loupe shows what the pointer is on, as
//! Aperture's Focus on Cursor did, and keeps showing it while the pointer is
//! off the photo or on the loupe. With Stay in Place, Track Eyes, it shows
//! the eye of a face found in the photo ([`Eyes`]): the main subject's at
//! first, so that flipping through photos shows at once whether their eyes
//! are sharp; with more than one face, the arrows on its rim step from one
//! face to the next. There Adapt to Zoom Changes fits the level to the face
//! rather than the zoom, lower than the one chosen too ([`fit_face`]): the
//! highest at which the glass shows half the face, so that it shows the eye
//! large and never misses it, down to 0.125× for a portrait. It needs the faces finding people keeps
//! (Preferences › Catalog › People), and is offered greyed out without them.
//!
//! In Develop's Before/After views, Before alone magnifies Before; Side by Side
//! behaves like Compare with focus linked, mirroring a second lens onto the
//! other side when following the pointer (in its own render lane) and sharing
//! one parked loupe across both sides; Split behaves like one image, sampling
//! whichever side of the divider is under the aim. In Develop's Reference View,
//! the magnifier also works over the reference panel, following the pointer
//! there or sharing the single parked loupe across Reference and the edit.
//!
//! In the Library's Compare it shows each photo's 1:1 pixels, of its edit as
//! its 1:1 preview holds them (see `library::compare`); following the pointer
//! with focus linked, a second lens over the other photo shows the same point
//! of it, so two frames of a burst can be checked for focus side by side.
//! Parked, there is one loupe, which moves over both photos and shows one. While a RAW's 1:1 preview
//! is still being built there, the lens shows the camera's embedded preview,
//! and a camera mark in the heel says it isn't the edit ([`CameraMark`]).
//!
//! Over Survey, the grid and the filmstrip (in the Library and in Develop),
//! the lens shows a stored 1:1 preview, or a RAW's camera preview, without
//! building one (see `library::hover_lens`). Over the filmstrip's thumbnail
//! of the photo open in Develop, the lens that follows the pointer renders
//! its edit as it stands, as over the photo itself
//! ([`Editor::filmstrip_magnifier_ui`]). Following the pointer, it rides
//! beside it over the photo under it, kept inside the window
//! ([`Placed::kept_in`]): the glass moves off the pointer near the window's
//! edge, and still shows what is under it. Parked, it parks in the grid or
//! Survey as in a view of one photo, and shows the photo under its glass,
//! or with Track Pointer or Track Eyes the photo the pointer is on. While
//! the loupe is parked beside the filmstrip, there is still one loupe: the
//! photo under the pointer in the strip shows in it
//! ([`Magnifier::place_showing`]), and the one the view shows, the point the
//! pointer is on of it.
//!
//! The toolbar's menu, or the wheel over the lens at any zoom, sets its level.
//! It renders in its own lane of the renderer: only a region a little larger
//! than the circle, at full resolution, so small moves need no new render.
//! Until that render lands, the fitted preview is magnified in its place.
//! While the photo under a parked loupe is still loading, as when stepping to
//! the next one, the loupe stays where it is, as the app's controls do. Its
//! glass shows the preview standing in for the photo, enlarged, and sharpens
//! as the photo's pixels come in ([`Magnifier::stand_in`]); with no preview
//! yet, it waits empty ([`Magnifier::wait`]).
use crate::app::Editor;
use crate::app::develop::state::Picture;
use crate::app::ui::design::text;
use crate::app::view::minimap::Corner;
use crate::rendered::ClipOverlay;
use crate::{camera_data::CameraImage, develop::Geometry, model::recipe::Recipe};
use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};
use std::{path::PathBuf, sync::Arc};

/// Screen pixels per image pixel the magnifier offers, as its menu names them (1×
/// is 100%, whatever the view's zoom); the wheel steps through them. 0.5× shows
/// a whole face around an eye at Fit, where 1× shows little more than the eye;
/// 0.25× and 0.125× show an eye and the face around it in a portrait from a medium-format camera,
/// whose face can be thousands of pixels across. 8× lets the lens still magnify the view zoomed in to 400%, and on a small
/// high-density display, where 4× of an image pixel is little to see.
const LEVELS: [(f32, &str); 7] = [
    (0.125, "0.125×"),
    (0.25, "0.25×"),
    (0.5, "0.5×"),
    (1., "1×"),
    (2., "2×"),
    (4., "4×"),
    (8., "8×"),
];
/// Index into [`LEVELS`] of the level chosen until another is: 1×.
const FIRST_LEVEL: usize = 3;
/// How the lens samples a texture of the photo's pixels: enlarged, as hard
/// squares, and below 1× smoothly. Smooth sampling averages at most two
/// texels each way, so at 0.25× and 0.125× it takes only some of the pixels
/// under each display pixel, and fine detail and noise can look sharper
/// than they are.
pub(in crate::app) const TEXELS: egui::TextureOptions = egui::TextureOptions {
    magnification: egui::TextureFilter::Nearest,
    minification: egui::TextureFilter::Linear,
    ..egui::TextureOptions::NEAREST
};
/// `image`, a region of the photo for the lens, shrunk to the largest
/// texture the GPU takes, by averaging blocks of its pixels. Only a region
/// for a level below 1× is that large, as a big glass at 0.125× over a
/// medium-format photo is; the lens shrinks it further on screen, so nothing
/// it shows is lost. The lens places a texture by the region it was read
/// from, not by its pixels, so a shrunk one lands where the region does.
pub(in crate::app) fn within_texture_limit(
    ctx: &egui::Context,
    image: egui::ColorImage,
) -> egui::ColorImage {
    shrink_to(image, ctx.input(|i| i.max_texture_side))
}

/// `image` shrunk by a whole factor until neither side is longer than
/// `largest` pixels, each pixel the mean of the block it replaces (`Color32`
/// is premultiplied, so the mean of the bytes is the mean of the colors).
fn shrink_to(image: egui::ColorImage, largest: usize) -> egui::ColorImage {
    let [w, h] = image.size;
    let factor = w.max(h).div_ceil(largest.max(1));
    if factor <= 1 {
        return image;
    }
    let size = [w.div_ceil(factor), h.div_ceil(factor)];
    let mut pixels = Vec::with_capacity(size[0] * size[1]);
    for by in 0..size[1] {
        for bx in 0..size[0] {
            let mut sum = [0u32; 4];
            let mut count = 0;
            for y in by * factor..((by + 1) * factor).min(h) {
                for x in bx * factor..((bx + 1) * factor).min(w) {
                    let pixel = image.pixels[y * w + x].to_array();
                    for (s, v) in sum.iter_mut().zip(pixel) {
                        *s += u32::from(v);
                    }
                    count += 1;
                }
            }
            let [r, g, b, a] = sum.map(|s| ((s + count / 2) / count) as u8);
            pixels.push(Color32::from_rgba_premultiplied(r, g, b, a));
        }
    }
    egui::ColorImage::new(size, pixels)
}
/// How long [`Magnifier::guess_long`] trusts the catalog's having no size for
/// a photo before looking again.
const RECHECK_RECORDED: std::time::Duration = std::time::Duration::from_secs(1);

/// How many times a change of zoom has the lens enlarge the view at least,
/// while Adapt to Zoom Changes is on: a lens no larger than the photo beside
/// it shows little new. Short
/// of it, the lens shows the first level that reaches it, or the top level when
/// none does.
const LEAST_MAGNIFICATION: f32 = 2.;
/// How many times a change of zoom lets the lens enlarge the view at most,
/// while Adapt to Zoom Changes is on: a photo fitted small shows a lower
/// level than the one chosen, as at 1× a 200-point glass over a photo fitted
/// at 12% shows a sliver of it eight times the view's size. Six keeps 1×, the
/// level focus is checked at, down to a Fit of 1/6; [`LEVELS`] double, so
/// between twice and six times the view there is always one.
const MOST_MAGNIFICATION: f32 = 6.;
/// The lowest level a change of zoom sets, while Adapt to Zoom Changes is on:
/// the levels below it show a photo whole rather than its detail, so the
/// lens shows them only when chosen, or with Track Eyes for a large face
/// ([`fit_face`]). Over the grid's small thumbnails, the lens still shows 0.5×.
const LEAST_ADAPTED: f32 = 0.5;
/// The toolbar's loupe control: its button, and its level menu naming the level
/// or, short of room, a chevron alone.
const BUTTON_WIDTH: f32 = 32.;
const LEVEL_WIDTH: f32 = 58.;
const LEVEL_NARROW_WIDTH: f32 = 22.;
pub(in crate::app) const CONTROLS_WIDTH: f32 = BUTTON_WIDTH + 1. + LEVEL_WIDTH;
pub(in crate::app) const CONTROLS_NARROW_WIDTH: f32 = BUTTON_WIDTH + 1. + LEVEL_NARROW_WIDTH;
/// The glass's diameter, in points, until the parked loupe's grip resizes it,
/// and how small and large the grip makes it.
const DIAMETER: f32 = 200.;
const LEAST_DIAMETER: f32 = 120.;
const MOST_DIAMETER: f32 = 640.;
/// How far in from the view's corner the parked loupe sits until it is first
/// moved, as the minimap does in its corner.
const HOME_MARGIN: f32 = crate::app::ui::design::space::XL;
/// Seconds the glass takes to widen when the loupe is picked up, and to narrow
/// back to its level when it is let go.
const CONTEXT_TIME: f32 = 0.09;
/// The rendered region is this much wider than the circle shows, so the pointer can
/// move a little before another render is needed.
const MARGIN: f32 = 1.6;

/// Where the lens sits and what it shows, as the magnifier's menu offers them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Mode {
    /// Follow Pointer: the glass rides beside the pointer and shows what the
    /// pointer is on, so the glass never hides it.
    Follow,
    /// Stay in Place: the loupe is parked where it was put, as Aperture's
    /// was, and shows what is under it.
    Parked,
    /// Stay in Place, Track Pointer: the loupe is parked, and shows what the
    /// pointer is on, as Aperture's Focus on Cursor did, so it can sit in a
    /// corner while the pointer looks around the photo.
    Track,
    /// Stay in Place, Track Eyes: the loupe is parked, and shows an eye of a
    /// face found in the photo ([`Eyes`]); where there is none, it tracks the
    /// pointer as [`Mode::Track`] does.
    Eyes,
}
impl Mode {
    /// In the order the menu lists them, with their names there.
    const ALL: [(Mode, &'static str); 4] = [
        (Mode::Follow, "Follow Pointer"),
        (Mode::Parked, "Stay in Place"),
        (Mode::Track, "Stay in Place, Track Pointer"),
        (Mode::Eyes, "Stay in Place, Track Eyes"),
    ];
    /// Its name in the saved session.
    fn key(self) -> &'static str {
        match self {
            Mode::Follow => "follow",
            Mode::Parked => "stay",
            Mode::Track => "track-pointer",
            Mode::Eyes => "track-eyes",
        }
    }
    /// The mode saved as `key`, if this version knows it.
    fn from_key(key: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .map(|(m, _)| m)
            .find(|m| m.key() == key)
    }
}

/// The photo views that each keep their own [`Mode`], as each serves its own
/// work: the lens may follow the pointer over the grid, track eyes while
/// culling in the Loupe and stay in place in Develop. The filmstrip has none
/// of its own: it feeds the one loupe of the view it runs under.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) enum Screen {
    #[default]
    Develop,
    Loupe,
    Compare,
    Survey,
    /// The grid, and the People view, where the magnifier isn't offered.
    Grid,
}
impl Screen {
    const COUNT: usize = 5;
    const ALL: [Screen; Self::COUNT] = [
        Screen::Develop,
        Screen::Loupe,
        Screen::Compare,
        Screen::Survey,
        Screen::Grid,
    ];
    /// Its name in the saved session.
    fn key(self) -> &'static str {
        match self {
            Screen::Develop => "develop",
            Screen::Loupe => "loupe",
            Screen::Compare => "compare",
            Screen::Survey => "survey",
            Screen::Grid => "grid",
        }
    }
}

/// What Track Eyes can show on a photo, as the view drawing it places the
/// faces found in it (see `library::people::eyes`).
#[derive(Clone, Debug, PartialEq, Default)]
pub(in crate::app) enum Eyes {
    /// Faces aren't found in this catalog, or there is no catalog: the menu
    /// offers Track Eyes greyed out.
    #[default]
    Off,
    /// Faces are found, but weren't looked up, as the loupe doesn't track
    /// eyes.
    Unread,
    /// The photo has no face this view can show, and the loupe says why; it
    /// tracks the pointer meanwhile.
    Missing(&'static str),
    /// The faces are being placed through the photo's edit: the parked loupe
    /// waits, as while the photo loads ([`Magnifier::wait`]).
    Placing,
    /// The eye to check of each face, left to right, and which is the main
    /// subject's. `photo` tells photos apart, so that the face chosen on one is
    /// kept for it.
    Found {
        photo: u64,
        at: Vec<Eye>,
        main: usize,
    },
}
/// The eye Track Eyes shows of a face, and how wide the face is, so that its
/// Auto level shows enough of the face around it ([`fit_face`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) struct Eye {
    /// Where the eye is, as fractions of the photo's place on the screen.
    pub(in crate::app) at: [f32; 2],
    /// The face's width, as a fraction of the photo's width on the screen.
    pub(in crate::app) face: f32,
    /// The face's id in the catalog. The face chosen on a photo is kept by
    /// it, as its place among the others can change when the edit flips or
    /// crops the photo.
    pub(in crate::app) id: i64,
}
impl Eyes {
    /// Whether the menu offers Track Eyes.
    fn offered(&self) -> bool {
        *self != Eyes::Off
    }
    /// The eyes placed as fractions of `from` on the screen, as fractions
    /// of `to`.
    fn moved(&self, from: Rect, to: Rect) -> Eyes {
        match self {
            Eyes::Found { photo, at, main } if from != to => Eyes::Found {
                photo: *photo,
                at: at
                    .iter()
                    .map(|eye| {
                        let p = (from.lerp_inside(Vec2::from(eye.at)) - to.min) / to.size();
                        Eye {
                            at: [p.x, p.y],
                            face: eye.face * from.width() / to.width(),
                            id: eye.id,
                        }
                    })
                    .collect(),
                main: *main,
            },
            eyes => eyes.clone(),
        }
    }
}
/// Where a preview standing in for a photo while its pixels load is on
/// the screen ([`Magnifier::stand_in`]).
#[derive(Clone, Copy, Debug)]
pub(in crate::app) struct StandInAt {
    /// Where the preview is drawn.
    pub(in crate::app) at: Rect,
    /// The part of `at` its view shows.
    pub(in crate::app) seen: Rect,
    /// Where the photo will be drawn once its pixels come: `at` but for a
    /// camera preview of the whole frame of a cropped photo, drawn past the
    /// crop and cut to it.
    pub(in crate::app) photo: Rect,
}
impl StandInAt {
    /// A preview drawn at `at` in place of the photo, of which `seen` shows.
    pub(in crate::app) fn whole(at: Rect, seen: Rect) -> Self {
        Self {
            at,
            seen,
            photo: at,
        }
    }
}

/// Whether the magnifier is shown, and at what level.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) struct Magnifier {
    pub(in crate::app) on: bool,
    /// Index into [`LEVELS`]: the level chosen, which the lens shows where it
    /// magnifies the view neither too little nor too much, at the zoom it was
    /// chosen at, or while `raise` is off.
    level: usize,
    /// The view's zoom, in screen pixels per image pixel, the level was last
    /// chosen at by the wheel or the menu: there it is shown as chosen.
    chosen_at: Option<f32>,
    /// Adapt to Zoom Changes: whether, at another zoom than the level was
    /// chosen at, the lens shows a higher level than the one chosen where that
    /// one wouldn't magnify the view [`LEAST_MAGNIFICATION`] times, and a
    /// lower one where it would magnify it more than [`MOST_MAGNIFICATION`]
    /// times. On by
    /// default; off, the lens can show the photo smaller than the view does,
    /// as Aperture's could.
    raise: bool,
    /// Where the lens sits, and what it shows, in each of [`Screen`]'s views,
    /// by its index: beside the pointer, or parked where it was put. Follow
    /// Pointer in each until another is chosen there.
    modes: [Mode; Screen::COUNT],
    /// The saved session's modes this version doesn't know, of a view it
    /// doesn't know or a mode it doesn't: written back as they were read, until
    /// a mode is chosen in that view ([`Self::to_session`]).
    kept: std::collections::BTreeMap<String, String>,
    /// A mode was chosen since the session was last saved: see
    /// [`Editor::remember_magnifier_mode`].
    chosen: bool,
    /// The view the magnifier is in, whose mode it shows and its menu sets:
    /// see [`Editor::show_magnifier_in_view`].
    screen: Screen,
    /// With Track Eyes, the level fitted to the face the parked loupe last
    /// showed ([`fit_face`]), which it shows in place of the one chosen while
    /// Adapt to Zoom Changes is on: as an index into [`LEVELS`]. None where
    /// it showed no face.
    fitted: Option<usize>,
    /// The face Track Eyes shows, of each of the last two photos it showed
    /// one of (Compare shows two), the latest first: its [`Eye::id`], chosen
    /// by the arrows on the loupe's rim. A photo with none chosen, or whose
    /// chosen face its view no longer shows, shows its main subject's.
    faces: [Option<(u64, i64)>; 2],
    /// Where on the photo the loupe parked with Track Pointer last saw the
    /// pointer, as a fraction of the photo's width and height: it keeps
    /// showing that point while the pointer is off the photo, and as the
    /// photo pans. None until the pointer has been over the photo, when it
    /// shows the photo's middle.
    track: Option<[f32; 2]>,
    /// Where Track Pointer's pointer last was on the table off the photo the
    /// loupe parked in the grid or Survey shows, in that screen, as a
    /// fraction of the photo as [`Self::track`] is, often past its edges
    /// ([`Self::track_on_table`]). Kept apart from [`Self::track`], which
    /// the views of one photo reuse, so that their loupe shows the last
    /// point on the photo rather than one off it.
    table_track: Option<(Screen, [f32; 2])>,
    /// The backdrops the views of one photo drew around them, in which pass
    /// and where ([`Self::note_backdrop`]): Develop's, and its Reference
    /// View's beside it.
    backdrops: Vec<(u64, Rect, Color32)>,
    /// The parked loupe's glass's centre, as a fraction of the view's width
    /// and height: it stays where it was put as the photo pans and zooms under
    /// it, so it is never lost off screen, and keeps its place as the window
    /// is resized. In a bottom corner of the view until it is first moved;
    /// see [`home`].
    at: Option<[f32; 2]>,
    /// The glass's diameter in points, as the parked loupe's grip last left
    /// it, in either mode.
    diameter: f32,
    /// Wheel notches scrolled towards the next level.
    wheel: f32,
    /// Turned on since the photo views last drew: the cue waits a frame, until
    /// they have shown whether the lens is out under the pointer.
    fresh: bool,
    /// The view's zoom, in screen pixels per image pixel, the lens was last
    /// placed over: the parked loupe names the level it showed there while
    /// the next photo loads ([`Self::wait`]).
    view: Option<f32>,
    /// The long edge, in image pixels, of the last photo the lens showed
    /// whose size was known ([`Self::note_size`]): the next photo is taken
    /// to be as large until its own size is known, as photos stepped through
    /// mostly come from one camera.
    long: Option<u32>,
    /// The long edge the catalog records for a photo, by its id and file, as
    /// last looked up and when ([`Self::guess_long`]), so it is looked up
    /// once per photo rather than every frame while the photo loads. The
    /// file tells apart photos of one id in two catalogs.
    recorded: Option<(
        crate::catalog::PhotoId,
        std::path::PathBuf,
        Option<u32>,
        std::time::Instant,
    )>,
}
impl Default for Magnifier {
    fn default() -> Self {
        Self {
            on: false,
            level: FIRST_LEVEL,
            chosen_at: None,
            fitted: None,
            raise: true,
            modes: [Mode::Follow; Screen::COUNT],
            kept: Default::default(),
            chosen: false,
            screen: Screen::Develop,
            faces: [None; 2],
            track: None,
            table_track: None,
            backdrops: Vec::new(),
            at: None,
            diameter: DIAMETER,
            wheel: 0.,
            fresh: false,
            view: None,
            long: None,
            recorded: None,
        }
    }
}
impl Magnifier {
    #[cfg(test)]
    pub(in crate::app) fn set_raise(&mut self, raise: bool) {
        self.raise = raise;
    }
    /// Chooses `level`, one of [`LEVELS`], as the menu does at no zoom in
    /// particular.
    #[cfg(test)]
    pub(in crate::app) fn set_level(&mut self, level: f32) {
        self.level = LEVELS
            .iter()
            .position(|(l, _)| *l == level)
            .expect("a level the menu offers");
    }
    /// Sets `mode` in every view, as choosing it in each would.
    #[cfg(test)]
    pub(in crate::app) fn set_mode(&mut self, mode: Mode) {
        self.modes = [mode; Screen::COUNT];
    }
    /// Parks the loupe's glass `at` this fraction of its view, as dragging
    /// it there does.
    #[cfg(test)]
    pub(in crate::app) fn park_at(&mut self, at: [f32; 2]) {
        self.at = Some(at);
    }
    /// Shows the mode chosen in `screen`, the view the magnifier is now in.
    pub(in crate::app) fn show_in(&mut self, screen: Screen) {
        self.screen = screen;
    }
    /// Chooses `mode` in the view the magnifier is in, as its menu does; the
    /// other views keep theirs.
    pub(in crate::app) fn choose_mode(&mut self, mode: Mode) {
        self.modes[self.screen as usize] = mode;
        self.kept.remove(self.screen.key());
        self.chosen = true;
    }
    /// The magnifier as the session saved it: each view in the mode saved for
    /// it, or following the pointer.
    pub(in crate::app) fn from_session(saved: &std::collections::BTreeMap<String, String>) -> Self {
        let mut magnifier = Self::default();
        for (view, mode) in saved {
            let known = Screen::ALL.into_iter().find(|s| s.key() == view);
            match (known, Mode::from_key(mode)) {
                (Some(screen), Some(mode)) => magnifier.modes[screen as usize] = mode,
                _ => {
                    magnifier.kept.insert(view.clone(), mode.clone());
                }
            }
        }
        magnifier
    }
    /// The modes to save in the session: each view's that doesn't follow the
    /// pointer, and those read that this version doesn't know.
    pub(in crate::app) fn to_session(&self) -> std::collections::BTreeMap<String, String> {
        let mut saved = self.kept.clone();
        for screen in Screen::ALL {
            let mode = self.modes[screen as usize];
            if mode != Mode::Follow && !saved.contains_key(screen.key()) {
                saved.insert(screen.key().to_owned(), mode.key().to_owned());
            }
        }
        saved
    }
    /// The mode chosen in the view the magnifier is in.
    fn mode(&self) -> Mode {
        self.modes[self.screen as usize]
    }
    /// Whether the lens follows the pointer, rather than being parked.
    pub(in crate::app) fn follows(&self) -> bool {
        self.mode() == Mode::Follow
    }
    /// Whether the loupe shows the eyes of the faces in the photo, which its
    /// views then look up for it ([`Eyes::Found`]).
    pub(in crate::app) fn tracks_eyes(&self) -> bool {
        self.mode() == Mode::Eyes
    }
    /// Whether the parked loupe shows what the pointer is on, with Track
    /// Pointer.
    pub(in crate::app) fn tracks_pointer(&self) -> bool {
        self.mode() == Mode::Track
    }
    /// Whether the parked loupe shows what is under its own glass, with Stay
    /// in Place alone, rather than what the pointer or an eye is on.
    pub(in crate::app) fn shows_under_glass(&self) -> bool {
        self.mode() == Mode::Parked
    }
    /// The face Track Eyes shows of the faces `eyes`: the one chosen on its
    /// photo, or else its main subject's, as an index into them, and where its
    /// eye is. None when there is none.
    fn face(&self, eyes: &Eyes) -> Option<(usize, Eye)> {
        let Eyes::Found { photo, at, main } = eyes else {
            return None;
        };
        let chosen = self.faces.iter().flatten().find(|(p, _)| p == photo);
        let index = chosen
            .and_then(|(_, id)| at.iter().position(|eye| eye.id == *id))
            .unwrap_or(*main);
        Some((index, *at.get(index)?))
    }
    /// Shows the face `by` steps from the one shown, of the faces `eyes`,
    /// round from the last to the first, and keeps it for their photo.
    fn step_face(&mut self, eyes: &Eyes, by: isize) {
        let (Eyes::Found { photo, at, .. }, Some((index, _))) = (eyes, self.face(eyes)) else {
            return;
        };
        let index = (index as isize + by).rem_euclid(at.len() as isize) as usize;
        if self.faces[0].is_none_or(|(p, _)| p != *photo) {
            self.faces[1] = self.faces[0];
        }
        self.faces[0] = Some((*photo, at[index].id));
    }
    /// The level the lens shows over a view drawn at `view` screen pixels per
    /// image pixel.
    pub(in crate::app) fn level(&self, view: f32) -> f32 {
        LEVELS[self.shown(view)].0
    }
    /// The level the lens `placed` shows over a view drawn at `view`: with
    /// Track Eyes, fitted to the face it shows, which each of Compare's two
    /// loupes fits to its own.
    pub(in crate::app) fn level_of(&self, placed: &Placed, view: f32) -> f32 {
        match placed.fitted.filter(|_| self.adapts(view)) {
            Some(fitted) => LEVELS[fitted].0,
            None => self.level(view),
        }
    }
    /// Index into [`LEVELS`] of the level the lens shows at `view`: the one
    /// chosen, or while `raise` is on, the nearest to it that magnifies the
    /// view neither too little nor too much, or with Track Eyes on a face,
    /// the one fitted to it.
    fn shown(&self, view: f32) -> usize {
        match self.fitted_at(view) {
            Some(fitted) => fitted,
            None if self.adapts(view) => self.level.min(most(view)).max(least(view)),
            None => self.level,
        }
    }
    /// The level fitted to the face Track Eyes last showed, while it shows in
    /// place of the one chosen at `view`.
    fn fitted_at(&self, view: f32) -> Option<usize> {
        self.fitted
            .filter(|_| self.mode() == Mode::Eyes && self.adapts(view))
    }
    /// Whether Adapt to Zoom Changes sets the level at `view`: while it is on,
    /// except at the zoom the level was chosen at.
    fn adapts(&self, view: f32) -> bool {
        // Within 1%: the toolbar and the lens measure the view's zoom apart.
        let chosen_here = self
            .chosen_at
            .is_some_and(|at| (at - view).abs() <= at.abs() * 0.01);
        self.raise && !chosen_here
    }
    /// Chooses the level at `index` at the view's zoom `view`: it shows there,
    /// even where Adapt to Zoom Changes would show another, until the zoom
    /// changes.
    fn choose(&mut self, index: usize, view: f32) {
        self.level = index;
        self.chosen_at = Some(view);
    }
    /// The wheel over the lens this frame steps the level it shows at `view`.
    pub(in crate::app) fn read_wheel(&mut self, ui: &egui::Ui, view: f32) {
        let lines: f32 = ui
            .input(crate::app::develop::tools::brush_scroll::Scroll::read)
            .iter()
            .map(|s| s.lines)
            .sum();
        if lines != 0. {
            self.scroll(lines, view);
        }
    }
    /// A wheel scroll of `lines` notches at `view`: a whole notch either way
    /// chooses the level next to the one shown.
    fn scroll(&mut self, lines: f32, view: f32) {
        self.wheel += lines;
        let shown = self.shown(view);
        if self.wheel >= 1. {
            self.choose((shown + 1).min(LEVELS.len() - 1), view);
            self.wheel = 0.;
        } else if self.wheel <= -1. {
            self.choose(shown.saturating_sub(1), view);
            self.wheel = 0.;
        }
    }
    /// The parked glass's radius in `view`: the diameter set, or less where
    /// the view is too small to hold the loupe. The lens that follows the
    /// pointer is drawn over everything, and keeps its size.
    fn parked_radius(&self, view: Rect) -> f32 {
        let room = view.width().min(view.height()) - 2. * BEZEL;
        self.diameter.min(room).max(2. * BEZEL) / 2.
    }
    /// Notes `size`, in image pixels, as the size of the photo the lens
    /// shows: the next photo is taken to be as large until its own size is
    /// known ([`Self::guess_long`]).
    pub(in crate::app) fn note_size(&mut self, size: [u32; 2]) {
        self.long = Some(size[0].max(size[1])).filter(|l| *l > 0);
    }
    /// Notes `fill`, the backdrop chosen for the view of one photo that
    /// `ui` drew in `area` this pass (Develop and its Reference View, the
    /// Library's Loupe): a glass
    /// aimed there shows it past the photo's edges, as the view does,
    /// rather than the theme's.
    pub(in crate::app) fn note_backdrop(&mut self, ui: &egui::Ui, area: Rect, fill: Color32) {
        let pass = ui.ctx().cumulative_pass_nr();
        self.backdrops.retain(|(drawn, ..)| *drawn == pass);
        self.backdrops.push((pass, area, fill));
    }
    /// The backdrop noted this pass where the glass aims at `aim`, if any.
    fn backdrop_at(&self, ui: &egui::Ui, aim: Pos2) -> Option<Color32> {
        let pass = ui.ctx().cumulative_pass_nr();
        self.backdrops
            .iter()
            .find(|(drawn, area, _)| *drawn == pass && area.contains(aim))
            .map(|(_, _, fill)| *fill)
    }
    /// The long edge the photo `id`, of the file at `path`, is taken to have
    /// while its size is unknown: the one the catalog records for it, which
    /// `recorded` looks up once per photo, else the last photo's
    /// ([`Self::note_size`]). A photo the catalog has no size for is looked
    /// up again every [`RECHECK_RECORDED`], as its size is saved once its
    /// file is read.
    pub(in crate::app) fn guess_long(
        &mut self,
        id: crate::catalog::PhotoId,
        path: &std::path::Path,
        recorded: impl FnOnce() -> Option<u32>,
    ) -> Option<u32> {
        self.guess_long_at(id, path, recorded, std::time::Instant::now())
    }
    fn guess_long_at(
        &mut self,
        id: crate::catalog::PhotoId,
        path: &std::path::Path,
        recorded: impl FnOnce() -> Option<u32>,
        now: std::time::Instant,
    ) -> Option<u32> {
        let long = match &self.recorded {
            Some((was, at, long, when))
                if *was == id
                    && at == path
                    && (long.is_some() || now.duration_since(*when) < RECHECK_RECORDED) =>
            {
                *long
            }
            _ => {
                let long = recorded().filter(|l| *l > 0);
                self.recorded = Some((id, path.to_path_buf(), long, now));
                long
            }
        };
        long.or(self.long)
    }
    /// The parked loupe in `room` over a stand-in for a photo while its own
    /// pixels load: the preview `texture` drawn where `drawn` says,
    /// enlarged in the glass as though the preview were `size` pixels (a
    /// guess, by [`stand_in_size`]), so the glass shows the photo softly at
    /// once and sharpens when its pixels come in, rather than going blank.
    /// Nothing is read at that size. Track Pointer's point is kept on the
    /// photo, where it stays as the photo's pixels replace the preview.
    /// With Track Eyes it shows an eye of `eyes`, placed as fractions of
    /// the preview; while they are still being placed ([`Eyes::Placing`])
    /// it waits, empty, rather than show another part of the photo first.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn stand_in(
        &mut self,
        ui: &egui::Ui,
        texture: egui::TextureId,
        drawn: StandInAt,
        size: [u32; 2],
        room: Rect,
        minimap: Corner,
        eyes: &Eyes,
    ) -> Option<Placed> {
        if *eyes == Eyes::Placing {
            return self.wait(ui, room, minimap, true);
        }
        let StandInAt { at, seen, photo } = drawn;
        let scale = view_scale(at, size, ui.ctx().pixels_per_point());
        // Not under a menu or while something is dragged.
        let hover = ui.ctx().pointer_hover_pos().filter(|p| {
            seen.contains(*p) && ui.rect_contains_pointer(seen) && ui.ctx().dragged_id().is_none()
        });
        let eyes = eyes.moved(at, photo);
        let placed = self.place(ui, hover, photo, room, scale, minimap, &eyes)?;
        let level = self.level_of(&placed, scale);
        let lens = placed.lens(at, size, level, ui.ctx().pixels_per_point());
        match lens.map(|lens| lens.seen_in(at, seen, size)) {
            Some(lens) => paint_lens(ui, &lens, None, Some(texture), size),
            None => paint_waiting(ui, &placed, level, None),
        }
        Some(placed)
    }
    /// Notes `scale`, in screen pixels per image pixel, as the zoom of the
    /// photos the parked loupe is over where it has none to show, so that
    /// it names the level the toolbar does ([`Self::wait`]).
    pub(in crate::app) fn over_scale(&mut self, scale: f32) {
        self.view = Some(scale);
    }
    /// Where the parked loupe's glass is centred in `view`, as it was last
    /// left, or clear of the `minimap`'s corner until it is first moved. A
    /// view of many photos picks the one under it by this before drawing it.
    pub(in crate::app) fn parked_centre(&self, view: Rect, minimap: Corner) -> Pos2 {
        let at = self.at.map(|[x, y]| view.lerp_inside(Vec2::new(x, y)));
        let at = at.unwrap_or_else(|| home(view, self.parked_radius(view), minimap));
        view.clamp(at)
    }
    /// Where the lens is this frame over the photo at `photo`, in the photo
    /// view's visible area `view`, drawn at `scale` screen pixels per image
    /// pixel: under the pointer at `hover` while it follows it, when that is
    /// over the photo, or else parked, clear of the `minimap`'s corner until
    /// it is first moved, showing with Track Eyes one of `eyes`. The wheel
    /// over it steps its level.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn place(
        &mut self,
        ui: &egui::Ui,
        hover: Option<Pos2>,
        photo: Rect,
        view: Rect,
        scale: f32,
        minimap: Corner,
        eyes: &Eyes,
    ) -> Option<Placed> {
        self.view = Some(scale);
        if self.follows() {
            return self.under_pointer(ui, hover, photo, view, scale, true);
        }
        let id = egui::Id::new("magnifier-parked");
        Some(self.parked(ui, id, hover, None, photo, view, scale, minimap, eyes, None))
    }
    /// As [`Self::place`] over a view of one photo, Develop's or the
    /// Loupe's, whose `canvas` around the photo is the table it lies on: the
    /// lens that follows the pointer shows wherever the pointer is on the
    /// canvas, past the photo's edges too, as the parked loupe does, rather
    /// than vanishing as the pointer leaves the photo. Its glass shows what
    /// is under it ([`Placed::lens_on_table`]).
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn place_on_canvas(
        &mut self,
        ui: &egui::Ui,
        hover: Option<Pos2>,
        photo: Rect,
        canvas: Rect,
        scale: f32,
        minimap: Corner,
        eyes: &Eyes,
    ) -> Option<Placed> {
        if self.follows() {
            self.view = Some(scale);
            return self.under_pointer(ui, hover, canvas, canvas, scale, true);
        }
        self.place(ui, hover, photo, canvas, scale, minimap, eyes)
    }
    /// As [`Self::place`] for the parked loupe, showing the point `shows` of
    /// the photo at `photo` rather than what is under it or what the pointer
    /// was last on: the point the pointer is on in the filmstrip, of the
    /// photo the view shows or of another, whose thumbnail feeds the one
    /// loupe rather than opening another. With Track Eyes it shows an eye of
    /// `eyes`, where it has one. `scale` is that photo's zoom where it is
    /// shown; the level is the one the loupe showed over the view.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn place_showing(
        &mut self,
        ui: &egui::Ui,
        shows: Pos2,
        photo: Rect,
        view: Rect,
        scale: f32,
        minimap: Corner,
        eyes: &Eyes,
    ) -> Placed {
        let id = egui::Id::new("magnifier-parked");
        self.parked(
            ui,
            id,
            None,
            Some(shows),
            photo,
            view,
            scale,
            minimap,
            eyes,
            None,
        )
    }
    /// The level the loupe `placed` by [`Self::place_showing`] shows: the
    /// one it showed over the view it is parked in, or with Track Eyes,
    /// fitted to the face it shows.
    pub(in crate::app) fn level_showing(&self, placed: &Placed, scale: f32) -> f32 {
        self.level_of(placed, self.view.unwrap_or(scale))
    }
    /// The parked loupe in `view` while the photo under it loads, and there is
    /// nothing yet to magnify or no size to magnify it by: it stays where it
    /// is, as the app's controls do, and only its glass waits, empty. It
    /// takes the pointer as it always does, to be moved, resized
    /// or have its menu opened, and names the level it last showed. Its menu
    /// offers Track Eyes when `people`, the catalog finding people in the
    /// photo. Where it is drawn; nothing for the lens that follows the
    /// pointer, which shows the table by [`Self::table_beside_pointer`].
    pub(in crate::app) fn wait(
        &mut self,
        ui: &egui::Ui,
        view: Rect,
        minimap: Corner,
        people: bool,
    ) -> Option<Placed> {
        self.empty_glass(ui, view, minimap, people, None, None)
    }
    /// The parked loupe in `view` over no photo it can show, in the grid or
    /// Survey, as [`Self::empty`] but showing the `table` under its glass:
    /// the photos the view drew there and the backdrop between them, at its
    /// level for the photo it last showed, whose zoom
    /// ([`Self::over_scale`]) it keeps; the level is read after the wheel
    /// or the menu has set it this frame. Without that zoom, its glass is
    /// empty. It shows the table under it, or with `aim` (Track Pointer's
    /// pointer on the table), there.
    pub(in crate::app) fn over_table(
        &mut self,
        ui: &egui::Ui,
        view: Rect,
        minimap: Corner,
        people: bool,
        table: &[Table],
        aim: Option<Pos2>,
    ) -> Option<Placed> {
        self.empty_glass(ui, view, minimap, people, Some(table), aim)
    }
    /// Track Pointer's point with the pointer at `at` on the table, off the
    /// photo drawn at `photo` that the parked loupe shows: the glass follows
    /// the pointer past the photo's edge onto the table, as over the photo,
    /// rather than stopping where the pointer left it.
    pub(in crate::app) fn track_on_table(&mut self, ui: &egui::Ui, at: Pos2, photo: Rect) {
        let p = (at - photo.min) / photo.size();
        if p.x.is_finite() && p.y.is_finite() {
            self.table_track = Some((self.screen, [p.x, p.y]));
        }
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    }
    /// Track Pointer's last point around the photo drawn at `photo`, as the
    /// parked loupe aims with the pointer on none: where
    /// [`Self::track_on_table`] kept it in this screen, else the last point
    /// on a photo, else the photo's middle.
    pub(in crate::app) fn last_point(&self, photo: Rect) -> Pos2 {
        let on_table = self.table_track.filter(|(s, _)| *s == self.screen);
        let [x, y] = on_table
            .map(|(_, t)| t)
            .or(self.track)
            .unwrap_or([0.5, 0.5]);
        photo.lerp_inside(Vec2::new(x, y))
    }
    /// Forgets Track Pointer's point on the table beside the photo the
    /// parked loupe showed ([`Self::track_on_table`]), as another photo is
    /// made active: it shows the last point the pointer had on a photo.
    pub(in crate::app) fn leave_table(&mut self) {
        self.table_track = None;
    }
    /// The parked loupe in `view` with an empty glass, as [`Self::wait`]:
    /// over a photo in the filmstrip it has nothing of to show, as one
    /// offline, or in the grid over no photo.
    pub(in crate::app) fn empty(
        &mut self,
        ui: &egui::Ui,
        view: Rect,
        minimap: Corner,
        people: bool,
    ) -> Option<Placed> {
        self.empty_glass(ui, view, minimap, people, None, None)
    }
    fn empty_glass(
        &mut self,
        ui: &egui::Ui,
        view: Rect,
        minimap: Corner,
        people: bool,
        table: Option<&[Table]>,
        aim: Option<Pos2>,
    ) -> Option<Placed> {
        if self.follows() {
            return None;
        }
        let scale = self.view.unwrap_or(1.);
        // With no face to fit, the loupe would forget the level fitted to the
        // last photo's, and name another until the next photo's is in.
        let fitted = self.fitted;
        let mut placed = self.parked(
            ui,
            egui::Id::new("magnifier-parked"),
            None,
            None,
            Rect::NOTHING,
            view,
            scale,
            minimap,
            if people { &Eyes::Unread } else { &Eyes::Off },
            table,
        );
        self.fitted = fitted;
        if let Some(aim) = aim {
            placed.aim = aim;
        }
        // After placing it, which reads the wheel and the menu.
        let level = self.level(scale);
        let zoom = Some(level / scale).filter(|z| z.is_finite() && *z > 0.);
        let table = table.zip(zoom);
        paint_waiting(ui, &placed, level, table);
        Some(placed)
    }
    /// The lens beside the pointer at `hover`, showing what it is on, when
    /// that is over the photo at `photo` in its visible `view`, whatever the
    /// mode. Its glass sits above and to the right of the pointer, or where
    /// the window hasn't room there, on another side ([`side`]), and slides
    /// round the pointer to it. With `wheel`, the wheel over the photo steps
    /// its level.
    pub(in crate::app) fn under_pointer(
        &mut self,
        ui: &egui::Ui,
        hover: Option<Pos2>,
        photo: Rect,
        view: Rect,
        scale: f32,
        wheel: bool,
    ) -> Option<Placed> {
        let aim = hover.filter(|p| photo.contains(*p) && view.contains(*p))?;
        if wheel {
            self.read_wheel(ui, scale);
        }
        Some(self.beside_pointer(ui, aim))
    }
    /// The lens that follows the pointer at `hover` while that is in
    /// `area`, a view of photos shown small, but not on one it can show:
    /// between them, or on one it has nothing of to show yet or at all. Its
    /// glass stays beside the pointer, so that it doesn't vanish between one
    /// photo and the next, and shows the `table` under it: the photos the
    /// views drew there, at `zoom` times their size on screen, the zoom of
    /// the last photo it showed, and the backdrop between them. Before it
    /// has shown one, its glass is empty. Where it is drawn; nothing while
    /// the loupe is parked, or with the pointer outside `area`.
    pub(in crate::app) fn table_beside_pointer(
        &mut self,
        ui: &egui::Ui,
        hover: Option<Pos2>,
        area: Rect,
        table: &[Table],
        zoom: Option<f32>,
    ) -> Option<Placed> {
        if !self.follows() {
            return None;
        }
        let aim = hover.filter(|p| area.contains(*p))?;
        let placed = self
            .beside_pointer(ui, aim)
            .kept_in(ui.ctx().content_rect());
        let level = self.level(self.view.unwrap_or(1.));
        paint_waiting(ui, &placed, level, zoom.map(|zoom| (table, zoom)));
        Some(placed)
    }
    /// The lens beside the pointer `aim`, on the side the window has room
    /// on, sliding round the pointer to it.
    fn beside_pointer(&self, ui: &egui::Ui, aim: Pos2) -> Placed {
        let radius = self.diameter / 2.;
        let ctx = ui.ctx();
        let target = side(aim, radius, ctx.content_rect());
        // Unwound to the turn nearest where the glass is, so it goes the
        // short way round, never across the pointer.
        let id = egui::Id::new("magnifier-side");
        let target = match ctx.data(|d| d.get_temp::<f32>(id.with("at"))) {
            Some(at) => {
                target + std::f32::consts::TAU * ((at - target) / std::f32::consts::TAU).round()
            }
            None => target,
        };
        let angle = ctx.animate_value_with_time(id, target, SIDE_TIME);
        ctx.data_mut(|d| d.insert_temp(id.with("at"), angle));
        Placed {
            centre: aim + beside(angle, radius),
            aim,
            radius,
            context: 1.,
            clear: 0.,
            parked: None,
            badge_hot: false,
            faces: None,
            fitted: None,
            off_photo: false,
            backdrop: self.backdrop_at(ui, aim),
        }
    }
    /// The parked loupe, in `view`, its centre anywhere in it, over the photo
    /// or the backdrop around it, and the rest of it free to hang off the
    /// view's edges, so that it reaches the photo's edges at any zoom. It
    /// takes the pointer over its body and faces tab, to move it, over its
    /// grip, to resize it, and over its level, to open the magnifier's menu,
    /// so a click, drag or wheel on it never reaches the photo under it;
    /// around it the photo view works as it does without it. The wheel over
    /// any of it steps its level. With Track Pointer it shows what the pointer
    /// at `hover` is on while that is over the photo at `photo` and not over
    /// the loupe, and otherwise the point it last showed. With Track Eyes it
    /// shows the eye of one of `eyes`, and the arrows on its rim step to the
    /// next; where there is none, it tracks the pointer, and its rim says why.
    /// With `shows`, it shows that point of the photo in place of any but an
    /// eye.
    ///
    /// Left in place where zoomed in it would show none of a photo, of those
    /// on the `table` (between the grid's photos), or beside the photo at
    /// `photo`, Stay in Place has nothing to magnify: it stays as it is while
    /// held, open to the view's zoom, its ring dimmed, and only zooms in
    /// once put down where some of a photo comes inside its ring.
    #[allow(clippy::too_many_arguments)]
    fn parked(
        &mut self,
        ui: &egui::Ui,
        id: egui::Id,
        hover: Option<Pos2>,
        shows: Option<Pos2>,
        photo: Rect,
        view: Rect,
        scale: f32,
        minimap: Corner,
        eyes: &Eyes,
        table: Option<&[Table]>,
    ) -> Placed {
        let mut radius = self.parked_radius(view);
        let mut centre = self.parked_centre(view, minimap);
        let parts = Parts::new(centre, radius);
        let sense = egui::Sense::click_and_drag();
        // Only what is in view takes the pointer.
        let interact = |r: Rect, id, sense| ui.interact(r.intersect(view), id, sense);
        let body = parts
            .body
            .iter()
            .enumerate()
            .map(|(i, r)| interact(*r, id.with(i), sense))
            .reduce(|a, b| a.union(b))
            .expect("the body has parts");
        // The faces tab, as last drawn, is part of the body too: it stands
        // half clear of the rest. Where none is drawn now, as over no photo,
        // the last one no longer takes the pointer.
        let said = (self.mode() == Mode::Eyes && photo.is_positive())
            .then(|| self.faces_said(eyes))
            .flatten();
        let tab = said
            .as_ref()
            .and_then(|_| ui.ctx().read_response(id.with("faces")));
        let body = match tab {
            Some(tab) => body.union(tab),
            None => body,
        };
        // Over the body, so they take the pointer there first.
        let grip = interact(parts.grip, id.with("grip"), egui::Sense::drag());
        let badge = interact(parts.badge, id.with("level"), egui::Sense::click());
        let badge = crate::app::ui::widgets::named(badge, "Magnifier level");
        if body.dragged() {
            centre += body.drag_delta();
        }
        if grip.dragged() {
            // The grip follows the pointer, as a window's corner does: the
            // loupe grows from its top left.
            let d = grip.drag_delta();
            let room = view.width().min(view.height()) - 2. * BEZEL;
            let most = MOST_DIAMETER.min(room).max(LEAST_DIAMETER);
            let diameter = (2. * radius + (d.x + d.y) / 2.).clamp(LEAST_DIAMETER, most);
            centre += Vec2::splat(diameter / 2. - radius);
            radius = diameter / 2.;
            self.diameter = diameter;
        }
        if body.dragged() || grip.dragged() {
            centre = view.clamp(centre);
            let at = (centre - view.min) / view.size();
            self.at = Some([at.x, at.y]);
        }
        if body.hovered() || grip.hovered() || badge.hovered() {
            self.read_wheel(ui, scale);
        }
        egui::Popup::menu(&badge).show(|ui| {
            self.menu(ui, scale, eyes.offered());
        });
        let faces = said.map(|said| self.faces_tab(ui, id, centre, radius, view, eyes, said));
        let cursor = if grip.hovered() || grip.dragged() {
            Some(egui::CursorIcon::ResizeNwSe)
        } else if body.dragged() {
            Some(egui::CursorIcon::Grabbing)
        } else if body.hovered() {
            Some(egui::CursorIcon::Grab)
        } else {
            None
        };
        if let Some(cursor) = cursor {
            ui.ctx().set_cursor_icon(cursor);
        }
        let eye = (self.mode() == Mode::Eyes)
            .then(|| self.face(eyes))
            .flatten();
        let fitted = eye.map(|(_, eye)| fit_face(eye.face * photo.width(), 2. * radius, scale));
        self.fitted = fitted;
        // Track Eyes with no eye to show tracks the pointer.
        let tracks = self.mode() == Mode::Track || (self.mode() == Mode::Eyes && eye.is_none());
        // On the loupe, or moving it, the pointer is not looking at the photo.
        let on_tab = faces.as_ref().is_some_and(|f| f.hovered);
        let on_loupe = on_tab
            || [&body, &grip, &badge]
                .iter()
                .any(|r| r.hovered() || r.dragged());
        if tracks
            && !on_loupe
            && let Some(p) = hover.filter(|p| photo.contains(*p) && view.contains(*p))
        {
            let at = (p - photo.min) / photo.size();
            self.track = Some([at.x, at.y]);
            self.table_track = None;
            // As the lens beside the pointer does: the pointer marks the
            // very point the glass shows.
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        let aim = if let Some((_, Eye { at: [x, y], .. })) = eye {
            photo.lerp_inside(Vec2::new(x, y))
        } else if let Some(shows) = shows {
            // As the lens beside the pointer does.
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            shows
        } else if tracks {
            self.last_point(photo)
        } else {
            centre
        };
        // Held, or left with nothing to magnify, the glass widens to show
        // where it is going, as far as the view's own zoom, where it is clear;
        // tracking the pointer or an eye, it shows that point wherever it goes.
        // A lens showing the photo smaller than the view, as it can with Adapt
        // to Zoom Changes off, has nothing to open to, nor has one over no
        // view whose zoom is known yet.
        let open = Some(self.level(scale) / scale)
            .filter(|o| o.is_finite())
            .unwrap_or(1.);
        // What the glass would show zoomed in: its ring, on the screen.
        let reach = radius / open.max(1.);
        let parked = self.mode() == Mode::Parked && shows.is_none();
        let off_photo = parked
            && match table {
                Some(table) => !photo_within(ui.ctx(), table, centre, reach),
                None => photo.is_positive() && photo.distance_sq_to_pos(centre) >= reach * reach,
            };
        let held = ui.ctx().animate_bool_with_time(
            id.with("held"),
            parked && (body.dragged() || off_photo),
            CONTEXT_TIME,
        );
        let held = if open > 1. { held } else { 0. };
        Placed {
            centre,
            aim,
            radius,
            context: 1. + (open - 1.) * held,
            clear: held,
            parked: Some(view),
            badge_hot: badge.hovered(),
            faces,
            fitted,
            off_photo,
            backdrop: self.backdrop_at(ui, aim),
        }
    }
    /// What the faces tab says of `eyes`, and whether it has arrows to step
    /// from face to face: with more than one face, which one the glass shows
    /// ("2 of 3"); with none, why not. None, for no tab, over a photo's one
    /// face, which the glass shows, and until its faces are known.
    fn faces_said(&self, eyes: &Eyes) -> Option<(String, bool)> {
        match (eyes, self.face(eyes)) {
            (Eyes::Found { at, .. }, Some((index, _))) if at.len() > 1 => {
                Some((format!("{} of {}", index + 1, at.len()), true))
            }
            (Eyes::Found { .. } | Eyes::Unread | Eyes::Placing, _) => None,
            (Eyes::Missing(why), _) => Some(((*why).to_owned(), false)),
            (Eyes::Off, _) => Some(("Finding people is off".to_owned(), false)),
        }
    }
    /// The tab on the top of the parked loupe's rim with Track Eyes, for a
    /// glass of `radius` at `centre` in `view`: what it says of `eyes`
    /// ([`Self::faces_said`]), between arrows that step to the face before and
    /// after, left to right, when it has them.
    #[allow(clippy::too_many_arguments)]
    fn faces_tab(
        &mut self,
        ui: &egui::Ui,
        id: egui::Id,
        centre: Pos2,
        radius: f32,
        view: Rect,
        eyes: &Eyes,
        (said, steps): (String, bool),
    ) -> FacesTab {
        let mut tab = FacesTab {
            rect: Rect::NOTHING,
            said,
            steps,
            hot: None,
            hovered: false,
        };
        let galley = ui.painter().layout_no_wrap(
            tab.said.clone(),
            egui::FontId::proportional(text::SMALL),
            Color32::WHITE,
        );
        // The person's icon and the words, between the arrows when it has them.
        let inner = TAB_ICON + TAB_GAP + galley.size().x;
        let arrows = if steps { 2. * TAB_ARROW } else { TAB_PAD };
        let width = inner + 2. * arrows;
        let top = centre.y - radius - BEZEL - TAB_HEIGHT / 2.;
        tab.rect = Rect::from_center_size(
            Pos2::new(centre.x, top + TAB_HEIGHT / 2.),
            Vec2::new(width, TAB_HEIGHT),
        );
        let whole = ui.interact(
            tab.rect.intersect(view),
            id.with("faces"),
            egui::Sense::click_and_drag(),
        );
        tab.hovered = whole.hovered();
        if steps {
            let (left, right) = tab.arrows();
            for (rect, by, name) in [(left, -1, "Previous face"), (right, 1, "Next face")] {
                let arrow = ui.interact(rect.intersect(view), id.with(name), egui::Sense::click());
                let arrow = crate::app::ui::widgets::named(arrow, name);
                arrow.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name)
                });
                if arrow.hovered() {
                    tab.hot = Some(by);
                    tab.hovered = true;
                }
                if arrow.on_hover_text(name).clicked() {
                    self.step_face(eyes, by);
                    if let Some((said, _)) = self.faces_said(eyes) {
                        tab.said = said;
                    }
                }
            }
        } else {
            whole.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &tab.said)
            });
        }
        tab
    }
    /// The magnifier's menu, as the toolbar's level drop-down and the parked
    /// loupe's level open it, over a view drawn at `view` screen pixels per
    /// image pixel: its levels, Adapt to Zoom Changes and its modes ([`Mode`]).
    /// True when a level or a mode was chosen, which shows the magnifier.
    fn menu(&mut self, ui: &mut egui::Ui, view: f32, eyes: bool) -> bool {
        use crate::app::ui::widgets::{menu_item, menu_separator, menu_width};
        menu_width(ui, 0.);
        ui.spacing_mut().item_spacing.y = 0.;
        let shown = self.shown(view);
        let raised = shown != self.level;
        let mut chosen = false;
        // The level chosen is checked; the one Adapt to Zoom Changes shows in
        // its place says so.
        for (i, (_, name)) in LEVELS.iter().enumerate() {
            let auto = if raised && i == shown { "Auto" } else { "" };
            if menu_item(ui, name, auto, true, i == self.level) {
                self.choose(i, view);
                chosen = true;
                ui.close();
            }
        }
        menu_separator(ui);
        // Stays open, so the levels above show what it changes.
        if menu_item(ui, "Adapt to Zoom Changes", "", true, self.raise) {
            self.raise = !self.raise;
        }
        menu_separator(ui);
        for (mode, name) in Mode::ALL {
            // Without faces found, it says what it needs, beside it rather than
            // only in a tip.
            let offered = mode != Mode::Eyes || eyes;
            let needs = if offered { "" } else { "Needs People" };
            if menu_item(ui, name, needs, offered, self.mode() == mode) {
                self.choose_mode(mode);
                chosen = true;
                ui.close();
            }
        }
        chosen
    }
}

/// Where a parked loupe whose glass has `radius` sits in `view` until it is
/// first moved: in the bottom right corner, out of the way of the photo's
/// middle, or the bottom left when the minimap's corner is the bottom right,
/// as it is by default. By the minimap's corner rather than whether it is
/// shown, so the loupe doesn't change sides as the view zooms.
fn home(view: Rect, radius: f32, minimap: Corner) -> Pos2 {
    let inset = radius + BEZEL + HOME_MARGIN;
    let y = view.bottom() - inset;
    if minimap == Corner::BottomRight {
        Pos2::new(view.left() + inset, y)
    } else {
        Pos2::new(view.right() - inset, y)
    }
}

/// How far the glass beside the pointer keeps clear of it, in points, past
/// the square a crosshair pointer reaches across, [`POINTER`] each way.
const CLEARANCE: f32 = crate::app::ui::design::space::M;
const POINTER: f32 = 10.;
/// Seconds the glass beside the pointer takes to slide round it to another
/// side.
const SIDE_TIME: f32 = 0.15;

/// The size, in image pixels, of a photo whose preview is `shape` in size,
/// taken to be `long` pixels along its long edge: the preview's shape, which
/// is already turned and cropped as the photo shows, at that long edge.
pub(in crate::app) fn stand_in_size(long: u32, shape: Vec2) -> Option<[u32; 2]> {
    if shape.x <= 0. || shape.y <= 0. || long == 0 {
        return None;
    }
    let k = long as f32 / shape.x.max(shape.y);
    Some([shape.x, shape.y].map(|side| ((side * k).round() as u32).max(1)))
}

/// Where the glass of `radius` sits from the pointer, as an angle from it:
/// above and to its right, unless the glass would be cut off by the edge of
/// `bounds`, the window: then to its left, or below it, or both.
fn side(pointer: Pos2, radius: f32, bounds: Rect) -> f32 {
    use std::f32::consts::FRAC_PI_4;
    let outer = radius + BEZEL;
    // Above first: the glass then looks ahead of the hand moving up the photo.
    [-FRAC_PI_4, -3. * FRAC_PI_4, FRAC_PI_4, 3. * FRAC_PI_4]
        .into_iter()
        .find(|angle| {
            let centre = pointer + beside(*angle, radius);
            bounds.contains_rect(Rect::from_center_size(centre, Vec2::splat(2. * outer)))
        })
        .unwrap_or(-FRAC_PI_4)
}

/// Where the centre of the glass of `radius` sits from the pointer, towards
/// `angle`: just far enough that its round body, which has no heel off the
/// parked loupe, doesn't cover the pointer.
fn beside(angle: f32, radius: f32) -> Vec2 {
    let towards = Vec2::angled(angle);
    // How far the pointer reaches towards the glass.
    let pointer = POINTER * (towards.x.abs() + towards.y.abs());
    towards * (radius + BEZEL + pointer + CLEARANCE)
}

/// The convex polygon `points` cut down to the part inside `rect`
/// (Sutherland and Hodgman's clipping, one edge of `rect` at a time).
fn clip_to(points: Vec<Pos2>, rect: Rect) -> Vec<Pos2> {
    let mut out = points;
    for edge in 0..4 {
        // How far inside this edge a point is.
        let inside = |p: Pos2| match edge {
            0 => p.x - rect.left(),
            1 => rect.right() - p.x,
            2 => p.y - rect.top(),
            _ => rect.bottom() - p.y,
        };
        let input = std::mem::take(&mut out);
        for (i, &p) in input.iter().enumerate() {
            let q = input[(i + 1) % input.len()];
            let (dp, dq) = (inside(p), inside(q));
            if dp >= 0. {
                out.push(p);
            }
            if (dp >= 0.) != (dq >= 0.) {
                out.push(p + (q - p) * (dp / (dp - dq)));
            }
        }
    }
    out
}

/// The parked loupe's parts that take the pointer, for a glass of `radius` at
/// `centre`: its body, as two crossed bands and the heel, so that the photo
/// just past its rounded edge mostly stays the photo's; the resize grip in the
/// heel's corner, and the level beside it.
struct Parts {
    body: [Rect; 3],
    grip: Rect,
    badge: Rect,
}
impl Parts {
    fn new(centre: Pos2, radius: f32) -> Self {
        let outer = radius + BEZEL;
        let band = outer * 0.72;
        let corner = centre + Vec2::splat(outer);
        Self {
            body: [
                Rect::from_center_size(centre, Vec2::new(2. * outer, 2. * band)),
                Rect::from_center_size(centre, Vec2::new(2. * band, 2. * outer)),
                Rect::from_min_max(centre, corner),
            ],
            grip: Rect::from_min_max(corner - Vec2::splat(22.), corner),
            // Wide enough for the longest level's name, "0.125× ▾".
            badge: Rect::from_min_max(corner - Vec2::new(80., 23.), corner - Vec2::new(24., 3.)),
        }
    }
}

/// Where the parked loupe reads the wheel; see [`Placed::wheel_area`].
#[derive(Clone, Copy, Debug)]
pub(in crate::app) struct WheelArea([Rect; 6]);
impl WheelArea {
    pub(in crate::app) fn contains(&self, p: Pos2) -> bool {
        self.0.iter().any(|r| r.contains(p))
    }
}

/// Where the lens is this frame and how it is drawn; see [`Magnifier::place`].
pub(in crate::app) struct Placed {
    /// Where the glass is drawn.
    centre: Pos2,
    /// The point on screen the glass shows: the pointer, beside which the
    /// glass that follows it sits, or the parked loupe's centre, or with
    /// Track Pointer where the pointer last was on the photo.
    aim: Pos2,
    radius: f32,
    /// How many times wider than its level the glass shows the photo: 1 at
    /// rest, and while the parked loupe is held, up to its level over the
    /// view's zoom, where the glass shows the photo as the view does.
    context: f32,
    /// How far the held glass, or one left with nothing to magnify, has
    /// widened, from 0 zoomed in to 1 at the view's zoom, where it is clear glass over the photo, as sharp as the view: a
    /// wider glass would have only the screen-sized preview to stretch.
    clear: f32,
    /// The view a parked loupe is seen through, and clipped to.
    parked: Option<Rect>,
    /// The parked loupe's level is under the pointer, and lights up as a
    /// button does.
    badge_hot: bool,
    /// With Track Eyes, the tab on its rim saying which face it shows.
    faces: Option<FacesTab>,
    /// With Track Eyes, the level fitted to the face it shows, as an index
    /// into [`LEVELS`]; see [`Magnifier::level_of`].
    fitted: Option<usize>,
    /// The parked loupe's centre is off the photos, where Stay in Place has
    /// nothing to magnify; see [`Magnifier::parked`].
    off_photo: bool,
    /// The backdrop the glass shows past the photo's edges, where its view
    /// chose one ([`Magnifier::note_backdrop`]); else the theme's.
    backdrop: Option<Color32>,
}

/// The tab on the parked loupe's rim with Track Eyes; see
/// [`Magnifier::faces_tab`].
struct FacesTab {
    rect: Rect,
    said: String,
    /// It has arrows to step from face to face.
    steps: bool,
    /// The arrow under the pointer, by the step it takes, which lights up.
    hot: Option<isize>,
    /// The pointer is on it, and so not on the photo.
    hovered: bool,
}
impl FacesTab {
    /// Its arrows' places, left and right.
    fn arrows(&self) -> (Rect, Rect) {
        let r = self.rect;
        let w = 2. * TAB_ARROW;
        (
            Rect::from_min_max(r.min, Pos2::new(r.left() + w, r.bottom())),
            Rect::from_min_max(Pos2::new(r.right() - w, r.top()), r.max),
        )
    }
}
/// The faces tab's height, the width of each arrow's half of its ends, the
/// person icon's size and gap, and the space at the ends of one without
/// arrows.
const TAB_HEIGHT: f32 = 20.;
const TAB_ARROW: f32 = 11.;
const TAB_ICON: f32 = 11.;
const TAB_GAP: f32 = 4.;
const TAB_PAD: f32 = 9.;
impl Placed {
    /// The lens that follows the pointer over the photo at `from`, at the
    /// same point of another photo drawn at `to`, as Compare shows the
    /// candidate under the select's lens. None for a parked loupe, which each
    /// view places itself, and where that point is out of the other photo's
    /// visible `view`, as when it is zoomed in elsewhere.
    pub(in crate::app) fn mirrored(&self, from: Rect, to: Rect, view: Rect) -> Option<Placed> {
        if self.parked.is_some() {
            return None;
        }
        let at = (self.aim - from.min) / from.size();
        let aim = to.min + at * to.size();
        self.mirrored_at(aim, to, view)
    }
    /// This following lens mirrored onto `to` (clipped to `view`) at `aim`.
    pub(in crate::app) fn mirrored_at(&self, aim: Pos2, to: Rect, view: Rect) -> Option<Placed> {
        if !to.contains(aim) {
            return None;
        }
        self.mirrored_on_canvas(aim, view)
    }
    /// This following lens mirrored to `aim` anywhere on the `canvas` of
    /// another photo, on it or beside it.
    fn mirrored_on_canvas(&self, aim: Pos2, canvas: Rect) -> Option<Placed> {
        if self.parked.is_some() || !canvas.contains(aim) {
            return None;
        }
        Some(Placed {
            centre: aim + (self.centre - self.aim),
            aim,
            radius: self.radius,
            context: 1.,
            clear: 0.,
            parked: None,
            badge_hot: false,
            faces: None,
            fitted: None,
            off_photo: false,
            backdrop: self.backdrop,
        })
    }
    /// The point on the screen the glass shows.
    #[cfg(test)]
    pub(in crate::app) fn aim(&self) -> Pos2 {
        self.aim
    }
    /// The square the glass and its bezel fill.
    pub(in crate::app) fn bounds(&self) -> Rect {
        Rect::from_center_size(self.centre, Vec2::splat(2. * (self.radius + BEZEL)))
    }
    /// Where the parked loupe reads the wheel: its body, grip, level and faces
    /// tab, as far as they are in its view. The view under it leaves the wheel to the
    /// loupe there alone; in the corners of [`Self::bounds`] outside the
    /// glass, the view scrolls.
    pub(in crate::app) fn wheel_area(&self) -> WheelArea {
        let parts = Parts::new(self.centre, self.radius);
        let view = self.parked.unwrap_or(Rect::EVERYTHING);
        let [a, b, c] = parts.body;
        let tab = self.faces.as_ref().map_or(Rect::NOTHING, |f| f.rect);
        WheelArea([a, b, c, parts.grip, parts.badge, tab].map(|r| r.intersect(view)))
    }
    /// The lens that follows the pointer with its glass, bezel and heel
    /// moved inside `bounds`, as the window, where even the side of the
    /// pointer [`side`] chose hasn't room: it still shows what the pointer
    /// is on. Unmoved when it is
    /// already inside, or when `bounds` is too small to hold it.
    pub(in crate::app) fn kept_in(self, bounds: Rect) -> Placed {
        let outer = self.radius + BEZEL;
        let room = bounds.shrink(outer);
        if !room.is_positive() {
            return self;
        }
        Placed {
            centre: room.clamp(self.centre),
            ..self
        }
    }
    /// The lens over a photo of `size` image pixels shown at `photo`, at
    /// `level`. The lens that follows the pointer is kept over the photo, and
    /// is None when the photo is smaller than it; the parked one shows what is
    /// under it, the backdrop past the photo's edges too.
    pub(in crate::app) fn lens(
        &self,
        photo: Rect,
        size: [u32; 2],
        level: f32,
        ppp: f32,
    ) -> Option<Lens<'_>> {
        self.lens_aimed(photo, size, level, ppp, self.parked.is_some())
    }
    /// As [`Self::lens`] for the lens that follows the pointer over photos
    /// laid out like prints on a table (the grid, Survey, the filmstrip), or
    /// over one photo on the canvas around it (Develop, the Loupe): it
    /// shows what is under it as the parked loupe does, the table past the
    /// photo's edges too, so a photo's edge slides into the glass as it
    /// comes near rather than the glass filling at once.
    pub(in crate::app) fn lens_on_table(
        &self,
        photo: Rect,
        size: [u32; 2],
        level: f32,
        ppp: f32,
    ) -> Option<Lens<'_>> {
        self.lens_aimed(photo, size, level, ppp, true)
    }
    fn lens_aimed(
        &self,
        photo: Rect,
        size: [u32; 2],
        level: f32,
        ppp: f32,
        free: bool,
    ) -> Option<Lens<'_>> {
        let diameter = 2. * self.radius;
        let aim = Aim::new(self.aim, photo, size, level, ppp, diameter, free)?;
        let context = self.context.max(1.);
        let shown = Aim::new(self.aim, photo, size, level / context, ppp, diameter, free)?;
        Some(Lens {
            placed: self,
            aim,
            shown,
            context,
            level,
            seen: None,
        })
    }
}

/// The lens over the photo: where it aims at its level, which is what is
/// rendered for it, and what its glass shows, wider while the parked loupe is
/// held.
pub(in crate::app) struct Lens<'a> {
    placed: &'a Placed,
    aim: Aim,
    shown: Aim,
    context: f32,
    level: f32,
    /// The part of the photo its view shows, `[x0, y0, x1, y1]` in image
    /// pixels, past which the glass shows the backdrop as the view does;
    /// see [`Lens::seen_in`]. None shows the whole photo.
    seen: Option<[f32; 4]>,
}
impl Lens<'_> {
    /// The region to render or read for it; see `region_around`.
    pub(in crate::app) fn region(&self, size: [u32; 2]) -> [u32; 4] {
        self.aim.region(size)
    }
    /// The lens showing only `seen`, the part of the photo drawn at `photo`,
    /// `size` image pixels, that its view shows on screen: a pane that cuts
    /// the photo off, or a preview drawn past the edit's crop.
    pub(in crate::app) fn seen_in(mut self, photo: Rect, seen: Rect, size: [u32; 2]) -> Self {
        let to_image = |p: Pos2| {
            let at = (p - photo.min) / photo.size();
            [at.x * size[0] as f32, at.y * size[1] as f32]
        };
        let ([x0, y0], [x1, y1]) = (to_image(seen.min), to_image(seen.max));
        if [x0, y0, x1, y1].iter().all(|v| v.is_finite()) {
            self.seen = Some([x0, y0, x1, y1]);
        }
        self
    }
}

/// Index into [`LEVELS`] of the least level that enlarges a view drawn at `view`
/// screen pixels per image pixel [`LEAST_MAGNIFICATION`] times, or the top one.
fn least(view: f32) -> usize {
    let wanted = view * LEAST_MAGNIFICATION * (1. - 1e-3);
    LEVELS
        .iter()
        .position(|(level, _)| *level >= wanted)
        .unwrap_or(LEVELS.len() - 1)
}

/// Index into [`LEVELS`] of the highest level that enlarges a view drawn at
/// `view` screen pixels per image pixel at most [`MOST_MAGNIFICATION`] times,
/// and no lower than [`LEAST_ADAPTED`].
fn most(view: f32) -> usize {
    let wanted = (view * MOST_MAGNIFICATION).max(LEAST_ADAPTED) * (1. + 1e-3);
    LEVELS
        .iter()
        .rposition(|(level, _)| *level <= wanted)
        .unwrap_or(0)
}

/// How much of a face's width the glass shows at least with Track Eyes
/// ([`fit_face`]). As the levels double, it shows between this and twice
/// this. At half, a glass centred on one eye reaches a quarter of the face
/// either side of it: past the brow and lashes to about the bridge of the
/// nose, room enough for landmarks a little off the eye. A whole face showed
/// an eye small, as little as a tenth of the glass.
const FACE_SHOWN: f32 = 0.5;

/// Index into [`LEVELS`] of the level at which a glass `diameter` points
/// across shows [`FACE_SHOWN`] of a face `face` points wide on a view drawn
/// at `view` screen pixels per image pixel: the highest that does, or the
/// lowest when none does.
fn fit_face(face: f32, diameter: f32, view: f32) -> usize {
    let shown = FACE_SHOWN * face.max(f32::MIN_POSITIVE);
    let most = view * diameter / shown * (1. + 1e-3);
    LEVELS
        .iter()
        .rposition(|(level, _)| *level <= most)
        .unwrap_or(0)
}

/// What the menu and the loupe's heel call `level`, one of [`LEVELS`].
fn level_name(level: f32) -> &'static str {
    LEVELS
        .iter()
        .find(|(l, _)| *l == level)
        .map_or("", |(_, name)| name)
}

/// Screen pixels per image pixel of a photo `size` image pixels wide drawn
/// `rect` points wide: the view's zoom, as the magnifier's levels count it.
pub(in crate::app) fn view_scale(rect: Rect, size: [u32; 2], ppp: f32) -> f32 {
    rect.width() * ppp / size[0].max(1) as f32
}

/// What the magnifier was last rendered with: the same job is not rendered again.
#[derive(Clone)]
struct MagnifierJob {
    image: Arc<CameraImage>,
    recipe: Recipe,
    measure_crop: Option<crate::develop::MeasureCrop>,
    /// The AI Denoise source the render captured: a newer result renders again.
    ai: Option<crate::develop::AiSource>,
    region: [u32; 4],
    monitor: Option<PathBuf>,
    clipping: ClipOverlay,
    filters_gen: u64,
    sdr_rendition: crate::model::hdr::SdrRenditionMode,
}
impl MagnifierJob {
    /// Effective pixel dimensions of the coordinate frame rendered by this job
    /// (2× when a matching AI Upscale source is active, 1× otherwise).
    fn effective_dims(&self) -> (u32, u32) {
        match &self.ai {
            Some(ai) if ai.fits_upscale(&self.image) => (ai.image().width, ai.image().height),
            _ => (self.image.width, self.image.height),
        }
    }
}
impl PartialEq for MagnifierJob {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.image, &other.image)
            && self.recipe == other.recipe
            && self.measure_crop == other.measure_crop
            && self.ai == other.ai
            && self.region == other.region
            && self.monitor == other.monitor
            && self.clipping == other.clipping
            && self.filters_gen == other.filters_gen
            && self.sdr_rendition == other.sdr_rendition
    }
}

/// Which Develop pane the magnifier is sampling: the edit (After), Before, or
/// the reference photo.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) enum DevelopPane {
    #[default]
    After,
    Before,
    Reference,
}

/// What Develop remembers for its magnifier when Before or Reference shows
/// beside the edit, and the reference photo's view scale while the magnifier
/// reads it.
#[derive(Default)]
pub(in crate::app) struct DevelopMagnifier {
    /// The pane Track Pointer or Track Eyes last pointed at (defaulting to
    /// After when that pane isn't shown).
    pub(in crate::app) parked: DevelopPane,
    /// Where the parked loupe sat last frame, so hovering the loupe itself
    /// doesn't switch panes.
    pub(in crate::app) loupe: Option<Rect>,
    /// The sampled pane, photo, and view scale while the magnifier is over or
    /// parked on a Develop pane (Before, After, or Reference), so the toolbar
    /// names and chooses levels at the same zoom the glass uses and drops stale
    /// scales when the owning photo or pane changes.
    pub(in crate::app) scale: Option<(DevelopPane, Option<crate::catalog::PhotoId>, f32)>,
}

/// What Develop's viewport passes to [`Editor::magnifier_ui`] when its photo
/// is drawn.
pub(in crate::app) struct DevelopViewport {
    pub(in crate::app) panes: crate::app::develop::before_after::Panes,
    pub(in crate::app) rect: Rect,
    pub(in crate::app) before_rect: Option<Rect>,
    pub(in crate::app) hover: Option<Pos2>,
    pub(in crate::app) hovered: bool,
    pub(in crate::app) dragged: bool,
    pub(in crate::app) on_minimap: bool,
    /// The preview drawn for the photo, upright, and where: the camera's
    /// JPEG or a render of a half-size decode stands in, enlarged, in the
    /// parked loupe until the full-size image is decoded.
    pub(in crate::app) shown: Option<crate::app::develop::viewport::Placeholder>,
}

/// The magnifier's render: its own task and texture, like Before's.
#[derive(Default)]
pub(in crate::app) struct MagnifierPreview {
    pub(in crate::app) task: crate::app::task::Task,
    /// The last render, and the region of the photo it shows.
    pub(in crate::app) texture: Option<Picture>,
    shown: Option<[u32; 4]>,
    pending: Option<[u32; 4]>,
    /// Which Develop pane `texture` and `shown` belong to, so switching a lane
    /// between After and Reference falls back to the new pane's fitted preview
    /// instead of flashing the old pane's sharp pixels.
    source: Option<DevelopPane>,
    /// The pending render is for a lens below 1×. A GPU texture's sampler
    /// filters both ways alike, so it is sampled smoothly then, and as hard
    /// pixels otherwise ([`TEXELS`]). Crossing 1× renders again, whether or
    /// not the level's region changes.
    minified: bool,
    submitted: Option<MagnifierJob>,
}
impl MagnifierPreview {
    /// Drops what the magnifier showed, e.g. when the photo changes.
    pub(in crate::app) fn clear(&mut self) {
        self.task.invalidate();
        self.texture = None;
        self.shown = None;
        self.pending = None;
        self.source = None;
        self.submitted = None;
    }
}

/// The width of the loupe's body around the glass, its heel's corner radius and
/// its charcoal.
const BEZEL: f32 = 11.;
const HEEL_CORNER: f32 = 12.;
const BODY: Color32 = Color32::from_rgb(44, 44, 45);

/// A ring between `inner` and `outer` around `centre`, colored per vertex: `color`
/// of the angle (0 at the top, clockwise) and of the edge, outer or not.
fn ring(
    painter: &egui::Painter,
    centre: Pos2,
    inner: f32,
    outer: f32,
    color: impl Fn(f32, bool) -> Color32,
) {
    const SEGMENTS: u32 = 128;
    let mut mesh = egui::Mesh::default();
    for i in 0..=SEGMENTS {
        let a = i as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
        let d = Vec2::new(a.sin(), -a.cos());
        mesh.colored_vertex(centre + d * inner, color(a, false));
        mesh.colored_vertex(centre + d * outer, color(a, true));
        if i > 0 {
            let k = i * 2;
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k - 1, k + 1, k);
        }
    }
    painter.add(mesh);
}

/// Aperture's loupe, as a tribute: a flat charcoal body, round but for its
/// squared bottom-right heel when `parked`, which holds its controls, holding
/// the glass of `radius` at `centre`. Drawn under the glass. As the held glass
/// turns `clear` (from 0 to 1), the body is a ring around it, and its shadow,
/// which would darken the photo seen through it, fades.
fn paint_body(painter: &egui::Painter, centre: Pos2, radius: f32, parked: bool, clear: f32) {
    let outer = radius + BEZEL;
    // Off the parked loupe the heel shrinks into the body.
    let heel = if parked {
        Rect::from_min_max(centre, centre + Vec2::splat(outer))
    } else {
        Rect::from_center_size(centre, Vec2::ZERO)
    };
    let corner = egui::CornerRadius {
        se: HEEL_CORNER as u8,
        ..Default::default()
    };
    // A soft shadow under the whole body, a little below it.
    for k in 0..10 {
        let grow = k as f32 * 1.5;
        let shade = Color32::from_black_alpha(12 - k).gamma_multiply(1. - clear);
        let below = Vec2::new(0., 6.);
        painter.circle_filled(centre + below, outer + grow, shade);
        if !parked {
            continue;
        }
        painter.rect_filled(
            heel.translate(below).expand(grow),
            egui::CornerRadius {
                se: (HEEL_CORNER + grow) as u8,
                ..Default::default()
            },
            shade,
        );
    }
    if clear > 0. {
        painter.add(body_ring(centre, radius, parked));
        return;
    }
    painter.circle_filled(centre, outer, BODY);
    if parked {
        painter.rect_filled(heel, corner, BODY);
    }
}

/// The loupe's body around a glass of `radius` at `centre`, as
/// [`paint_body`] fills it, with the glass left open: between the glass and
/// the body's outline, which, with the heel of a `parked` one, is a circle
/// but for the heel's square, rounded corner at its bottom right.
fn body_ring(centre: Pos2, radius: f32, parked: bool) -> egui::Mesh {
    const SEGMENTS: u32 = 128;
    let outer = radius + BEZEL;
    // How far the outline is from the centre along `u`.
    let reach = |u: Vec2| {
        if !parked || u.x <= 0. || u.y <= 0. {
            return outer;
        }
        let square = outer / u.x.max(u.y);
        let hit = u * square;
        let round = outer - HEEL_CORNER;
        if hit.x <= round || hit.y <= round {
            return square;
        }
        // On the rounded corner: the far crossing of the corner's circle.
        let k = Vec2::splat(round);
        let along = u.dot(k);
        along
            + (along * along - k.length_sq() + HEEL_CORNER * HEEL_CORNER)
                .max(0.)
                .sqrt()
    };
    let mut mesh = egui::Mesh::default();
    for i in 0..SEGMENTS {
        let u = Vec2::angled(i as f32 / SEGMENTS as f32 * std::f32::consts::TAU);
        mesh.colored_vertex(centre + u * radius, BODY);
        mesh.colored_vertex(centre + u * reach(u), BODY);
        let [a, b] = [2 * i, 2 * i + 1];
        let [c, d] = [(2 * i + 2) % (2 * SEGMENTS), (2 * i + 3) % (2 * SEGMENTS)];
        mesh.add_triangle(a, b, d);
        mesh.add_triangle(a, d, c);
    }
    mesh
}

/// The glass's rim and its depth, drawn over the glass; and with `controls`,
/// the parked loupe's, the level in the heel as the toolbar names it ("2×
/// ▾"), brighter while hot, and the resize grip in its corner.
fn paint_trim(painter: &egui::Painter, centre: Pos2, radius: f32, controls: Option<(f32, bool)>) {
    let outer = radius + BEZEL;
    // The glass sits below the body: shade fading in towards its rim.
    ring(painter, centre, radius - 10., radius, |_, edge| {
        Color32::from_black_alpha(if edge { 80 } else { 0 })
    });
    painter.circle_stroke(
        centre,
        radius + 0.5,
        Stroke::new(1.5, Color32::from_gray(22)),
    );
    // Only the parked loupe can be taken hold of, to resize it or open its
    // menu.
    let Some((level, hot)) = controls else {
        return;
    };
    let corner = centre + Vec2::splat(outer);
    let ink = Color32::from_gray(if hot { 235 } else { 185 });
    painter.text(
        corner - Vec2::new(30., 13.),
        egui::Align2::RIGHT_CENTER,
        format!("{} ▾", level_name(level)),
        egui::FontId::proportional(text::SMALL),
        ink,
    );
    // Three parallel diagonals nested into the corner, shorter towards it.
    for d in [17., 12.5, 8.] {
        painter.line_segment(
            [corner - Vec2::new(d, 5.), corner - Vec2::new(5., d)],
            Stroke::new(1.2, Color32::from_gray(125)),
        );
    }
}

/// The faces tab on the parked loupe's rim: a pill of the body's charcoal
/// with a person and which face the glass shows, between arrows when it can
/// step to another, the one under the pointer lit up as the level is.
fn paint_faces_tab(painter: &egui::Painter, tab: &FacesTab) {
    use crate::app::ui::icons::{self, Icon};
    let rect = tab.rect;
    let round = (TAB_HEIGHT / 2.) as u8;
    painter.rect_filled(
        rect.translate(Vec2::new(0., 1.5)),
        round,
        Color32::from_black_alpha(60),
    );
    painter.rect_filled(rect, round, BODY);
    let ink = |hot: bool| Color32::from_gray(if hot { 235 } else { 185 });
    let galley = painter.layout_no_wrap(
        tab.said.clone(),
        egui::FontId::proportional(text::SMALL),
        ink(false),
    );
    let inner = TAB_ICON + TAB_GAP + galley.size().x;
    let left = rect.center().x - inner / 2.;
    icons::paint_at(
        painter,
        Icon::Person,
        Pos2::new(left + TAB_ICON / 2., rect.center().y),
        TAB_ICON,
        ink(false),
    );
    painter.galley(
        Pos2::new(
            left + TAB_ICON + TAB_GAP,
            rect.center().y - galley.size().y / 2.,
        ),
        galley,
        ink(false),
    );
    if tab.steps {
        let (back, next) = tab.arrows();
        for (at, icon, by) in [(back, Icon::ChevronLeft, -1), (next, Icon::ChevronRight, 1)] {
            icons::paint_at(painter, icon, at.center(), 11., ink(tab.hot == Some(by)));
        }
    }
}

/// Where the camera mark sits on a loupe whose glass of `radius` is at
/// `centre`: when `parked`, in the heel above the grip, beside the level,
/// clear of the glass at every size the grip allows; on the lens beside the
/// pointer, which has no heel, on a badge at the bottom of its rim, where
/// it never faces the pointer, which is always off a diagonal.
fn camera_mark(centre: Pos2, radius: f32, parked: bool) -> Rect {
    if parked {
        let corner = centre + Vec2::splat(radius + BEZEL);
        Rect::from_center_size(corner - Vec2::new(13., 32.), Vec2::splat(13.))
    } else {
        Rect::from_center_size(
            centre + Vec2::new(0., radius + BEZEL / 2.),
            Vec2::splat(13.),
        )
    }
}
/// The radius of the badge the camera mark sits on, on the lens beside the
/// pointer.
const MARK_BADGE: f32 = 12.;

/// The region of a photo `size` image pixels wide and high to render for a circle
/// showing `visible` image pixels across around `centre`: `MARGIN` times wider,
/// moved in steps of a quarter of `visible` so that it changes only once the pointer
/// has moved that far, and kept inside the photo.
fn region_around(centre: [f32; 2], visible: f32, size: [u32; 2]) -> [u32; 4] {
    let step = (visible / 4.).max(1.);
    let side = |len: u32| ((visible * MARGIN).ceil() as u32).clamp(1, len);
    let (w, h) = (side(size[0]), side(size[1]));
    let origin = |c: f32, side: u32, len: u32| {
        let snapped = (c / step).round() * step;
        (snapped - side as f32 / 2.)
            .round()
            .clamp(0., (len - side) as f32) as u32
    };
    [
        origin(centre[0], w, size[0]),
        origin(centre[1], h, size[1]),
        w,
        h,
    ]
}

/// Where the lens looks: the image pixel under its centre, in a photo of `size`
/// image pixels shown at `rect`, kept far enough in that the lens shows only the
/// photo unless it is `free`, and how many image pixels a point inside it
/// spans (`k`).
struct Aim {
    centre: [f32; 2],
    k: f32,
    visible: f32,
}
impl Aim {
    /// None when kept in and the photo is smaller than a glass `diameter`
    /// points across at `level`.
    fn new(
        pos: Pos2,
        rect: Rect,
        size: [u32; 2],
        level: f32,
        ppp: f32,
        diameter: f32,
        free: bool,
    ) -> Option<Self> {
        let k = ppp / level;
        let visible = diameter * k;
        let half = visible / 2.;
        let under = [
            (pos.x - rect.left()) / rect.width() * size[0] as f32,
            (pos.y - rect.top()) / rect.height() * size[1] as f32,
        ];
        let centre = if free {
            under
        } else if visible >= size[0].min(size[1]) as f32 {
            return None;
        } else {
            [0, 1].map(|i| under[i].clamp(half, size[i] as f32 - half))
        };
        Some(Self { centre, k, visible })
    }
    fn region(&self, size: [u32; 2]) -> [u32; 4] {
        region_around(self.centre, self.visible, size)
    }
    /// Whether region `[x, y, w, h]`, in image pixels, covers all of the
    /// photo of `size` image pixels the lens shows.
    fn covered_by(&self, [x, y, w, h]: [f32; 4], size: [u32; 2]) -> bool {
        let half = self.visible / 2.;
        let low = [0, 1].map(|i| (self.centre[i] - half).max(0.));
        let high = [0, 1].map(|i| (self.centre[i] + half).min(size[i] as f32));
        // Off the photo, there is nothing of it to cover.
        if low[0] >= high[0] || low[1] >= high[1] {
            return true;
        }
        low[0] >= x && low[1] >= y && high[0] <= x + w && high[1] <= y + h
    }
}

/// Marks this frame as one the cue beside the pointer stays away in: the lens
/// itself shows, or the photo view keeps the pointer for something else (a
/// tool, Before/After, a drag that pans), where the cue would only get in the
/// way.
pub(in crate::app) fn hide_cue(ctx: &egui::Context) {
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|d| d.insert_temp(egui::Id::new("magnifier-cue-hidden"), frame));
}
pub(in crate::app) fn cue_hidden_this_frame(ctx: &egui::Context) -> bool {
    let frame = ctx.cumulative_frame_nr();
    ctx.data(|d| d.get_temp::<u64>(egui::Id::new("magnifier-cue-hidden"))) == Some(frame)
}

/// The cue beside the pointer: the loupe in miniature, its charcoal body and
/// squared heel around a glass with a glint, to the right of the pointer's
/// arrow and level with it: in the hovered control's own row, clear of the
/// tooltips that open above it (the photo toolbar's) or below it.
fn paint_cue(ctx: &egui::Context, pointer: Pos2) {
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        egui::Id::new("magnifier-cue"),
    ));
    let radius = 8.;
    let outer = radius + 3.5;
    let centre = pointer + Vec2::new(30., 6.);
    let heel = Rect::from_min_max(centre, centre + Vec2::splat(outer));
    let heel_corner = egui::CornerRadius {
        se: 4,
        ..Default::default()
    };
    let below = Vec2::new(0., 1.5);
    let shade = Color32::from_black_alpha(90);
    painter.circle_filled(centre + below, outer + 1., shade);
    painter.rect_filled(heel.translate(below).expand(1.), heel_corner, shade);
    painter.circle_filled(centre, outer, BODY);
    painter.rect_filled(heel, heel_corner, BODY);
    painter.circle_filled(centre, radius, Color32::from_gray(150));
    painter.circle_stroke(centre, radius, Stroke::new(1., Color32::from_gray(22)));
    // A glint across the glass's upper left.
    let glint = Rect::from_center_size(centre + Vec2::new(-2.5, -2.5), Vec2::new(5., 3.));
    painter.add(egui::Shape::ellipse_filled(
        glint.center(),
        glint.size() / 2.,
        Color32::from_white_alpha(170),
    ));
}

/// Draws the `lens`: the `sharp` region (its texture and `[x, y, w, h]` in
/// image pixels) when it covers what the glass shows, the whole `fitted`
/// preview of the photo of `size` image pixels meanwhile; then its bezel. While
/// the parked loupe is held, a circle on the wider view marks what it will
/// magnify. The lens that follows the pointer is drawn over everything, and
/// shows the pointer as a crosshair; the parked one sits in the view, under menus and other
/// windows.
pub(in crate::app) fn paint_lens(
    ui: &egui::Ui,
    lens: &Lens,
    sharp: Option<(egui::TextureId, [f32; 4])>,
    fitted: Option<egui::TextureId>,
    size: [u32; 2],
) {
    let whole = [0., 0., size[0] as f32, size[1] as f32];
    paint_lens_with(ui, lens, sharp, fitted.map(|t| (t, whole)), size, None);
}

/// The file's picture standing in for the photo's 1:1 pixels in the lens (a
/// RAW's camera preview, or a JPEG, TIFF or PNG's own pixels), which the
/// mark in its heel says, and its hover tip.
pub(in crate::app) struct CameraMark {
    pub(in crate::app) id: egui::Id,
    pub(in crate::app) tip: String,
}
impl CameraMark {
    /// The mark for a camera preview `preview` pixels in size, of a photo
    /// `photo` pixels in size when that is known: one well short of the photo
    /// is named by its long edge, as its level is counted in its own pixels.
    pub(in crate::app) fn new(id: egui::Id, preview: [u32; 2], photo: Option<[u32; 2]>) -> Self {
        let long = |[w, h]: [u32; 2]| w.max(h);
        // A preview of the whole photo may still be a few rows or columns
        // short of its sensor's default crop.
        let reduced = photo.is_some_and(|photo| (long(preview) as f32) < 0.95 * long(photo) as f32);
        let tip = if reduced {
            format!("Camera preview, {} px, not your edit", long(preview))
        } else {
            "Camera preview, not your edit".to_owned()
        };
        Self { id, tip }
    }
    /// The mark for a JPEG, TIFF or PNG's own pixels standing in for its
    /// edit, which has no preview stored. The file is the photo's full
    /// size, so the mark names no size.
    pub(in crate::app) fn file(id: egui::Id) -> Self {
        Self {
            id,
            tip: "Original file, not your edit".to_owned(),
        }
    }
}

/// [`paint_lens`], with the `fitted` preview's texture and the part of the
/// photo it shows, `[x, y, w, h]` in image pixels, as a cropped photo's is
/// of the camera's preview; and the camera `mark` in the heel while the
/// glass shows the camera's preview's pixels. Over the parked loupe, the
/// mark tells what it means when the pointer rests on it.
pub(in crate::app) fn paint_lens_with(
    ui: &egui::Ui,
    lens: &Lens,
    sharp: Option<(egui::TextureId, [f32; 4])>,
    fitted: Option<(egui::TextureId, [f32; 4])>,
    size: [u32; 2],
    mark: Option<&CameraMark>,
) {
    paint_lens_over(ui, lens, sharp, fitted, size, mark, None);
}

/// A view of photos shown small (the grid, Survey, the filmstrip) as the
/// table the lens moves over: the layer the view drew on, how many shapes
/// that layer held once it had, and the part of the window it fills, past
/// which it is hidden. The glass shows what the view drew there, magnified:
/// the photos, and the cells, numbers and names around them. Only the
/// shapes drawn by then count, not the parked loupe's own, drawn later on
/// the same layer.
#[derive(Clone, Copy, Debug)]
pub(in crate::app) struct Table {
    layer: egui::LayerId,
    drawn: usize,
    pub(in crate::app) area: Rect,
}
impl Table {
    /// The view `ui` has drawn in `area`, as it is now.
    pub(in crate::app) fn drawn(ui: &egui::Ui, area: Rect) -> Self {
        let layer = ui.layer_id();
        let drawn = ui
            .ctx()
            .graphics(|g| g.get(layer).map_or(0, |l| l.next_idx().0));
        Self {
            layer,
            drawn,
            area: area.intersect(ui.clip_rect()),
        }
    }
}

/// [`paint_lens_with`] for the lens over the photo drawn at `frame` among
/// others on the `table`: the photos beside it that come under the glass
/// show there too, at the zoom the glass shows the photo at, so the lens
/// moves over them as over prints on a table. Like them, the photo shows
/// only where it is `seen`, the part of it its view shows, not where it is
/// scrolled out of view. `drawn` is where its view drew it: `frame`, or
/// the part of it that a camera preview of the edit's crop fills. Returns
/// the zoom, in glass points per screen point, which the glass keeps
/// between photos ([`Magnifier::table_beside_pointer`]): at its level, not
/// as widened while the parked loupe is held.
#[allow(clippy::too_many_arguments)]
pub(in crate::app) fn paint_lens_on_table(
    ui: &egui::Ui,
    lens: &Lens,
    sharp: Option<(egui::TextureId, [f32; 4])>,
    fitted: Option<(egui::TextureId, [f32; 4])>,
    size: [u32; 2],
    mark: Option<&CameraMark>,
    frame: Rect,
    drawn: Rect,
    seen: Rect,
    table: &[Table],
) -> f32 {
    // Image pixels per screen point over the photo, over image pixels per
    // point of the glass.
    let per_point = size[0] as f32 / frame.width().max(1.);
    let zoom = per_point / lens.shown.k;
    let on_table = TableUnder {
        table,
        zoom,
        drawn,
        seen,
    };
    paint_lens_over(ui, lens, sharp, fitted, size, mark, Some(on_table));
    per_point / lens.aim.k
}

/// The table [`paint_lens_over`] paints the photo on: the photos beside it,
/// the zoom, where the view drew the photo, and the part of it its view
/// shows.
#[derive(Clone, Copy)]
struct TableUnder<'a> {
    table: &'a [Table],
    zoom: f32,
    drawn: Rect,
    seen: Rect,
}

/// The `glass` circle at `centre`, of `radius`, as a polygon.
fn glass_circle(centre: Pos2, radius: f32) -> Vec<Pos2> {
    const SEGMENTS: u32 = 96;
    (0..SEGMENTS)
        .map(|i| centre + Vec2::angled(i as f32 / SEGMENTS as f32 * std::f32::consts::TAU) * radius)
        .collect()
}

/// The least length, in points, of the longer side of an image the views
/// draw that the table takes as a photo rather than as an icon beside one,
/// which fades with the cells' other details. The smallest thumbnails' long
/// side is several times this, however narrow a panorama's short side; icons
/// and badges are smaller both ways.
const PHOTO_LEAST: f32 = 32.;

/// Whether `shape` is a photo the views drew, by [`PHOTO_LEAST`].
fn is_photo(shape: &egui::Shape) -> bool {
    let size = shape.visual_bounding_rect().size();
    shape.texture_id() != egui::TextureId::default() && size.max_elem() >= PHOTO_LEAST
}

/// Whether a photo the views of the `table` drew comes within `reach` screen
/// points of `at`, as far as its view shows it.
fn photo_within(ctx: &egui::Context, table: &[Table], at: Pos2, reach: f32) -> bool {
    ctx.graphics(|layers| {
        table.iter().any(|view| {
            layers.get(view.layer).is_some_and(|shapes| {
                shapes.all_entries().take(view.drawn).any(|c| {
                    let seen = c
                        .shape
                        .visual_bounding_rect()
                        .intersect(c.clip_rect)
                        .intersect(view.area);
                    is_photo(&c.shape)
                        && seen.is_positive()
                        && seen.distance_sq_to_pos(at) < reach * reach
                })
            })
        })
    })
}

/// The zooms, in glass points per screen point, at and below which the
/// glass shows the table's cells, numbers and names in full, and at and
/// above which it shows none of them.
const TABLE_DETAIL: (f32, f32) = (1.05, 1.5);

/// What the views of the `table` drew under the glass `placed`, at `zoom`
/// glass points per screen point about the point it aims at, cut to the
/// glass and to the parts of the views in sight; `alpha` fades it with the
/// glass. It is drawn again from the shapes the views drew this pass,
/// shaped at the glass's own resolution. Magnified, it shows only the
/// photos, on the backdrop: the cells, numbers and names around them,
/// drawn for the screen, would show their rendering enlarged. They fade in
/// as the glass comes to the view's own zoom, as the parked loupe's does
/// while it is carried ([`TABLE_DETAIL`]).
///
/// With `over`, where the view drew the photo the glass paints over the
/// table, it draws only what the view drew on that photo after it, as its
/// badges, for the glass to paint again over its own pixels. With no photo
/// drawn there, it draws nothing.
fn paint_table(
    painter: &egui::Painter,
    placed: &Placed,
    table: &[Table],
    zoom: f32,
    alpha: f32,
    over: Option<Rect>,
) {
    use egui::epaint::{ClippedShape, Primitive, Tessellator};
    let (centre, aim, radius) = (placed.centre, placed.aim, placed.radius);
    if !(zoom.is_finite() && zoom > 0.) {
        return;
    }
    let reach = Rect::from_center_size(aim, Vec2::splat(2. * radius / zoom));
    let (clear, gone) = TABLE_DETAIL;
    let detail = ((gone - zoom) / (gone - clear)).clamp(0., 1.);
    let plain = egui::TextureId::default();
    let ctx = painter.ctx();
    let shapes: Vec<ClippedShape> = ctx.graphics(|layers| {
        table
            .iter()
            .filter_map(|view| Some((view, layers.get(view.layer)?)))
            .flat_map(|(view, shapes)| {
                let reach = reach.intersect(view.area);
                // Past the photo the glass paints, the last drawn where it
                // is, and on it.
                let (from, on) = match over {
                    Some(frame) => {
                        let at = |c: &ClippedShape| {
                            let r = c.shape.visual_bounding_rect();
                            is_photo(&c.shape)
                                && (r.min - frame.min).length() < 1.
                                && (r.max - frame.max).length() < 1.
                        };
                        let from = shapes
                            .all_entries()
                            .take(view.drawn)
                            .enumerate()
                            .filter(|(_, c)| at(c))
                            .last()
                            .map_or(view.drawn, |(i, _)| i + 1);
                        (from, Some(frame))
                    }
                    None => (0, None),
                };
                shapes
                    .all_entries()
                    .take(view.drawn)
                    .skip(from)
                    .filter_map(move |c| {
                        if on.is_some_and(|frame| {
                            is_photo(&c.shape) || !c.shape.visual_bounding_rect().intersects(frame)
                        }) {
                            return None;
                        }
                        let clip_rect = c.clip_rect.intersect(reach);
                        let drawn = !matches!(c.shape, egui::Shape::Callback(_))
                            && (detail > 0. || is_photo(&c.shape))
                            && clip_rect.is_positive()
                            && c.shape.visual_bounding_rect().intersects(clip_rect);
                        drawn.then(|| ClippedShape {
                            clip_rect,
                            shape: c.shape.clone(),
                        })
                    })
            })
            .collect()
    });
    let ppp = ctx.pixels_per_point();
    let options = ctx.tessellation_options(|o| *o);
    let font = ctx.fonts(|f| f.font_image_size());
    let to_glass = egui::emath::TSTransform::new(centre.to_vec2() - aim.to_vec2() * zoom, zoom);
    let mut tessellator = Tessellator::new(ppp * zoom, options, font, Vec::new());
    // One shape at a time, in the order the views drew them, so a cell's
    // fill stays under its photo: magnified, only a photo's own pixels show,
    // not its frame, nor the icons and text beside it.
    for shape in shapes {
        let of_photo = is_photo(&shape.shape);
        for part in tessellator.tessellate_shapes(vec![shape]) {
            let Primitive::Mesh(mesh) = part.primitive else {
                continue;
            };
            let clip = to_glass * part.clip_rect;
            let alpha = if of_photo && mesh.texture_id != plain {
                alpha
            } else {
                alpha * detail
            };
            if alpha <= 0. {
                continue;
            }
            let cut = cut_to_glass(&mesh, to_glass, clip, centre, radius, alpha);
            if !cut.is_empty() {
                painter.add(cut);
            }
        }
    }
}

/// The triangles of `mesh`, moved by `to_glass`, cut to `clip` and to the
/// glass circle at `centre` of `radius`, faded by `alpha`.
fn cut_to_glass(
    mesh: &egui::Mesh,
    to_glass: egui::emath::TSTransform,
    clip: Rect,
    centre: Pos2,
    radius: f32,
    alpha: f32,
) -> egui::Mesh {
    use egui::epaint::Vertex;
    const SIDES: usize = 96;
    let mut out = egui::Mesh::with_texture(mesh.texture_id);
    let bounds = clip.intersect(Rect::from_center_size(centre, Vec2::splat(2. * radius)));
    if !bounds.is_positive() {
        return out;
    }
    // The glass as the polygon of `SIDES` sides inside its circle: how far
    // inside side `i` a point is.
    let half = std::f32::consts::PI / SIDES as f32;
    let side = |i: usize, p: Pos2| {
        let normal = Vec2::angled((2 * i + 1) as f32 * half);
        radius * half.cos() - (p - centre).dot(normal)
    };
    let inner = radius * half.cos();
    for tri in mesh.indices.as_chunks::<3>().0 {
        let mut corners: Vec<Vertex> = tri
            .iter()
            .map(|i| {
                let v = mesh.vertices[*i as usize];
                Vertex {
                    pos: to_glass * v.pos,
                    uv: v.uv,
                    color: v.color.gamma_multiply(alpha),
                }
            })
            .collect();
        let hull = Rect::from_points(&corners.iter().map(|v| v.pos).collect::<Vec<_>>());
        if !hull.intersects(bounds) {
            continue;
        }
        if !corners.iter().all(|v| clip.contains(v.pos)) {
            for edge in 0..4 {
                corners = cut_polygon(corners, |p| match edge {
                    0 => p.x - clip.left(),
                    1 => clip.right() - p.x,
                    2 => p.y - clip.top(),
                    _ => clip.bottom() - p.y,
                });
            }
        }
        if !corners.iter().all(|v| v.pos.distance(centre) <= inner) {
            for i in 0..SIDES {
                // Wholly cut away, as a triangle outside the glass's circle
                // but inside its square is, there is nothing left to cut.
                if corners.is_empty() {
                    break;
                }
                corners = cut_polygon(corners, |p| side(i, p));
            }
        }
        if corners.len() < 3 {
            continue;
        }
        let first = out.vertices.len() as u32;
        out.vertices.extend_from_slice(&corners);
        for i in 2..corners.len() as u32 {
            out.add_triangle(first, first + i - 1, first + i);
        }
    }
    out
}

/// The convex polygon of `corners` cut to where `inside` is not negative,
/// its corners' texture coordinates and colours carried along the cut
/// (Sutherland and Hodgman's clipping, for one edge).
fn cut_polygon(
    corners: Vec<egui::epaint::Vertex>,
    inside: impl Fn(Pos2) -> f32,
) -> Vec<egui::epaint::Vertex> {
    let mut out = Vec::with_capacity(corners.len() + 1);
    for (i, &p) in corners.iter().enumerate() {
        let q = corners[(i + 1) % corners.len()];
        let (dp, dq) = (inside(p.pos), inside(q.pos));
        if dp >= 0. {
            out.push(p);
        }
        if (dp >= 0.) != (dq >= 0.) {
            let t = dp / (dp - dq);
            let [a, b] = [p.color.to_array(), q.color.to_array()];
            let mix = |i: usize| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t).round() as u8;
            out.push(egui::epaint::Vertex {
                pos: p.pos + (q.pos - p.pos) * t,
                uv: p.uv + (q.uv - p.uv) * t,
                color: Color32::from_rgba_premultiplied(mix(0), mix(1), mix(2), mix(3)),
            });
        }
    }
    out
}

/// [`paint_lens_with`], with the photos of the `table` beside it at its
/// zoom, when given.
fn paint_lens_over(
    ui: &egui::Ui,
    lens: &Lens,
    sharp: Option<(egui::TextureId, [f32; 4])>,
    fitted: Option<(egui::TextureId, [f32; 4])>,
    size: [u32; 2],
    mark: Option<&CameraMark>,
    table: Option<TableUnder>,
) {
    let placed = lens.placed;
    let painter = lens_painter(ui, placed);
    let (pos, radius) = (placed.centre, placed.radius);
    let palette = crate::app::ui::theme::palette(ui.ctx());
    // Held open to the view's zoom, the glass clears to show the photo
    // under it, which is what it would show.
    let opaque = 1. - placed.clear;
    paint_body(&painter, pos, radius, placed.parked.is_some(), placed.clear);
    let backdrop = placed.backdrop.unwrap_or_else(|| palette.photo_backdrop());
    painter.circle_filled(pos, radius, backdrop.gamma_multiply(opaque));
    if let Some(on) = table {
        paint_table(&painter, placed, on.table, on.zoom, opaque, None);
    }
    let aim = &lens.shown;
    let sharp = sharp.filter(|(_, r)| aim.covered_by(*r, size));
    let mark = mark.filter(|_| sharp.is_some());
    // The glass, cut to the photo's edges, past which the backdrop shows: on
    // the table, to the part of it the photo drawn there shows, as a camera
    // preview standing in for a cropped edit shows more.
    let (centre, k) = (aim.centre, aim.k);
    let [x0, y0, w0, h0] = match (table, fitted) {
        (Some(_), Some((_, part))) => part,
        _ => [0., 0., size[0] as f32, size[1] as f32],
    };
    let glass_at = |x: f32, y: f32| pos + (Vec2::new(x, y) - Vec2::from(centre)) / k;
    let photo = Rect::from_min_max(glass_at(x0, y0), glass_at(x0 + w0, y0 + h0));
    // Only the part its view shows, where a pane or the crop cuts it off.
    let photo = match lens.seen {
        Some([x0, y0, x1, y1]) => {
            photo.intersect(Rect::from_min_max(glass_at(x0, y0), glass_at(x1, y1)))
        }
        None => photo,
    };
    // On the table, only the part of it its view shows.
    let photo = match table {
        Some(on) => {
            let to_glass = |p: Pos2| pos + (p - placed.aim) * on.zoom;
            photo.intersect(Rect::from_min_max(
                to_glass(on.seen.min),
                to_glass(on.seen.max),
            ))
        }
        None => photo,
    };
    let shown = clip_to(glass_circle(pos, radius), photo);
    let paint = |(texture, [x, y, w, h]): (egui::TextureId, [f32; 4]), alpha: f32| {
        if shown.len() < 3 {
            return;
        }
        let uv = |d: Vec2| Pos2::new((centre[0] + d.x * k - x) / w, (centre[1] + d.y * k - y) / h);
        let mut mesh = egui::Mesh::with_texture(texture);
        for (i, p) in shown.iter().enumerate() {
            mesh.vertices.push(egui::epaint::Vertex {
                pos: *p,
                uv: uv(*p - pos),
                color: Color32::WHITE.gamma_multiply(opaque * alpha),
            });
            if i >= 2 {
                mesh.add_triangle(0, i as u32 - 1, i as u32);
            }
        }
        painter.add(mesh);
    };
    // The 1:1 pixels fade in over the enlarged preview as they come in, so
    // the glass sharpens rather than snapping from soft to sharp. A new
    // photo, by its preview and size, starts from the preview.
    let key = egui::Id::new("lens-sharp")
        .with(fitted.map(|(t, _)| t))
        .with(size);
    let fade = ui
        .ctx()
        .animate_bool_with_time(key, sharp.is_some(), SHARPEN_TIME);
    match (sharp, fitted) {
        (Some(sharp), Some(fitted)) if fade < 1. => {
            paint(fitted, 1.);
            paint(sharp, fade);
        }
        (Some(sharp), _) => paint(sharp, 1.),
        (None, Some(fitted)) => paint(fitted, 1.),
        (None, None) => {}
    }
    // What the view drew on the photo, as its badges, over its pixels.
    if let Some(on) = table {
        paint_table(&painter, placed, on.table, on.zoom, opaque, Some(on.drawn));
    }
    let target = pos + Vec2::from(lens.aim.centre) / aim.k - Vec2::from(aim.centre) / aim.k;
    paint_held_mark(
        ui.ctx(),
        &painter,
        placed,
        target,
        radius / lens.context,
        !placed.off_photo,
    );
    let controls = placed.parked.map(|_| (lens.level, placed.badge_hot));
    paint_trim(&painter, pos, radius, controls);
    if let Some(tab) = &placed.faces {
        paint_faces_tab(&painter, tab);
    }
    if let Some(mark) = mark {
        let at = camera_mark(pos, radius, placed.parked.is_some());
        if placed.parked.is_none() {
            painter.circle_filled(at.center(), MARK_BADGE, BODY);
        }
        crate::app::ui::icons::paint_at(
            &painter,
            crate::app::ui::icons::Icon::Camera,
            at.center(),
            at.height(),
            Color32::from_gray(185),
        );
        if let Some(view) = placed.parked {
            let response = ui.interact(at.intersect(view), mark.id, egui::Sense::hover());
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &mark.tip)
            });
            response.on_hover_text(&mark.tip);
        }
    }
    // The glass sits beside the pointer, which marks the very point it
    // shows.
    if placed.parked.is_none() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        hide_cue(ui.ctx());
    }
}

/// Where the lens `placed` is painted: the parked loupe in its view, under
/// menus and other windows, and the lens that follows the pointer over
/// everything.
fn lens_painter(ui: &egui::Ui, placed: &Placed) -> egui::Painter {
    if let Some(view) = placed.parked {
        ui.painter().with_clip_rect(ui.clip_rect().intersect(view))
    } else {
        ui.ctx().layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            egui::Id::new("magnifier"),
        ))
    }
}

/// The lens `placed` with no photo of its own to show, as while the parked
/// loupe's photo loads with no preview to stand in for it
/// ([`Magnifier::wait`]): its body and trim as ever, the parked loupe's
/// naming `level`, around the `table` under it at its zoom, when given, or
/// else an empty glass with a sheen. The lens that follows the pointer shows
/// the pointer as a crosshair, as over a photo.
fn paint_waiting(ui: &egui::Ui, placed: &Placed, level: f32, table: Option<(&[Table], f32)>) {
    let painter = lens_painter(ui, placed);
    let (pos, radius) = (placed.centre, placed.radius);
    let palette = crate::app::ui::theme::palette(ui.ctx());
    let parked = placed.parked.is_some();
    paint_body(&painter, pos, radius, parked, 0.);
    let backdrop = placed.backdrop.unwrap_or_else(|| palette.photo_backdrop());
    painter.circle_filled(pos, radius, backdrop);
    match table {
        // Held, the glass widens towards the view's own zoom.
        Some((table, zoom)) => {
            paint_table(
                &painter,
                placed,
                table,
                zoom / placed.context.max(1.),
                1.,
                None,
            );
        }
        None => paint_sheen(&painter, pos, radius),
    }
    let mark = radius / placed.context.max(1.);
    paint_held_mark(ui.ctx(), &painter, placed, pos, mark, false);
    let controls = parked.then_some((level, placed.badge_hot));
    paint_trim(&painter, pos, radius, controls);
    if !parked {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        hide_cue(ui.ctx());
    }
}
/// The circle the parked loupe `placed` shows while held, or left where it
/// has nothing to magnify, as its glass widens: around what it will
/// magnify, at `target`, of radius `r`. It fades in as the glass widens.
/// Where no photo comes inside it (`on_photo` false), it stays, dimmed, as a
/// mark on the glass would, and it brightens and dims as it is carried on
/// and off the photos.
fn paint_held_mark(
    ctx: &egui::Context,
    painter: &egui::Painter,
    placed: &Placed,
    target: Pos2,
    r: f32,
    on_photo: bool,
) {
    let lit = ctx.animate_bool_with_time(egui::Id::new("magnifier-held-mark"), on_photo, SIDE_TIME);
    let held = placed.clear * (HELD_MARK_OFF + (1. - HELD_MARK_OFF) * lit);
    if held <= 0.01 {
        return;
    }
    let alpha = (held * 255.) as u8;
    painter.circle_stroke(
        target,
        r + 1.,
        Stroke::new(3., Color32::from_black_alpha(alpha / 2)),
    );
    painter.circle_stroke(
        target,
        r,
        Stroke::new(1.5, Color32::from_white_alpha(alpha)),
    );
}
/// How bright the held loupe's mark ([`paint_held_mark`]) is off the
/// photos, as a fraction of how bright it is over one.
const HELD_MARK_OFF: f32 = 0.35;

/// A soft light across the upper left of an empty glass of `radius` at
/// `centre`, as on the cue's glass ([`paint_cue`]), so it reads as glass
/// rather than a hole: faint, and fading out towards its edge.
fn paint_sheen(painter: &egui::Painter, centre: Pos2, radius: f32) {
    let at = centre + Vec2::new(-0.38, -0.42) * radius;
    let size = Vec2::new(0.62, 0.34) * radius;
    for k in 0..6 {
        let grow = 1. - k as f32 * 0.14;
        painter.add(egui::Shape::ellipse_filled(
            at,
            size * grow,
            Color32::from_white_alpha(4),
        ));
    }
}
/// Seconds the 1:1 pixels take to fade in over the enlarged preview.
const SHARPEN_TIME: f32 = 0.12;

impl Editor {
    /// The toolbar's loupe control, one split button as Before's is, and as
    /// Aperture's loupe carries its level: the loupe shows or hides the
    /// magnifier, the drop-down joined to it sets the level, which it names when
    /// `wide`. Choosing a level shows the magnifier. Both parts are disabled when
    /// there is nothing to magnify. Laid out right to left.
    pub(in crate::app) fn magnifier_controls(
        &mut self,
        ui: &mut egui::Ui,
        wide: bool,
        height: f32,
    ) {
        use crate::app::ui::design::Tone;
        use crate::app::ui::icons::{self, Icon};
        use crate::app::ui::widgets::{Joined, named, toolbar_segment};
        let chosen = self.view.magnifier.level;
        let level = self.view.magnifier.shown(self.magnifier_view());
        // Adapt to Zoom Changes shows a level above or below the one chosen,
        // for this zoom only, or with Track Eyes one fitted to the face.
        let raised = level != chosen;
        let fitted = self
            .view
            .magnifier
            .fitted_at(self.magnifier_view())
            .is_some();
        let blocked = self.magnifier_blocked();
        let usable = blocked.is_none();
        let why = blocked.unwrap_or_default();
        let on = usable && self.view.magnifier.on;
        let palette = crate::app::ui::theme::palette(ui.ctx());
        // As `toolbar_segment` tints its own text and icons.
        let ink = |r: &egui::Response| {
            palette.tone(if !usable {
                Tone::OUTLINE_STRONG
            } else if r.hovered() {
                Tone::STRONG
            } else {
                Tone::LABEL
            })
        };
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = 1.;
            // The drop-down, on the right: the level and a chevron, or short of
            // room the chevron alone, as Before's.
            let width = if wide {
                LEVEL_WIDTH
            } else {
                LEVEL_NARROW_WIDTH
            };
            let size = Vec2::new(width, height);
            let menu = toolbar_segment(ui, "", size, false, usable, 0, Joined::Right);
            let color = ink(&menu);
            let chevron = if wide {
                let label = ui.painter().text(
                    menu.rect.center() - Vec2::new(7., 0.),
                    egui::Align2::CENTER_CENTER,
                    LEVELS[level].1,
                    egui::FontId::proportional(text::LABEL),
                    color,
                );
                // An adapted level is dotted underneath, as a value that is
                // not the one set.
                if raised && usable {
                    let y = label.bottom() + 1.5;
                    let mut x = label.left() + 1.;
                    while x <= label.right() {
                        ui.painter().circle_filled(Pos2::new(x, y), 0.75, color);
                        x += 3.;
                    }
                }
                Pos2::new(menu.rect.right() - 10., menu.rect.center().y)
            } else {
                menu.rect.center()
            };
            icons::paint_at(ui.painter(), Icon::ChevronDown, chevron, 11., color);
            // Its label is painted, so `toolbar_segment` gave it no role.
            menu.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, usable, "Magnifier level")
            });
            let menu = named(menu, "Magnifier level");
            if usable {
                let tip = if raised && fitted {
                    format!(
                        "Magnifier level: {} (fitted to the face by Adapt to Zoom Changes; {} chosen)",
                        LEVELS[level].1, LEVELS[chosen].1
                    )
                } else if raised {
                    let how = if level > chosen { "raised" } else { "lowered" };
                    format!(
                        "Magnifier level: {} ({how} from {} for this zoom by Adapt to Zoom Changes)",
                        LEVELS[level].1, LEVELS[chosen].1
                    )
                } else {
                    format!("Magnifier level: {}", LEVELS[level].1)
                };
                let menu = menu.on_hover_text(tip);
                let view = self.magnifier_view();
                let eyes = self.magnifier_finds_eyes();
                egui::Popup::menu(&menu).show(|ui| {
                    if self.view.magnifier.menu(ui, view, eyes) && !self.view.magnifier.on {
                        self.toggle_magnifier();
                    }
                });
            } else {
                menu.on_hover_text(why);
            }
            let size = Vec2::new(BUTTON_WIDTH, height);
            // The magnifying glass, as before the split button.
            let button = toolbar_segment(ui, "", size, on, usable, 4, Joined::Left);
            button.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::Button, usable, on, "Magnifier")
            });
            let button = named(button, "Magnifier");
            if !usable {
                button.on_hover_text(why);
            } else if button
                .on_hover_text("Magnifier: enlarge the photo under the pointer · Shift+Z")
                .clicked()
            {
                self.toggle_magnifier();
            }
        });
    }
    /// Whether the magnifier's menu offers Track Eyes: while the catalog finds
    /// people in its photos.
    fn magnifier_finds_eyes(&mut self) -> bool {
        self.library_host().is_some_and(|mut l| l.finds_people())
    }
    /// Whether the parked loupe's menu offers Track Eyes over the photo open
    /// in Develop while it loads: as it will once it has, for a photo of the
    /// catalog while it finds people ([`Self::develop_magnifier_eyes_for`]).
    pub(in crate::app) fn magnifier_offers_eyes(&mut self) -> bool {
        (self.core.document.catalog_photo.is_some()
            || (self.reference_view() && self.reference.photo.is_some()))
            && self.magnifier_finds_eyes()
    }
    /// Why the magnifier can't be used now, if it can't: it reads full-resolution
    /// pixels (the edit's, or in the Library's Loupe the file's or an offline RAW's
    /// 1:1 preview), at any zoom.
    pub(in crate::app) fn magnifier_blocked(&self) -> Option<&'static str> {
        // The Loupe's own view magnifies the file, or an offline RAW's 1:1 preview.
        let nothing = self.core.module == crate::app::Module::Library
            && self.library_host_ref().is_some_and(|l| {
                l.loupe_open() && l.loupe_develops().is_none() && !l.loupe_zoomable()
            });
        nothing.then_some("Offline, with no 1:1 preview to magnify")
    }
    /// The view's zoom, in screen pixels per image pixel, as the toolbar names the
    /// magnifier's level by: Fit's until the photo's size is known.
    fn magnifier_view(&self) -> f32 {
        // Compare's sides zoom on their own: the active one's is named.
        if self.core.module == crate::app::Module::Library
            && let Some(library) = self.library_host_ref()
        {
            if library.compare_open() {
                return library.compare_magnifier_view().unwrap_or(0.);
            }
            // Survey's and the grid's photos: the one the lens was last over.
            if !library.loupe_open() {
                return library.hover_magnifier_view().unwrap_or(0.);
            }
        }
        if self.core.module == crate::app::Module::Develop
            && let Some((pane, photo, scale)) = self.view.develop_magnifier.scale
        {
            match pane {
                DevelopPane::Reference if self.reference_view() => {
                    return if self.reference.zoom.on {
                        self.reference.zoom.level
                    } else {
                        scale
                    };
                }
                DevelopPane::Before
                    if photo == self.core.document.catalog_photo
                        && !matches!(
                            self.view.compare,
                            crate::app::develop::before_after::Compare::Off
                                | crate::app::develop::before_after::Compare::CameraThumbnail
                        ) =>
                {
                    return if self.view.zoom.on {
                        self.view.zoom.level
                    } else {
                        scale
                    };
                }
                _ => {}
            }
        }
        if self.view.zoom.on {
            self.view.zoom.level
        } else {
            self.fit_level().unwrap_or(0.)
        }
    }
    /// The level the toolbar names: the one the lens shows at the view's zoom.
    #[cfg(test)]
    fn toolbar_magnifier_level(&self) -> f32 {
        self.view.magnifier.level(self.magnifier_view())
    }
    /// Once a frame, after the photo views: saves the session when a mode was
    /// chosen in one of them, so the next launch opens each view in its own.
    pub(in crate::app) fn remember_magnifier_mode(&mut self) {
        if std::mem::take(&mut self.view.magnifier.chosen) {
            self.save_session_deferred();
        }
    }
    /// The photo view the magnifier is in, whose own mode it shows.
    fn magnifier_screen(&self) -> Screen {
        match self.core.module {
            crate::app::Module::Develop => Screen::Develop,
            crate::app::Module::Library => match self.library_host_ref() {
                Some(l) if l.compare_open() => Screen::Compare,
                Some(l) if l.survey_open() => Screen::Survey,
                Some(l) if l.loupe_open() => Screen::Loupe,
                _ => Screen::Grid,
            },
        }
    }
    /// Has the magnifier show the mode chosen in the photo view it is in: as
    /// each module's views start to draw, once the keys and the bar that
    /// switch views have, and again for the cue at the end of the frame.
    pub(in crate::app) fn show_magnifier_in_view(&mut self) {
        let screen = self.magnifier_screen();
        self.view.magnifier.show_in(screen);
    }
    /// Shift+Z: shows or hides the magnifier, while it can be used.
    pub(in crate::app) fn toggle_magnifier(&mut self) {
        if self.magnifier_blocked().is_some() {
            return;
        }
        let magnifier = &mut self.view.magnifier;
        magnifier.on = !magnifier.on;
        magnifier.fresh = magnifier.on;
        let now_on = magnifier.on;
        self.sync_loupe_stored_mode();
        if !now_on {
            let magnifier = &mut self.view.magnifier;
            // Fitted to a face it no longer shows.
            magnifier.fitted = None;
            self.view.develop_magnifier.loupe = None;
            self.view.develop_magnifier.scale = None;
            self.preview.magnifier.clear();
            self.preview.before_magnifier.clear();
            self.core
                .renderer
                .clear_pane(crate::app::worker::Pane::Magnifier);
            self.core
                .renderer
                .clear_pane(crate::app::worker::Pane::BeforeMagnifier);
            // Survey's, the grid's and the filmstrip's photo goes too, even
            // where no view draws the lens to let it go.
            if let Some(mut library) = self.library_host() {
                library.release_hover_lens();
            }
        }
    }
    /// Once a frame, after the photo views: while the magnifier is on and
    /// follows the pointer, a small lens beside the pointer wherever the lens
    /// itself isn't drawn, in the views of photos it works in (Develop, the
    /// Library's Loupe, Compare and Survey, not the grid) and not over a
    /// dialog, so a key or button pressed away from the photo visibly does
    /// something. Not where the photo view keeps the
    /// pointer for something else (see [`hide_cue`]), nor while the loupe is
    /// parked, which shows itself.
    pub(in crate::app) fn magnifier_cue(&mut self, ctx: &egui::Context) {
        // A click in the view may have opened another this frame.
        self.show_magnifier_in_view();
        let magnifier = &mut self.view.magnifier;
        if !magnifier.on || !magnifier.follows() {
            return;
        }
        if std::mem::take(&mut magnifier.fresh) {
            ctx.request_repaint();
            return;
        }
        // Not in the grid, where most of the view isn't a photo.
        let in_view = match self.core.module {
            crate::app::Module::Develop => true,
            crate::app::Module::Library => self
                .library_host_ref()
                .is_some_and(|l| l.loupe_open() || l.compare_open() || l.survey_open()),
        };
        if !in_view
            || self.magnifier_blocked().is_some()
            || self.workspace_modal()
            || cue_hidden_this_frame(ctx)
        {
            return;
        }
        if let Some(pointer) = ctx.pointer_latest_pos() {
            paint_cue(ctx, pointer);
        }
    }
    /// Records the last magnified Develop pane's scale when it is not After;
    /// After's live zoom is read directly by [`Self::magnifier_view`].
    fn set_develop_magnifier_scale(
        &mut self,
        pane: DevelopPane,
        photo: Option<crate::catalog::PhotoId>,
        scale: f32,
    ) {
        self.view.develop_magnifier.scale =
            (pane != DevelopPane::After).then_some((pane, photo, scale));
    }
    /// Keeps the recorded scale of the Before or Reference pane last
    /// magnified current while the pointer is off it. Its Fit scale moves with
    /// the window, the Before/After layout, the Reference divider and the
    /// Reference photo, and [`Self::magnifier_view`] names the toolbar's level
    /// by it. While that pane isn't drawn, as while a replacement Reference
    /// photo decodes, the last scale stands.
    fn refresh_develop_magnifier_scale(&mut self, panes: [Option<&DevelopPaneInfo>; 3]) {
        let Some((pane, photo, scale)) = &mut self.view.develop_magnifier.scale else {
            return;
        };
        if let Some(info) = panes.into_iter().flatten().find(|i| i.pane == *pane) {
            *photo = info.photo_id;
            *scale = info.scale;
        }
    }
    /// The magnifier over the photos of Develop's filmstrip, as in the
    /// Library ([`crate::app::library::LibraryHost::hover_lens_ui`]), but
    /// over the photo open here, the lens that follows the pointer renders
    /// its edit as it stands, as over the photo itself: no preview of an
    /// edit under way is stored, and the camera's would show the photo
    /// unedited.
    pub(in crate::app) fn filmstrip_magnifier_ui(&mut self, ui: &egui::Ui) {
        let magnify = self.view.magnifier.on && self.magnifier_blocked().is_none();
        let open = self.core.document.catalog_photo;
        let follows = magnify && self.view.magnifier.follows();
        let live = follows
            .then(|| self.strip_live_pane(ui.ctx().pixels_per_point()))
            .flatten();
        self.sync_library_ui();
        let mut shown = None;
        if let (Some(core), Some(lib_ui)) = (
            self.core.library.as_deref_mut(),
            self.library_ui.as_deref_mut(),
        ) {
            let mut library = crate::app::library::LibraryHost { core, ui: lib_ui };
            library.hover_lens_ui(
                ui,
                magnify.then_some(&mut self.view.magnifier),
                true,
                self.view.minimap.corner,
                open.zip(live.as_ref())
                    .map(|(id, info)| (id, info.size[0] as f32 / info.size[1].max(1) as f32)),
            );
            if follows {
                shown = open.and_then(|id| library.hover_lens_live(ui, id));
            }
        }
        self.take_library_messages();
        let (Some((at, view, table)), Some(mut info)) = (shown, live) else {
            return;
        };
        let ppp = ui.ctx().pixels_per_point();
        info.rect = at;
        info.clip = view;
        info.area = view;
        info.scale = view_scale(at, info.size, ppp);
        let hover = ui.ctx().pointer_hover_pos();
        // Kept in the window: at its bottom edge, the glass would otherwise be
        // cut in half.
        let Some(placed) = self
            .view
            .magnifier
            .under_pointer(ui, hover, at, view, info.scale, false)
            .map(|p| p.kept_in(ui.ctx().content_rect()))
        else {
            return;
        };
        if let Some(zoom) = self.render_and_paint_lens_with(ui, &placed, &info, ppp, Some(&table))
            && let (Some(core), Some(lib_ui)) = (
                self.core.library.as_deref_mut(),
                self.library_ui.as_deref_mut(),
            )
        {
            crate::app::library::LibraryHost { core, ui: lib_ui }
                .note_hover_lens_live_zoom(info.scale, zoom);
        }
    }
    /// The edit of the photo open, as it stands, for the lens over its
    /// thumbnail in the filmstrip: what the thumbnail shows, whatever the
    /// view shows of it (Before, or the whole photo around the crop being
    /// drawn). Its place is the thumbnail's, set once that is known. None
    /// while its image loads.
    fn strip_live_pane(&self, ppp: f32) -> Option<DevelopPaneInfo> {
        if self.core.document.loading() {
            return None;
        }
        let image = self.core.document.largest().cloned()?;
        // Switched-off panels left out, as the thumbnail renders them: with
        // Transform off, a stored Constrain Crop would otherwise frame the
        // lens smaller than the photo rendered.
        let recipe = self.settings_on_screen().as_rendered().into_owned();
        let geom_image = self
            .effective_image_for(&recipe)
            .unwrap_or_else(|| image.clone());
        let g = Geometry::new(&geom_image, &recipe, 0);
        let size = [g.width, g.height];
        let max_edge = self.render_edges(&g).fit;
        let rect = Rect::NOTHING;
        // The view's render stands in until the lens's lands only while it
        // shows this edit: not the camera's JPEG before the first render,
        // Before alone, the whole photo around the crop being drawn, or a
        // slider's Alt view.
        let fitted = self
            .preview
            .texture
            .as_ref()
            .filter(|_| {
                !self.preview.embedded
                    && !self.view.compare.renders_before_alone()
                    && !self.view.is(crate::app::develop::state::Tool::Crop)
                    && !self.preview.texture_alt_view
            })
            .map(|t| t.id());
        Some(DevelopPaneInfo {
            pane: DevelopPane::After,
            render_pane: crate::app::worker::Pane::Magnifier,
            image,
            recipe,
            photo_id: self.core.document.catalog_photo,
            rect,
            clip: rect,
            area: rect,
            fitted,
            max_edge,
            size,
            scale: view_scale(rect, size, ppp),
            hovered: false,
            dragged: false,
        })
    }
    /// Draws the magnifier over Develop's photos (the edit, Before in
    /// Before/After views, and Reference in Reference View) when it is on and
    /// either parked or the pointer is over a photo, and asks for its regions.
    pub(in crate::app) fn magnifier_ui(
        &mut self,
        ui: &mut egui::Ui,
        main_area: Rect,
        main: Option<DevelopViewport>,
    ) {
        let ppp = ui.ctx().pixels_per_point();
        let minimap = self.view.minimap.corner;
        let reference = self.reference_pane_info(ppp);
        let (after, before) = match &main {
            Some(vp) => self.main_pane_infos(vp, ppp),
            None => (None, None),
        };
        self.refresh_develop_magnifier_scale([after.as_ref(), before.as_ref(), reference.as_ref()]);
        if let Some(after) = &after {
            self.view.magnifier.note_size(after.size);
        }
        if self.view.magnifier.follows() {
            self.view.develop_magnifier.loupe = None;
            if reference.as_ref().is_some_and(|r| r.dragged) {
                hide_cue(ui.ctx());
                return;
            }
            // Anywhere on a photo's canvas, around the photo too, as on a
            // table; only the app's controls around it put the lens away.
            if let (Some(ref_info), Some(pos)) = (&reference, ui.ctx().pointer_hover_pos())
                && ref_info.hovered
                && ref_info.clip.contains(pos)
            {
                self.set_develop_magnifier_scale(ref_info.pane, ref_info.photo_id, ref_info.scale);
                let none = Eyes::default();
                if let Some(placed) = self.view.magnifier.place_on_canvas(
                    ui,
                    Some(pos),
                    ref_info.rect,
                    ref_info.clip,
                    ref_info.scale,
                    minimap,
                    &none,
                ) {
                    self.render_and_paint_lens(ui, &placed, ref_info, ppp);
                }
                return;
            }
            let (Some(vp), Some(after)) = (&main, &after) else {
                return;
            };
            if vp.dragged || vp.on_minimap {
                return;
            }
            let Some(pos) = vp.hover else {
                return;
            };
            // Before where it shows beside the edit and is nearer the
            // pointer, as in the gap between the two sides, and otherwise
            // the edit. The lens shows over both sides and the gap.
            let target = match &before {
                Some(b) if b.clip.distance_sq_to_pos(pos) < after.clip.distance_sq_to_pos(pos) => b,
                _ => after,
            };
            let canvas = before
                .as_ref()
                .map_or(after.clip, |b| after.clip.union(b.clip));
            let none = Eyes::default();
            self.set_develop_magnifier_scale(target.pane, target.photo_id, target.scale);
            let Some(placed) = self.view.magnifier.place_on_canvas(
                ui,
                Some(pos),
                target.rect,
                canvas,
                target.scale,
                minimap,
                &none,
            ) else {
                return;
            };
            self.render_and_paint_lens(ui, &placed, target, ppp);
            // Side by side, the other side shows the same point.
            let other = if std::ptr::eq(target, after) {
                before.as_ref()
            } else {
                Some(after)
            };
            if matches!(
                self.view.compare,
                crate::app::develop::before_after::Compare::SideBySide(_)
            ) && let Some(other) = other
                && let Some(mirror) =
                    mirrored_develop_lens(&self.view.magnifier, &placed, target, other, ppp)
            {
                self.render_and_paint_lens(ui, &mirror, other, ppp);
            }
            return;
        }
        // Parked loupe across whichever Develop panes are visible. Keep the
        // Reference well in `room` even while a new reference photo decodes so
        // the parked loupe doesn't jump to Active and back.
        let ref_area = reference.as_ref().map(|r| r.area).or_else(|| {
            self.reference_view()
                .then_some(self.reference.area)
                .flatten()
        });
        let main_room = main.as_ref().map_or(main_area, |vp| {
            vp.panes
                .before
                .map_or(vp.panes.after.area, |b| vp.panes.after.area.union(b.area))
        });
        let room = ref_area.map_or(main_room, |b| main_room.union(b));
        let saved_clip = ui.clip_rect();
        if ref_area.is_some() {
            ui.set_clip_rect(saved_clip.union(room));
        }
        let shown = main.as_ref().and_then(|vp| vp.shown);
        self.parked_develop_magnifier_ui(
            ui, room, main_room, minimap, ppp, after, before, reference, ref_area, shown,
        );
        ui.set_clip_rect(saved_clip);
    }
    /// Draws the magnifier while the main Develop photo is still loading (or
    /// failed to load): Reference View still magnifies when open and loaded,
    /// while a parked loupe over the loading photo waits or shows empty.
    pub(in crate::app) fn magnifier_waiting_ui(
        &mut self,
        ui: &mut egui::Ui,
        area: Rect,
        failed: bool,
        stand_in: Option<crate::app::develop::viewport::Placeholder>,
    ) {
        let ppp = ui.ctx().pixels_per_point();
        let minimap = self.view.minimap.corner;
        let reference = self.reference_pane_info(ppp);
        self.refresh_develop_magnifier_scale([None, None, reference.as_ref()]);
        if self.view.magnifier.follows() {
            self.view.develop_magnifier.loupe = None;
            if let Some(ref_info) = &reference {
                if ref_info.dragged {
                    hide_cue(ui.ctx());
                    return;
                }
                if let Some(pos) = ui.ctx().pointer_hover_pos()
                    && ref_info.hovered
                    && ref_info.clip.contains(pos)
                {
                    self.set_develop_magnifier_scale(
                        ref_info.pane,
                        ref_info.photo_id,
                        ref_info.scale,
                    );
                    let none = Eyes::default();
                    if let Some(placed) = self.view.magnifier.place_on_canvas(
                        ui,
                        Some(pos),
                        ref_info.rect,
                        ref_info.clip,
                        ref_info.scale,
                        minimap,
                        &none,
                    ) {
                        self.render_and_paint_lens(ui, &placed, ref_info, ppp);
                    }
                    return;
                }
            }
            return;
        }
        let ref_area = reference.as_ref().map(|r| r.area).or_else(|| {
            self.reference_view()
                .then_some(self.reference.area)
                .flatten()
        });
        let room = ref_area.map_or(area, |r| area.union(r));
        let saved_clip = ui.clip_rect();
        if ref_area.is_some() {
            ui.set_clip_rect(saved_clip.union(room));
        }
        let show_ref = if let Some(ref_info) = &reference {
            if self.view.magnifier.shows_under_glass() {
                let centre = self.view.magnifier.parked_centre(room, minimap);
                ref_info.clip.distance_sq_to_pos(centre) < area.distance_sq_to_pos(centre)
            } else {
                let pointer = ui.ctx().pointer_hover_pos().filter(|p| {
                    !self
                        .view
                        .develop_magnifier
                        .loupe
                        .is_some_and(|l| l.contains(*p))
                });
                if let Some(p) = pointer
                    && ref_info.hovered
                    && ref_info.clip.contains(p)
                    && ref_info.rect.contains(p)
                {
                    self.view.develop_magnifier.parked = DevelopPane::Reference;
                } else if let Some(p) = pointer
                    && on_stand_in(ui, stand_in, p)
                {
                    // The open photo's preview shows while it loads: the
                    // pointer on it is on that photo.
                    self.view.develop_magnifier.parked = DevelopPane::After;
                }
                self.view.develop_magnifier.parked == DevelopPane::Reference
            }
        } else {
            false
        };
        if show_ref && let Some(ref_info) = reference {
            self.parked_develop_magnifier_ui(
                ui,
                room,
                area,
                minimap,
                ppp,
                None,
                None,
                Some(ref_info),
                ref_area,
                None,
            );
        } else {
            self.view.develop_magnifier.scale = None;
            let people = self.magnifier_offers_eyes();
            let over_ref_well = ref_area.is_some_and(|r| {
                self.view.magnifier.shows_under_glass() && {
                    let centre = self.view.magnifier.parked_centre(room, minimap);
                    r.distance_sq_to_pos(centre) < area.distance_sq_to_pos(centre)
                }
            });
            let drawn = if over_ref_well {
                if self.reference_loading() {
                    self.view.magnifier.wait(ui, room, minimap, people)
                } else {
                    self.view.magnifier.empty(ui, room, minimap, people)
                }
            } else if failed {
                self.view.magnifier.empty(ui, room, minimap, people)
            } else if let Some((texture, at, size)) = self.develop_stand_in(stand_in) {
                // The preview shown stands in, enlarged, while the photo loads.
                let eyes = self.develop_stand_in_eyes(stand_in, people);
                self.view
                    .magnifier
                    .stand_in(ui, texture, at, size, room, minimap, &eyes)
            } else {
                self.view.magnifier.wait(ui, room, minimap, people)
            };
            self.view.develop_magnifier.loupe = drawn.map(|p| p.bounds());
        }
        ui.set_clip_rect(saved_clip);
    }
    /// The parked loupe's glass over the open photo while it has no pane to
    /// sample: `waiting` for it to load, the preview `shown` until its
    /// full-size decode, the camera's JPEG or a half-size render, stands in,
    /// enlarged, and with none it waits empty; not waiting, as when it
    /// couldn't be opened, the glass is empty.
    fn main_loading_glass(
        &mut self,
        ui: &egui::Ui,
        room: Rect,
        minimap: Corner,
        waiting: bool,
        shown: Option<crate::app::develop::viewport::Placeholder>,
    ) -> Option<Placed> {
        let people = self.magnifier_offers_eyes();
        if !waiting {
            self.view.develop_magnifier.scale = None;
            return self.view.magnifier.empty(ui, room, minimap, people);
        }
        match self.develop_stand_in(shown) {
            Some((texture, at, size)) => {
                let eyes = self.develop_stand_in_eyes(shown, people);
                self.view
                    .magnifier
                    .stand_in(ui, texture, at, size, room, minimap, &eyes)
            }
            None => self.view.magnifier.wait(ui, room, minimap, people),
        }
    }
    /// The preview `stand_in` (its texture, where it and the photo are on
    /// the screen, and its size) that
    /// the parked loupe shows enlarged while the open photo loads, and the
    /// size the photo is taken to have meanwhile: the long edge the catalog
    /// records for it, or the last photo's.
    fn develop_stand_in(
        &mut self,
        stand_in: Option<crate::app::develop::viewport::Placeholder>,
    ) -> Option<(egui::TextureId, StandInAt, [u32; 2])> {
        let crate::app::develop::viewport::Placeholder {
            texture,
            shape,
            at,
            seen,
            photo,
            ..
        } = stand_in?;
        let id = self.core.document.catalog_photo?;
        let library = self.core.library.as_ref()?;
        let path = library.photo(id)?.path.clone();
        let catalog = library.session.catalog();
        let long = self.view.magnifier.guess_long(id, &path, || {
            let info = catalog.photo_info(id).ok().flatten()?;
            info.dimensions.map(|(w, h)| w.max(h))
        })?;
        let drawn = StandInAt { at, seen, photo };
        Some((texture, drawn, stand_in_size(long, shape)?))
    }
    /// What Track Eyes shows on the preview `stand_in` standing in for the
    /// open photo while it loads, as fractions of where it is drawn: on the
    /// stored render of its edit, its faces placed through that edit as the
    /// Library places them on its renders; on the Library's preview of a
    /// photo shown as its file holds it, as they were found. On the
    /// Library's preview of a photo it develops, which may not show its
    /// edit, they can't be placed until the photo is open
    /// ([`Eyes::Placing`]). `people` is whether finding people is on.
    fn develop_stand_in_eyes(
        &mut self,
        stand_in: Option<crate::app::develop::viewport::Placeholder>,
        people: bool,
    ) -> Eyes {
        use crate::app::library::people::Shows;
        let off = if people { Eyes::Unread } else { Eyes::Off };
        let (Some(stand_in), Some(id)) = (stand_in, self.core.document.catalog_photo) else {
            return off;
        };
        if !self.view.magnifier.tracks_eyes() {
            return off;
        }
        let identity = self
            .core
            .stand_ins
            .opened()
            .filter(|(opened, _)| stand_in.stored && *opened == id)
            .map(|(_, identity)| identity.clone());
        let Some(mut library) = self.library_host() else {
            return off;
        };
        match identity {
            Some(identity) => {
                library.library_magnifier_eyes(true, id, stand_in.at, Shows::Rendered(&identity))
            }
            None if !stand_in.stored
                && library
                    .photo(id)
                    .cloned()
                    .is_some_and(|p| !library.develops(&p)) =>
            {
                library.library_magnifier_eyes(true, id, stand_in.at, Shows::AsFound)
            }
            None => Eyes::Placing,
        }
    }
    /// Places and paints the single parked loupe across whichever Develop panes
    /// are visible in `room`.
    #[allow(clippy::too_many_arguments)]
    fn parked_develop_magnifier_ui(
        &mut self,
        ui: &egui::Ui,
        room: Rect,
        main_area: Rect,
        minimap: Corner,
        ppp: f32,
        after: Option<DevelopPaneInfo>,
        before: Option<DevelopPaneInfo>,
        reference: Option<DevelopPaneInfo>,
        ref_area: Option<Rect>,
        shown: Option<crate::app::develop::viewport::Placeholder>,
    ) {
        // The filmstrip feeds the parked loupe: another photo there shows in
        // it, and this one shows the point the pointer is on.
        let mut strip_point = None;
        if let (Some(core), Some(lib_ui)) = (
            self.core.library.as_deref_mut(),
            self.library_ui.as_deref_mut(),
        ) {
            let open = self.core.document.catalog_photo;
            let mut library = crate::app::library::LibraryHost { core, ui: lib_ui };
            if library.hover_lens_parked(ui, &mut self.view.magnifier, open, room, minimap) {
                self.view.develop_magnifier.loupe = None;
                self.view.develop_magnifier.scale = None;
                return;
            }
            strip_point = open.and_then(|id| library.hover_lens_point_on(ui, id));
        }
        if after.is_none() && reference.is_none() {
            // The next photo's preview shows before its full image is decoded;
            // with CameraThumbnail alone (or after a failed refinement) and no
            // loading Reference, show empty glass rather than spinning forever.
            let waiting = self.reference_loading()
                || self.preview.refining_full
                || (self.core.document.loading()
                    && !matches!(
                        self.view.compare,
                        crate::app::develop::before_after::Compare::CameraThumbnail
                    ));
            let drawn = self.main_loading_glass(ui, room, minimap, waiting, shown);
            self.view.develop_magnifier.loupe = drawn.map(|p| p.bounds());
            return;
        }
        let has_before_pane = matches!(
            self.view.compare,
            crate::app::develop::before_after::Compare::SideBySide(_)
                | crate::app::develop::before_after::Compare::Split(_)
        );
        let mut selectable: Vec<&DevelopPaneInfo> = Vec::with_capacity(3);
        if has_before_pane && let Some(b) = &before {
            selectable.push(b);
        }
        if let Some(a) = &after {
            selectable.push(a);
        }
        if let Some(r) = &reference {
            selectable.push(r);
        }
        // Require the pointer to be over actual photo pixels inside the pane's
        // clip so hovering a letterbox margin never switches tracked panes, and
        // Split picks the visible half (Before or After) before aiming/eyes.
        let pane_contains = |pane: &DevelopPaneInfo, p: Pos2| {
            pane.hovered && pane.clip.contains(p) && pane.rect.contains(p)
        };
        let main_waiting = self.preview.refining_full
            || (self.core.document.loading()
                && !matches!(
                    self.view.compare,
                    crate::app::develop::before_after::Compare::CameraThumbnail
                ));
        // The filmstrip's point is on the open photo. With no pane of it to
        // sample, the loupe waits or stays empty rather than showing that
        // point on Reference.
        if strip_point.is_some() && after.is_none() {
            let people = self.magnifier_offers_eyes();
            let drawn = if main_waiting {
                self.view.magnifier.wait(ui, room, minimap, people)
            } else {
                self.view.develop_magnifier.scale = None;
                self.view.magnifier.empty(ui, room, minimap, people)
            };
            self.view.develop_magnifier.loupe = drawn.map(|p| p.bounds());
            return;
        }
        if strip_point.is_none() && self.view.magnifier.shows_under_glass() {
            let centre = self.view.magnifier.parked_centre(room, minimap);
            let loaded_dist = selectable
                .iter()
                .map(|pane| pane.clip.distance_sq_to_pos(centre))
                .fold(f32::INFINITY, f32::min);
            if reference.is_none()
                && let Some(ref_well) = ref_area
                && ref_well.distance_sq_to_pos(centre) < loaded_dist
            {
                let people = self.magnifier_offers_eyes();
                let drawn = if self.reference_loading() {
                    self.view.magnifier.wait(ui, room, minimap, people)
                } else {
                    self.view.develop_magnifier.scale = None;
                    self.view.magnifier.empty(ui, room, minimap, people)
                };
                self.view.develop_magnifier.loupe = drawn.map(|p| p.bounds());
                return;
            }
            if after.is_none() && main_area.distance_sq_to_pos(centre) < loaded_dist {
                let drawn = self.main_loading_glass(ui, room, minimap, main_waiting, shown);
                self.view.develop_magnifier.loupe = drawn.map(|p| p.bounds());
                return;
            }
        }
        let chosen = if strip_point.is_some()
            && let Some(a) = &after
        {
            a
        } else if self.view.magnifier.shows_under_glass() {
            let centre = self.view.magnifier.parked_centre(room, minimap);
            selectable
                .iter()
                .copied()
                .min_by(|a, b| {
                    a.clip
                        .distance_sq_to_pos(centre)
                        .total_cmp(&b.clip.distance_sq_to_pos(centre))
                })
                .expect("selectable is non-empty")
        } else {
            let pointer = ui.ctx().pointer_hover_pos().filter(|p| {
                !self
                    .view
                    .develop_magnifier
                    .loupe
                    .is_some_and(|l| l.contains(*p))
            });
            if let Some(p) = pointer
                && let Some(hit) = selectable
                    .iter()
                    .copied()
                    .find(|pane| pane_contains(pane, p))
            {
                self.view.develop_magnifier.parked = hit.pane;
            } else if let Some(p) = pointer
                && after.is_none()
                && on_stand_in(ui, shown, p)
            {
                // Before its full-size decode, the open photo shows as its
                // camera JPEG or a half-size render: the pointer on that is
                // on the open photo.
                self.view.develop_magnifier.parked = DevelopPane::After;
            }
            let kept = self.view.develop_magnifier.parked;
            // While a replacement Reference photo is decoding and the pointer
            // hasn't moved onto another photo, keep the loupe waiting on
            // Reference rather than jumping to Active.
            if kept == DevelopPane::Reference
                && reference.is_none()
                && ref_area.is_some()
                && self.reference_loading()
            {
                let people = self.magnifier_offers_eyes();
                self.view.develop_magnifier.loupe = self
                    .view
                    .magnifier
                    .wait(ui, room, minimap, people)
                    .map(|p| p.bounds());
                return;
            }
            if kept != DevelopPane::Reference && after.is_none() {
                let drawn = self.main_loading_glass(ui, room, minimap, main_waiting, shown);
                self.view.develop_magnifier.loupe = drawn.map(|p| p.bounds());
                return;
            }
            selectable
                .iter()
                .copied()
                .find(|pane| pane.pane == kept)
                .or(after.as_ref())
                .unwrap_or(selectable[0])
        };
        self.set_develop_magnifier_scale(chosen.pane, chosen.photo_id, chosen.scale);
        let eyes = self.develop_magnifier_eyes_for(chosen.photo_id, &chosen.image, &chosen.recipe);
        let hover = ui
            .ctx()
            .pointer_hover_pos()
            .filter(|p| pane_contains(chosen, *p));
        let magnifier = &mut self.view.magnifier;
        let placed = match strip_point {
            Some(at) => {
                let shows = chosen.rect.lerp_inside(at);
                Some(magnifier.place_showing(
                    ui,
                    shows,
                    chosen.rect,
                    room,
                    chosen.scale,
                    minimap,
                    &eyes,
                ))
            }
            None => magnifier.place(ui, hover, chosen.rect, room, chosen.scale, minimap, &eyes),
        };
        self.view.develop_magnifier.loupe = placed.as_ref().map(Placed::bounds);
        let Some(placed) = placed else {
            return;
        };
        self.render_and_paint_lens(ui, &placed, chosen, ppp);
    }
    /// Builds [`DevelopPaneInfo`] for the Reference panel when it is open and
    /// its photo is developed and drawn.
    fn reference_pane_info(&self, ppp: f32) -> Option<DevelopPaneInfo> {
        if self.core.module != crate::app::Module::Develop || !self.reference_view() {
            return None;
        }
        let drawn = self.reference.drawn.as_ref()?;
        let side = self.reference_side()?;
        // Wait for the full-resolution decode before offering native 1×..8×
        // magnification; an interim half-size decode must not be labeled 1×.
        if !side.full {
            return None;
        }
        let recipe = if side.recipe.panels.all_on() {
            side.recipe
        } else {
            side.recipe.as_rendered().into_owned()
        };
        let geom_image = self.reference_effective_image(&side.image, &recipe);
        let g = Geometry::new(&geom_image, &recipe, 0);
        let size = [g.width, g.height];
        let scale = view_scale(drawn.shown.photo, size, ppp);
        let max_edge = crate::app::develop::workflow::render_edges(
            &self.reference.zoom,
            self.reference.viewport,
            &g,
        )
        .fit;
        Some(DevelopPaneInfo {
            pane: DevelopPane::Reference,
            render_pane: crate::app::worker::Pane::Magnifier,
            image: side.image,
            recipe,
            photo_id: self.reference.photo,
            rect: drawn.shown.photo,
            clip: drawn.shown.clip,
            area: drawn.shown.clip,
            fitted: self.preview.reference.texture.as_ref().map(|t| t.id()),
            max_edge,
            size,
            scale,
            hovered: drawn.response.hovered(),
            dragged: drawn.response.dragged(),
        })
    }
    /// Builds [`DevelopPaneInfo`] for the main Develop photo (After or
    /// BeforeOnly) and, when Before shows beside it, for Before.
    fn main_pane_infos(
        &self,
        vp: &DevelopViewport,
        ppp: f32,
    ) -> (Option<DevelopPaneInfo>, Option<DevelopPaneInfo>) {
        let Some(image) = self.core.document.largest().cloned() else {
            return (None, None);
        };
        let recipe = self.effective_recipe();
        let effective = self
            .effective_image_for(&recipe)
            .unwrap_or_else(|| image.clone());
        let g = Geometry::new(&effective, &recipe, 0);
        let size = [g.width, g.height];
        let scale = view_scale(vp.rect, size, ppp);
        let max_edge = self.render_edges(&g).fit;
        let (pane, render_pane) = if self.view.compare.renders_before_alone() {
            (
                DevelopPane::Before,
                crate::app::worker::Pane::BeforeMagnifier,
            )
        } else {
            (DevelopPane::After, crate::app::worker::Pane::Magnifier)
        };
        let after = DevelopPaneInfo {
            pane,
            render_pane,
            image: image.clone(),
            recipe,
            photo_id: self.core.document.catalog_photo,
            rect: vp.rect,
            clip: vp.panes.after.clip,
            area: vp.panes.after.area,
            fitted: self.preview.texture.as_ref().map(|t| t.id()),
            max_edge,
            size,
            scale,
            hovered: vp.hovered,
            dragged: vp.dragged,
        };
        let before = vp
            .panes
            .before
            .zip(vp.before_rect)
            .map(|(before_pane, before_rect)| {
                let recipe = self.before_settings_rendered();
                let before_eff = self
                    .effective_image_for(&recipe)
                    .unwrap_or_else(|| image.clone());
                let g = Geometry::new(&before_eff, &recipe, 0);
                let size = [g.width, g.height];
                let scale = view_scale(before_rect, size, ppp);
                let max_edge = self.render_edges(&g).fit;
                DevelopPaneInfo {
                    pane: DevelopPane::Before,
                    render_pane: crate::app::worker::Pane::BeforeMagnifier,
                    image,
                    recipe,
                    photo_id: self.core.document.catalog_photo,
                    rect: before_rect,
                    clip: before_pane.clip,
                    area: before_pane.area,
                    fitted: self.preview.before.texture.as_ref().map(|t| t.id()),
                    max_edge,
                    size,
                    scale,
                    hovered: vp.hovered,
                    dragged: vp.dragged,
                }
            });
        (Some(after), before)
    }
    /// Schedules the magnifier render for `placed` over `info` and paints the
    /// lens.
    fn render_and_paint_lens(
        &mut self,
        ui: &egui::Ui,
        placed: &Placed,
        info: &DevelopPaneInfo,
        ppp: f32,
    ) {
        self.render_and_paint_lens_with(ui, placed, info, ppp, None);
    }
    /// Schedules the magnifier render for `placed` over `info` and paints the
    /// lens, over `table` when given (returning the table zoom for the gap
    /// between thumbnails).
    fn render_and_paint_lens_with(
        &mut self,
        ui: &egui::Ui,
        placed: &Placed,
        info: &DevelopPaneInfo,
        ppp: f32,
        table: Option<&[Table]>,
    ) -> Option<f32> {
        let level = self.view.magnifier.level_of(placed, info.scale);
        let lens = placed.lens_on_table(info.rect, info.size, level, ppp)?;
        // The lens that follows the pointer shows only what its pane shows:
        // in the gap between Side by Side's sides, the backdrop rather than
        // pixels both panes cut off. The parked loupe shows the photo around
        // its point wherever the pane cuts it.
        let lens = match placed.parked {
            None => lens.seen_in(info.rect, info.clip, info.size),
            Some(_) => lens,
        };
        self.schedule_magnifier(
            info.render_pane,
            info.pane,
            info.image.clone(),
            info.recipe.clone(),
            lens.region(info.size),
            level < 1.,
            info.max_edge,
        );
        let magnifier = self.magnifier_preview(info.render_pane);
        let sharp = magnifier
            .texture
            .as_ref()
            .zip(magnifier.shown)
            .map(|(t, r)| (t.id(), r.map(|v| v as f32)));
        match table {
            Some(table) => {
                let [w, h] = info.size.map(|v| v as f32);
                let fitted = info.fitted.map(|t| (t, [0., 0., w, h]));
                Some(paint_lens_on_table(
                    ui, &lens, sharp, fitted, info.size, None, info.rect, info.rect, info.clip,
                    table,
                ))
            }
            None => {
                paint_lens(ui, &lens, sharp, info.fitted, info.size);
                None
            }
        }
    }
    /// Drops any pending or cached magnifier render that belonged to the
    /// Reference panel so a closed, replaced, or removed reference photo is
    /// neither uploaded late nor kept alive by the shared magnifier lane. When
    /// `keep_scale` is true (a replacement Reference is decoding), the toolbar
    /// retains the previous Reference scale until the new photo is ready.
    pub(in crate::app) fn clear_reference_magnifier(&mut self, keep_scale: bool) {
        if self.preview.magnifier.source == Some(DevelopPane::Reference) {
            self.preview.magnifier.clear();
            self.core
                .renderer
                .clear_pane(crate::app::worker::Pane::Magnifier);
        }
        if !keep_scale
            && self
                .view
                .develop_magnifier
                .scale
                .is_some_and(|(pane, _, _)| pane == DevelopPane::Reference)
        {
            self.view.develop_magnifier.scale = None;
        }
    }
    /// The magnifier preview holding renders for `pane`.
    fn magnifier_preview(&self, pane: crate::app::worker::Pane) -> &MagnifierPreview {
        match pane {
            crate::app::worker::Pane::BeforeMagnifier => &self.preview.before_magnifier,
            _ => &self.preview.magnifier,
        }
    }
    fn magnifier_preview_mut(&mut self, pane: crate::app::worker::Pane) -> &mut MagnifierPreview {
        match pane {
            crate::app::worker::Pane::BeforeMagnifier => &mut self.preview.before_magnifier,
            _ => &mut self.preview.magnifier,
        }
    }
    /// What Track Eyes shows on `photo` (`image` developed with `recipe`): its
    /// faces placed through the edit, as Develop places its tools', so they
    /// follow its crop, turn and transforms, as fractions of the whole photo's
    /// place in the view. Looked up only while the loupe is parked: the lens
    /// that follows the pointer has no menu of its own.
    fn develop_magnifier_eyes_for(
        &mut self,
        photo: Option<crate::catalog::PhotoId>,
        image: &CameraImage,
        recipe: &Recipe,
    ) -> Eyes {
        let tracks = self.view.magnifier.tracks_eyes();
        if self.view.magnifier.follows() {
            return Eyes::default();
        }
        let Some(photo) = photo else {
            return Eyes::Off;
        };
        let Some(mut library) = self.library_host() else {
            return Eyes::Off;
        };
        if !tracks {
            // Whether finding people is on, for the menu, without placing faces.
            return library.magnifier_eyes(false, photo, 1., 1., |_| None);
        }
        let map = crate::develop::ViewMapping::new(image, recipe);
        // Develop's image space is the camera's default crop, turned: the
        // faces show only where the preview they were found in has its shape.
        let found = map.frame().aspect();
        let view = map.geometry.width as f32 / map.geometry.height.max(1) as f32;
        library.magnifier_eyes(true, photo, found, view, |p| map.to_view_in_front(p))
    }
    /// Renders the magnifier's region in `pane`, unless that job is already
    /// rendered or on its way, for a lens that shows it `minified`, below 1×.
    #[allow(clippy::too_many_arguments)]
    fn schedule_magnifier(
        &mut self,
        pane: crate::app::worker::Pane,
        source: DevelopPane,
        image: Arc<CameraImage>,
        recipe: Recipe,
        region: [u32; 4],
        minified: bool,
        max_edge: u32,
    ) {
        // Switched-off panels left out, as the edit's.
        let recipe = if recipe.panels.all_on() {
            recipe
        } else {
            recipe.as_rendered().into_owned()
        };
        let ai = self.shown_ai_source_for(&image, &recipe);
        let measure_crop = if source == DevelopPane::Reference {
            None
        } else {
            self.measure_crop(&recipe)
        };
        let filters_gen = self.core.extensions.filters.generation();
        let sdr_rendition = self.core.session.sdr_rendition;
        let job = MagnifierJob {
            image,
            recipe,
            measure_crop,
            ai,
            region,
            monitor: self.view.display_profile(),
            clipping: self.view.clipping.overlay(),
            filters_gen,
            sdr_rendition,
        };
        // A GPU render is presented with the sampler of its level's side of
        // 1×, so crossing it renders again, though the region is the same
        // where it is the whole photo.
        let magnifier = self.magnifier_preview(pane);
        if magnifier.source == Some(source)
            && magnifier.submitted.as_ref() == Some(&job)
            && magnifier.minified == minified
        {
            return;
        }
        let filters = self.core.extensions.filters.resolve(&job.recipe);
        self.preview.note_start();
        let magnifier = self.magnifier_preview_mut(pane);
        // Switching a lane to another pane, another photo, or a different
        // effective coordinate frame (1× <-> 2× AI Upscale) drops the previous
        // sharp texture so the lens falls back to the fitted preview instead of
        // sampling the old region in the new coordinate frame.
        if magnifier.source != Some(source)
            || magnifier.submitted.as_ref().is_some_and(|prev| {
                !Arc::ptr_eq(&prev.image, &job.image)
                    || prev.effective_dims() != job.effective_dims()
            })
        {
            magnifier.texture = None;
            magnifier.shown = None;
        }
        let (id, cancel) = magnifier.task.start();
        magnifier.pending = Some(region);
        magnifier.source = Some(source);
        magnifier.minified = minified;
        magnifier.submitted = Some(job.clone());
        self.core.renderer.submit(crate::app::worker::RenderJob {
            id,
            pane,
            image: job.image,
            max_edge,
            cancel,
            recipe: job.recipe,
            region: Some(region),
            monitor: job.monitor,
            clipping: job.clipping,
            navigator: false,
            thumbnail: false,
            samples: false,
            scope: false,
            overlay: crate::app::worker::Overlay::None,
            ai: job.ai,
            hdr: None,
            measure_crop: job.measure_crop,
            drafts: self.core.session.draft_previews,
            filters,
            sdr_rendition: job.sdr_rendition,
        });
    }
    /// A magnifier render arrived for `pane`. Its texels are image pixels, each
    /// drawn across a whole number of screen pixels at 1× and above, so it is
    /// sampled as hard pixels there: even squares at any level, and no
    /// half-pixel blur at 1×. Below 1× it is sampled smoothly ([`TEXELS`]).
    pub(in crate::app) fn magnifier_rendered(
        &mut self,
        pane: crate::app::worker::Pane,
        ctx: &egui::Context,
        preview: crate::app::worker::PreviewSurface,
        stage: crate::app::worker::RenderStage,
        task: u64,
    ) {
        if task != self.magnifier_preview(pane).task.id() {
            return;
        }
        let name = match pane {
            crate::app::worker::Pane::BeforeMagnifier => "before-magnifier",
            _ => "magnifier",
        };
        match preview {
            crate::app::worker::PreviewSurface::CpuRgb8 {
                image, display_rgb, ..
            } => {
                let size = [image.width as usize, image.height as usize];
                let image =
                    within_texture_limit(ctx, egui::ColorImage::from_rgb(size, &display_rgb));
                Picture::upload_with(
                    &mut self.magnifier_preview_mut(pane).texture,
                    ctx,
                    name,
                    image,
                    TEXELS,
                );
            }
            crate::app::worker::PreviewSurface::GpuLease { sdr, .. } => {
                let filter = if self.magnifier_preview(pane).minified {
                    egui::TextureFilter::Linear
                } else {
                    egui::TextureFilter::Nearest
                };
                if let Some(sdr) = self.presentation.present_lease_filtered(sdr, filter) {
                    self.magnifier_preview_mut(pane).texture =
                        Some(Picture::presented_lease(sdr, None));
                }
            }
            crate::app::worker::PreviewSurface::ReadbackRgba8 {
                width,
                height,
                rgba,
            } => {
                let size = [width as usize, height as usize];
                let image = within_texture_limit(
                    ctx,
                    egui::ColorImage::from_rgba_unmultiplied(size, &rgba),
                );
                Picture::upload_with(
                    &mut self.magnifier_preview_mut(pane).texture,
                    ctx,
                    name,
                    image,
                    TEXELS,
                );
            }
        }
        let magnifier = self.magnifier_preview_mut(pane);
        magnifier.shown = magnifier.pending;
        if stage != crate::app::worker::RenderStage::Draft {
            magnifier.task.finish(task);
        }
    }
    /// An edit is about to render: a magnifier render still running would hold it up
    /// on the renderer's one thread, so it is cancelled and asked for again behind it.
    pub(in crate::app) fn yield_magnifier(&mut self) {
        for magnifier in [
            &mut self.preview.magnifier,
            &mut self.preview.before_magnifier,
        ] {
            if magnifier.task.is_running() {
                magnifier.task.invalidate();
                magnifier.submitted = None;
            }
        }
    }
}

/// Whether the pointer at `p` is on the open photo's preview `stand_in`,
/// where its view shows it while the photo loads, with nothing over it.
fn on_stand_in(
    ui: &egui::Ui,
    stand_in: Option<crate::app::develop::viewport::Placeholder>,
    p: Pos2,
) -> bool {
    stand_in.is_some_and(|s| s.seen.contains(p) && ui.rect_contains_pointer(s.seen))
}

/// Mirrors a following lens from `from` onto `to` through their rendered
/// [`crate::develop::ViewMapping`]s so paired Before/After lenses sample the
/// same source point even when After has a crop or constrained transform.
/// Off the photo, on the canvas around it, it sits as far beside the other
/// photo. Returns `None` if the source point is cropped out, behind the
/// camera in `to`, or if the two lenses would centre on different points of
/// the source.
fn mirrored_develop_lens(
    magnifier: &Magnifier,
    placed: &Placed,
    from: &DevelopPaneInfo,
    to: &DevelopPaneInfo,
    ppp: f32,
) -> Option<Placed> {
    let size = from.rect.size();
    if size.x <= 0. || size.y <= 0. {
        return None;
    }
    let u = (placed.aim.x - from.rect.left()) / size.x;
    let v = (placed.aim.y - from.rect.top()) / size.y;
    // Off the photo, on the canvas around it, the other lens sits as far
    // beside the other photo, where only their edges show.
    if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
        let aim = to.rect.min + Vec2::new(u, v) * to.rect.size();
        return placed.mirrored_on_canvas(aim, to.clip);
    }
    let from_map = crate::develop::ViewMapping::new(&from.image, &from.recipe);
    let to_map = crate::develop::ViewMapping::new(&to.image, &to.recipe);
    let img = from_map.to_image(u, v);
    let [tu, tv] = to_map.to_view_in_front(img)?;
    if !(0.0..=1.0).contains(&tu) || !(0.0..=1.0).contains(&tv) {
        return None;
    }
    let aim = Pos2::new(
        to.rect.left() + tu * to.rect.width(),
        to.rect.top() + tv * to.rect.height(),
    );
    let mirror = placed.mirrored_at(aim, to.rect, to.area)?;
    // Compare the lens centres in source image space, so that a mapping that
    // doesn't round-trip never pairs lenses on different details.
    let from_lens = placed.lens_on_table(
        from.rect,
        from.size,
        magnifier.level_of(placed, from.scale),
        ppp,
    )?;
    let to_lens =
        mirror.lens_on_table(to.rect, to.size, magnifier.level_of(&mirror, to.scale), ppp)?;
    let from_src = from_map.to_image(
        from_lens.aim.centre[0] / from.size[0] as f32,
        from_lens.aim.centre[1] / from.size[1] as f32,
    );
    let to_src = to_map.to_image(
        to_lens.aim.centre[0] / to.size[0] as f32,
        to_lens.aim.centre[1] / to.size[1] as f32,
    );
    let max_dim = from.image.width.max(from.image.height) as f32;
    if (from_src[0] - to_src[0]).abs() * max_dim > 1.
        || (from_src[1] - to_src[1]).abs() * max_dim > 1.
    {
        return None;
    }
    Some(mirror)
}

/// Everything needed to place, render and paint the magnifier over one Develop
/// pane (the edit, Before, or Reference).
struct DevelopPaneInfo {
    pane: DevelopPane,
    render_pane: crate::app::worker::Pane,
    image: Arc<CameraImage>,
    recipe: Recipe,
    photo_id: Option<crate::catalog::PhotoId>,
    rect: Rect,
    clip: Rect,
    area: Rect,
    fitted: Option<egui::TextureId>,
    max_edge: u32,
    size: [u32; 2],
    scale: f32,
    hovered: bool,
    dragged: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Found eyes at `at`, each of a face a quarter of the photo wide.
    fn found(at: &[[f32; 2]]) -> Vec<Eye> {
        (0..)
            .zip(at)
            .map(|(id, &at)| Eye { at, face: 0.25, id })
            .collect()
    }
    use crate::app::develop::state::Tool;
    use crate::camera_data::Metadata;

    /// The face chosen with the arrows is kept by its id: flipping the photo
    /// reverses the faces' left-to-right order, and the loupe still shows the
    /// person chosen. A chosen face the view no longer shows gives way to the
    /// main subject's.
    #[test]
    fn the_face_chosen_stays_chosen_as_the_faces_reorder() {
        let mut m = Magnifier::default();
        let eyes = |at: Vec<Eye>| Eyes::Found {
            photo: 1,
            at,
            main: 0,
        };
        let faces = found(&[[0.2, 0.5], [0.8, 0.5]]);
        m.step_face(&eyes(faces.clone()), 1);
        let chosen = |m: &Magnifier, e: &Eyes| m.face(e).map(|(_, eye)| eye.id);
        assert_eq!(chosen(&m, &eyes(faces.clone())), Some(1));
        let flipped: Vec<Eye> = faces.iter().rev().copied().collect();
        assert_eq!(chosen(&m, &eyes(flipped)), Some(1), "the same person");
        assert_eq!(chosen(&m, &eyes(faces[..1].to_vec())), Some(0));
    }

    /// Index into [`LEVELS`] of `level`.
    fn index(level: f32) -> usize {
        LEVELS
            .iter()
            .position(|(l, _)| *l == level)
            .expect("a level the menu offers")
    }

    /// An editor in Develop with an 800-pixel square photo open, its preview
    /// drawn.
    fn developing(ctx: &egui::Context) -> Editor {
        let mut editor = Editor::with_context(
            ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        let image = Arc::new(CameraImage {
            recovered: Default::default(),
            width: 800,
            height: 800,
            pixels: vec![[0.2; 3]; 640_000].into(),
            metadata: Metadata {
                width: 800,
                height: 800,
                wb: [1.; 3],
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        });
        editor.core.document.set_image(image);
        editor.core.module = crate::app::Module::Develop;
        editor.preview.texture = Some(
            ctx.load_texture(
                "photo",
                egui::ColorImage::filled([200, 200], Color32::GRAY),
                egui::TextureOptions::LINEAR,
            )
            .into(),
        );
        editor
    }

    /// Hovering the fitted photo with the magnifier on renders the region under it
    /// in the magnifier's lane, which then covers the circle; zoomed in it does
    /// the same, and off nothing is asked for.
    #[test]
    fn hovering_renders_the_region_under_the_magnifier() {
        let ctx = egui::Context::default();
        let mut editor = developing(&ctx);
        // Time goes on from frame to frame, so the glide into a zoom ends.
        let started = std::time::Instant::now();
        let frame_sized = |editor: &mut Editor, events: Vec<egui::Event>, side: f32| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(side))),
                    events,
                    time: Some(started.elapsed().as_secs_f64()),
                    ..Default::default()
                },
                |ui| {
                    editor.viewport_ui(ui);
                },
            );
            output.textures_delta.clear();
        };
        let frame = |editor: &mut Editor, events| frame_sized(editor, events, 200.);
        let hover = || vec![egui::Event::PointerMoved(Pos2::new(100., 100.))];
        frame(&mut editor, hover());
        assert!(editor.preview.magnifier.submitted.is_none());

        editor.toggle_magnifier();
        // Frames go on while the pointer rests, as in the app: the edit's own render
        // goes first, and the magnifier asks again behind it.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while editor.preview.magnifier.shown.is_none() && std::time::Instant::now() < deadline {
            frame(&mut editor, hover());
            std::thread::sleep(std::time::Duration::from_millis(20));
            editor.events(&ctx);
        }
        let asked = editor.preview.magnifier.submitted.clone().expect("a job");
        // 200 points across at 100%, with its margin, around the middle snapped to
        // steps of 50 pixels.
        assert_eq!(asked.region, [240, 240, 320, 320]);
        assert!(editor.preview.magnifier.texture.is_some());
        assert_eq!(editor.preview.magnifier.shown, Some(asked.region));

        // A small move needs no new render.
        let id = editor.preview.magnifier.task.id();
        frame(
            &mut editor,
            vec![egui::Event::PointerMoved(Pos2::new(103., 102.))],
        );
        assert_eq!(editor.preview.magnifier.task.id(), id);

        // Zoomed in, the magnifier still asks for the region under the pointer,
        // once the zoom's glide has ended. In a window large enough that the
        // minimap leaves room beside it.
        editor.preview.magnifier.clear();
        editor.view.zoom.on = true;
        let centre = || vec![egui::Event::PointerMoved(Pos2::new(300., 300.))];
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while editor.preview.magnifier.submitted.is_none() && std::time::Instant::now() < deadline {
            frame_sized(&mut editor, centre(), 600.);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(editor.preview.magnifier.submitted.is_some());

        // Off, what it showed is dropped.
        editor.toggle_magnifier();
        assert!(editor.preview.magnifier.texture.is_none());
    }

    /// The lens that follows the pointer stays out on the canvas beside the
    /// photo, as the parked loupe does, rather than vanishing at its edge:
    /// it shows the crosshair there, and renders the photo's edge it shows.
    #[test]
    fn the_following_lens_moves_over_the_canvas_beside_the_photo() {
        let ctx = egui::Context::default();
        let mut editor = developing(&ctx);
        editor.toggle_magnifier();
        assert!(editor.view.magnifier.follows());
        // A wide view: the square photo fits in its middle, between margins.
        let frame = |editor: &mut Editor, at: Pos2| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900., 300.))),
                    events: vec![egui::Event::PointerMoved(at)],
                    ..Default::default()
                },
                |ui| {
                    editor.viewport_ui(ui);
                },
            );
            output.textures_delta.clear();
            output.platform_output.cursor_icon
        };
        let beside = Pos2::new(280., 150.);
        let mut cursor = egui::CursorIcon::Default;
        for _ in 0..4 {
            cursor = frame(&mut editor, beside);
        }
        let photo = editor.view.shown_rect.expect("the photo drawn");
        assert!(!photo.contains(beside), "{photo:?}");
        assert!(photo.left() - beside.x < 50., "near the photo's edge");
        assert_eq!(cursor, egui::CursorIcon::Crosshair);
        let asked = editor.preview.magnifier.submitted.clone().expect("a job");
        assert_eq!(asked.region[0], 0, "the photo's left edge");

        // Far out on the canvas too, where the glass shows only the backdrop.
        assert_eq!(
            frame(&mut editor, Pos2::new(20., 150.)),
            egui::CursorIcon::Crosshair
        );
    }

    /// The parked loupe reads the wheel over its glass and heel, and leaves
    /// it to the view in the corners of its square outside them, as the grid
    /// scrolls there.
    #[test]
    fn the_parked_loupe_reads_the_wheel_over_its_glass_alone() {
        let ctx = egui::Context::default();
        let view = Rect::from_min_size(Pos2::ZERO, Vec2::new(600., 400.));
        let mut m = Magnifier {
            on: true,
            modes: [Mode::Parked; Screen::COUNT],
            at: Some([0.5, 0.5]),
            ..Default::default()
        };
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(view),
                ..Default::default()
            },
            |ui| {
                let placed = m
                    .place(ui, None, view, view, 1., Corner::default(), &Eyes::Off)
                    .expect("parked");
                let wheel = placed.wheel_area();
                let square = placed.bounds();
                assert!(wheel.contains(square.center()));
                assert!(wheel.contains(square.right_bottom() - Vec2::splat(4.)));
                assert!(!wheel.contains(square.left_top() + Vec2::splat(4.)));
            },
        )
        .textures_delta
        .clear();
    }

    /// Crossing 1× renders the region again, though it is the same, the
    /// whole of a small photo: a GPU render is presented with the sampler of
    /// its side of 1×, smooth below and hard pixels above.
    #[test]
    fn crossing_one_to_one_renders_the_same_region_again() {
        let ctx = egui::Context::default();
        let mut editor = developing(&ctx);
        let image = editor.core.document.full().cloned().expect("the photo");
        let whole = [0, 0, 800, 800];
        let schedule = |editor: &mut Editor, minified| {
            let recipe = Recipe::default();
            editor.schedule_magnifier(
                crate::app::worker::Pane::Magnifier,
                DevelopPane::After,
                image.clone(),
                recipe,
                whole,
                minified,
                800,
            );
            editor.preview.magnifier.task.id()
        };
        let below = schedule(&mut editor, true);
        assert_eq!(schedule(&mut editor, true), below, "nothing new to render");
        let above = schedule(&mut editor, false);
        assert_ne!(above, below);
        assert!(!editor.preview.magnifier.minified);
    }

    /// Shrinking a region averages each block of pixels it replaces, the
    /// last block of a side that doesn't divide evenly too.
    #[test]
    fn shrinking_a_region_averages_its_pixels() {
        let grey = |v| Color32::from_gray(v);
        let image = egui::ColorImage::new([5, 1], [0, 100, 200, 50, 7].map(grey).to_vec());
        let shrunk = shrink_to(image.clone(), 2);
        assert_eq!(shrunk.size, [2, 1]);
        assert_eq!(shrunk.pixels, [grey(100), grey(29)]);
        assert_eq!(shrink_to(image.clone(), 5), image, "already small enough");
    }

    /// A region wider than the GPU's largest texture, as a large glass at
    /// 0.125× over a medium-format photo renders, is shown shrunk to fit it,
    /// not refused.
    #[test]
    fn a_region_larger_than_a_texture_is_shrunk_to_fit() {
        let ctx = egui::Context::default();
        let mut editor = developing(&ctx);
        let image = editor.core.document.full().cloned().expect("the photo");
        let largest = ctx.input(|i| i.max_texture_side);
        let (w, h) = (largest * 2 + 1, 3);
        editor.schedule_magnifier(
            crate::app::worker::Pane::Magnifier,
            DevelopPane::After,
            image,
            Recipe::default(),
            [0, 0, w as u32, h as u32],
            true,
            800,
        );
        let task = editor.preview.magnifier.task.id();
        let surface = crate::app::worker::PreviewSurface::CpuRgb8 {
            image: crate::rendered::Rendered {
                width: w as u32,
                height: h as u32,
                pixels: vec![[0.5; 3]; w * h],
            },
            display_rgb: vec![128; w * h * 3],
            navigator: None,
        };
        editor.magnifier_rendered(
            crate::app::worker::Pane::Magnifier,
            &ctx,
            surface,
            crate::app::worker::RenderStage::Fit,
            task,
        );
        let size = editor
            .preview
            .magnifier
            .texture
            .as_ref()
            .expect("shown")
            .size_vec2();
        assert!(
            size.x <= largest as f32 && size.y >= 1.,
            "{size:?} within {largest}"
        );
    }

    /// The lens shows its rendered region's pixels as hard squares, as the
    /// Library's lens does, while the fitted preview it stands in from stays
    /// smooth.
    #[test]
    fn the_lens_shows_hard_pixels() {
        let ctx = egui::Context::default();
        let mut editor = developing(&ctx);
        let (task, _) = editor.preview.magnifier.task.start();
        editor.magnifier_rendered(
            crate::app::worker::Pane::Magnifier,
            &ctx,
            crate::app::worker::PreviewSurface::CpuRgb8 {
                image: crate::rendered::Rendered {
                    width: 1,
                    height: 1,
                    pixels: vec![[1.; 3]],
                },
                display_rgb: vec![255; 3],
                navigator: None,
            },
            crate::app::worker::RenderStage::Fit,
            task,
        );
        let options = |id| ctx.tex_manager().read().meta(id).map(|m| m.options);
        let lens = editor.preview.magnifier.texture.as_ref().unwrap().id();
        assert_eq!(options(lens), Some(TEXELS));
        let fitted = editor.preview.texture.as_ref().unwrap().id();
        assert_eq!(options(fitted), Some(egui::TextureOptions::LINEAR));
    }

    /// Over the photo, the cue beside the pointer stays away while the lens
    /// shows (including Before/After), and while the lens is withheld because
    /// the view keeps the pointer for something else: a tool or the camera's
    /// thumbnail.
    #[test]
    fn the_cue_stays_off_the_photo_while_a_tool_or_before_after_has_it() {
        let ctx = egui::Context::default();
        let mut editor = developing(&ctx);
        editor.toggle_magnifier();
        let hidden = |editor: &mut Editor, at: Pos2| {
            let mut hidden = false;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(200.))),
                    events: vec![egui::Event::PointerMoved(at)],
                    ..Default::default()
                },
                |ui| {
                    editor.viewport_ui(ui);
                    hidden = cue_hidden_this_frame(ui.ctx());
                },
            );
            output.textures_delta.clear();
            hidden
        };
        let photo = Pos2::new(100., 100.);
        // The first frame lays the view out to be hovered.
        hidden(&mut editor, photo);
        assert!(hidden(&mut editor, photo), "the lens shows");
        editor.view.set_tool(Tool::Crop);
        assert!(hidden(&mut editor, photo), "Crop has the pointer");
        editor.view.set_tool(Tool::None);
        editor.view.compare = crate::app::develop::before_after::Compare::BeforeOnly;
        hidden(&mut editor, photo);
        assert!(hidden(&mut editor, photo), "Before is shown");
        editor.view.compare = crate::app::develop::before_after::Compare::CameraThumbnail;
        hidden(&mut editor, photo);
        assert!(
            hidden(&mut editor, photo),
            "the camera's thumbnail is shown"
        );
        editor.view.compare = crate::app::develop::before_after::Compare::Off;
        // Away from the view, it shows.
        assert!(!hidden(&mut editor, Pos2::new(500., 500.)));
    }

    /// Zoomed in, Shift+Z or the button still turns the magnifier on and off.
    #[test]
    fn the_magnifier_turns_on_zoomed_in() {
        let ctx = egui::Context::default();
        let mut editor = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        editor.view.zoom.on = true;
        assert_eq!(editor.magnifier_blocked(), None);
        editor.toggle_magnifier();
        assert!(editor.view.magnifier.on);
        editor.toggle_magnifier();
        assert!(!editor.view.magnifier.on);
    }

    /// While the magnifier is on, a small lens rides beside the pointer: from
    /// the frame after it is turned on, for as long as it stays on, and in
    /// Develop, not the Library's grid. Off, it goes at once.
    #[test]
    fn the_magnifier_cues_beside_the_pointer_while_on() {
        let ctx = egui::Context::default();
        let mut editor = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        editor.core.module = crate::app::Module::Develop;
        // Only the cue draws circles in these frames.
        let cue_shapes = |editor: &mut Editor, time: f64| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    time: Some(time),
                    events: vec![egui::Event::PointerMoved(Pos2::new(50., 50.))],
                    ..Default::default()
                },
                |ui| editor.magnifier_cue(ui.ctx()),
            );
            output.textures_delta.clear();
            output
                .shapes
                .iter()
                .filter(|s| matches!(s.shape, egui::Shape::Circle(_)))
                .count()
        };
        assert_eq!(cue_shapes(&mut editor, 0.), 0);
        editor.toggle_magnifier();
        // The frame it is turned on in waits; the next shows it, and it stays.
        assert_eq!(cue_shapes(&mut editor, 0.1), 0);
        assert!(cue_shapes(&mut editor, 0.2) > 0);
        assert!(cue_shapes(&mut editor, 10.) > 0);
        // Not in the Library's grid, where there is no photo to magnify.
        editor.core.module = crate::app::Module::Library;
        assert_eq!(cue_shapes(&mut editor, 10.1), 0);
        editor.core.module = crate::app::Module::Develop;
        assert!(cue_shapes(&mut editor, 10.2) > 0);

        editor.toggle_magnifier();
        assert_eq!(cue_shapes(&mut editor, 10.3), 0);
    }

    /// The cue beside the pointer over the toolbar's magnifier control, on.
    #[test]
    fn shots_magnifier_cue() {
        crate::app::ui::shots::shot_clicking(
            "magnifier_cue",
            Vec2::new(700., 120.),
            &[],
            Some("Magnifier"),
            |e, _| {
                e.core.module = crate::app::Module::Develop;
                e.toggle_magnifier();
            },
            |e, ctx| {
                crate::app::ui::shots::panel(ctx, 684., |ui| {
                    ui.set_height(104.);
                    e.toolbar(ui);
                });
                e.magnifier_cue(ctx);
            },
        );
    }

    /// The lens at 8× over a rendered region: a smooth gradient, a one-pixel
    /// checker and a thin diagonal, each image pixel an even, hard-edged square.
    #[test]
    fn shots_magnifier_lens_8x() {
        const SIDE: u32 = 120;
        let photo = Rect::from_min_size(Pos2::new(20., 20.), Vec2::splat(280.));
        crate::app::ui::shots::shot(
            "magnifier_lens_8x",
            Vec2::new(320., 320.),
            |e, ctx| {
                let rgb: Vec<u8> = (0..SIDE * SIDE)
                    .flat_map(|i| {
                        let (x, y) = (i % SIDE, i / SIDE);
                        let base = [60 + x, 90 + y / 2, 200 - x / 2].map(|v| v as u8);
                        if x.abs_diff(y) <= 1 {
                            [30, 30, 30]
                        } else if x > 64 && y < 56 && (x + y) % 2 == 0 {
                            [240, 240, 240]
                        } else {
                            base
                        }
                    })
                    .collect();
                let (task, _) = e.preview.magnifier.task.start();
                e.preview.magnifier.pending = Some([0, 0, SIDE, SIDE]);
                e.magnifier_rendered(
                    crate::app::worker::Pane::Magnifier,
                    ctx,
                    crate::app::worker::PreviewSurface::CpuRgb8 {
                        image: crate::rendered::Rendered {
                            width: SIDE,
                            height: SIDE,
                            pixels: vec![[0.; 3]; (SIDE * SIDE) as usize],
                        },
                        display_rgb: rgb,
                        navigator: None,
                    },
                    crate::app::worker::RenderStage::Fit,
                    task,
                );
            },
            |e, ctx| {
                crate::app::ui::shots::panel(ctx, 320., |ui| {
                    ui.set_height(320.);
                    let size = [SIDE, SIDE];
                    let pos = photo.center();
                    let placed = Placed {
                        centre: pos,
                        aim: pos,
                        radius: DIAMETER / 2.,
                        context: 1.,
                        clear: 0.,
                        parked: None,
                        badge_hot: false,
                        faces: None,
                        fitted: None,
                        off_photo: false,
                        backdrop: None,
                    };
                    let lens = placed
                        .lens(photo, size, 8., ui.ctx().pixels_per_point())
                        .expect("the photo is wider than the lens");
                    let sharp = e
                        .preview
                        .magnifier
                        .texture
                        .as_ref()
                        .map(|t| (t.id(), [0., 0., SIDE as f32, SIDE as f32]));
                    paint_lens(ui, &lens, sharp, None, size);
                });
            },
        );
    }

    /// A parked loupe stays where it is put in the view: the wheel over it
    /// steps its level and leaves the photo where it is; off it the wheel pans
    /// the zoomed photo under it as it does with no loupe. A
    /// drag on its body moves it, not the photo; a drag on its grip resizes it
    /// from its top left.
    #[test]
    fn a_parked_loupe_stays_put_in_the_view() {
        let ctx = egui::Context::default();
        let mut editor = developing(&ctx);
        editor.view.zoom.on = true;
        editor.view.zoom.level = 1.;
        editor.view.magnifier.set_mode(super::Mode::Parked);
        editor.toggle_magnifier();
        let frame = |editor: &mut Editor, events: Vec<egui::Event>| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(600.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    editor.viewport_ui(ui);
                },
            )
            .textures_delta
            .clear();
        };
        let at = |p: Pos2| egui::Event::PointerMoved(p);
        let wheel = |delta: f32| egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: Vec2::new(0., delta),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        };
        let button = |p: Pos2, pressed: bool| egui::Event::PointerButton {
            pos: p,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        // Parked in the view's bottom left until moved, clear of the minimap
        // in the bottom right; 200 points across.
        let inset = 100. + BEZEL + HOME_MARGIN;
        let middle = Pos2::new(inset, 600. - inset);
        frame(&mut editor, vec![at(middle)]);
        frame(&mut editor, vec![at(middle)]);
        let pan = editor.view.zoom.pan;
        assert_eq!(editor.toolbar_magnifier_level(), 2.);

        // The wheel over the loupe steps its level.
        frame(&mut editor, vec![at(middle), wheel(1.)]);
        frame(&mut editor, vec![at(middle)]);
        frame(&mut editor, vec![at(middle)]);
        assert_eq!(editor.toolbar_magnifier_level(), 4.);
        assert_eq!(editor.view.zoom.pan, pan);

        // A drag on its body moves it, and leaves the photo be.
        let from = middle - Vec2::new(0., 50.);
        let to = from + Vec2::new(50., -50.);
        frame(&mut editor, vec![at(from)]);
        frame(&mut editor, vec![button(from, true)]);
        frame(&mut editor, vec![at(to)]);
        frame(&mut editor, vec![at(to), button(to, false)]);
        assert_eq!(editor.view.zoom.pan, pan);
        let view = Rect::from_min_size(Pos2::ZERO, Vec2::splat(600.));
        let centre = |editor: &Editor| {
            let [x, y] = editor.view.magnifier.at.expect("moved");
            view.lerp_inside(Vec2::new(x, y))
        };
        let moved = centre(&editor);
        assert!(
            (moved - (middle + Vec2::new(50., -50.))).length() < 0.5,
            "{moved:?}"
        );

        // Its grip resizes it, the top left staying put.
        let grip = moved + Vec2::splat(100. + BEZEL - 8.);
        frame(&mut editor, vec![at(grip)]);
        frame(&mut editor, vec![button(grip, true)]);
        frame(&mut editor, vec![at(grip + Vec2::splat(40.))]);
        frame(
            &mut editor,
            vec![
                at(grip + Vec2::splat(40.)),
                button(grip + Vec2::splat(40.), false),
            ],
        );
        assert_eq!(editor.view.magnifier.diameter, 240.);
        assert!((centre(&editor) - (moved + Vec2::splat(20.))).length() < 0.5);
        let at_before = editor.view.magnifier.at;

        // Off the loupe, the wheel pans the photo under it; the loupe stays.
        let away = Pos2::new(300., 40.);
        frame(&mut editor, vec![at(away), wheel(-1.)]);
        frame(&mut editor, vec![at(away)]);
        frame(&mut editor, vec![at(away)]);
        assert_ne!(editor.view.zoom.pan, pan);
        assert_eq!(editor.view.magnifier.at, at_before);
        assert_eq!(editor.toolbar_magnifier_level(), 4.);

        // Dragged down past the view's edge, its centre reaches the edge, so
        // the photo's last rows can be magnified; the rest of it hangs off.
        let from = centre(&editor) - Vec2::new(0., 60.);
        let to = from + Vec2::new(0., 400.);
        frame(&mut editor, vec![at(from)]);
        frame(&mut editor, vec![button(from, true)]);
        frame(&mut editor, vec![at(to)]);
        frame(&mut editor, vec![at(to), button(to, false)]);
        assert_eq!(centre(&editor).y, 600.);
    }

    /// Held, the parked loupe's glass opens to the view's own zoom and no
    /// further, where it is clear: it shows the photo under it as sharp as
    /// the view does, at any zoom, and the circle on what it will magnify.
    /// Let go, it closes to its level again.
    #[test]
    fn a_held_loupe_opens_to_the_views_zoom() {
        let ctx = egui::Context::default();
        let view = Rect::from_min_size(Pos2::ZERO, Vec2::splat(600.));
        let photo = view;
        let mut m = Magnifier {
            on: true,
            modes: [Mode::Parked; Screen::COUNT],
            at: Some([0.5, 0.5]),
            ..Default::default()
        };
        let mut time = 0.;
        let mut frame = |m: &mut Magnifier, scale: f32, events: Vec<egui::Event>| {
            time += 0.05;
            let mut placed = None;
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(view),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ui| {
                    placed = m.place(ui, None, photo, view, scale, Corner::default(), &Eyes::Off);
                },
            )
            .textures_delta
            .clear();
            let placed = placed.expect("parked");
            (placed.context, placed.clear)
        };
        let body = Pos2::new(300., 300. - 100. - BEZEL / 2.);
        let at = |p: Pos2| egui::Event::PointerMoved(p);
        let button = |pressed: bool| egui::Event::PointerButton {
            pos: body,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        // Zoomed in to 100%, the lens shows 2×: held, it opens twice as wide,
        // to the view's 1×, not to 0.5×.
        for scale in [1., 0.12] {
            let level = m.level(scale);
            assert_eq!(frame(&mut m, scale, vec![at(body)]), (1., 0.));
            frame(&mut m, scale, vec![button(true)]);
            let mut held = (0., 0.);
            for i in 0..10 {
                held = frame(&mut m, scale, vec![at(body + Vec2::new(i as f32, 0.))]);
            }
            assert!((held.0 - level / scale).abs() < 1e-4, "{held:?} at {scale}");
            assert_eq!(held.1, 1.);
            frame(&mut m, scale, vec![button(false)]);
            let mut rest = held;
            for _ in 0..10 {
                rest = frame(&mut m, scale, vec![]);
            }
            assert_eq!(rest, (1., 0.));
            m.at = Some([0.5, 0.5]);
        }
    }

    /// The parked loupe stays where it is while the next photo opens, as the
    /// app's own controls do: with only the photo's preview shown before its
    /// image is decoded, and with nothing shown yet. Only its glass waits.
    #[test]
    fn a_parked_loupe_stays_while_the_next_photo_opens() {
        let ctx = egui::Context::default();
        let mut editor = developing(&ctx);
        editor.view.magnifier.set_mode(super::Mode::Eyes);
        editor.toggle_magnifier();
        let level = egui::Id::new("magnifier-parked").with("level");
        // Where the loupe's level is, when the loupe is drawn: over two
        // frames, as a response is read from the frame before too.
        let drawn = |editor: &mut Editor| {
            for _ in 0..2 {
                ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(600.))),
                        ..Default::default()
                    },
                    |ui| {
                        editor.viewport_ui(ui);
                    },
                )
                .textures_delta
                .clear();
            }
            ctx.read_response(level).map(|r| r.rect)
        };
        drawn(&mut editor);
        let at = drawn(&mut editor).expect("the loupe shows on the photo");

        // The next photo opens: its preview shows before its image arrives.
        editor.core.document.open(None);
        assert_eq!(drawn(&mut editor), Some(at), "while the image decodes");

        // Before that, nothing of it is shown.
        editor.preview.texture = None;
        assert_eq!(drawn(&mut editor), Some(at), "while nothing shows");
    }

    /// A circle cut to a rectangle keeps what is inside it, and the edge it
    /// is cut along; one wholly inside is kept whole, and one outside goes.
    #[test]
    fn the_glass_is_cut_to_the_photo() {
        let square = vec![
            Pos2::new(-1., -1.),
            Pos2::new(1., -1.),
            Pos2::new(1., 1.),
            Pos2::new(-1., 1.),
        ];
        let bottom = Rect::from_min_max(Pos2::new(-5., 0.), Pos2::new(5., 5.));
        let cut = clip_to(square.clone(), bottom);
        assert!(cut.iter().all(|p| p.y >= 0. && p.y <= 1.));
        assert_eq!(cut.len(), 4);
        assert!(cut.contains(&Pos2::new(1., 0.)) && cut.contains(&Pos2::new(-1., 0.)));
        let around = Rect::from_min_max(egui::pos2(-5., -5.), egui::pos2(5., 5.));
        assert_eq!(clip_to(square.clone(), around), square);
        let away = Rect::from_min_max(egui::pos2(3., 3.), egui::pos2(5., 5.));
        assert!(clip_to(square, away).is_empty());
    }

    /// A parked lens over the photo's bottom edge aims at the edge itself and
    /// needs a region only of the photo; the following lens is kept in.
    #[test]
    fn a_parked_lens_aims_at_what_is_under_it() {
        let photo = Rect::from_min_size(Pos2::ZERO, Vec2::new(600., 400.));
        let size = [600, 400];
        let edge = Pos2::new(300., 400.);
        let parked = Aim::new(edge, photo, size, 1., 1., 200., true).unwrap();
        assert_eq!(parked.centre, [300., 400.]);
        let kept = Aim::new(edge, photo, size, 1., 1., 200., false).unwrap();
        assert_eq!(kept.centre, [300., 300.]);
        // Covered by a region reaching only the photo's edge.
        assert!(parked.covered_by([200., 300., 200., 100.], size));
        assert!(!parked.covered_by([200., 300., 200., 90.], size));
        // Wholly off the photo, there is nothing to cover.
        let off = Aim::new(Pos2::new(300., 700.), photo, size, 1., 1., 200., true).unwrap();
        assert!(off.covered_by([0., 0., 1., 1.], size));
    }

    /// The glass shows the photo only where its view shows it, as a pane
    /// that cuts it off or a preview cut to the edit's crop does, and past
    /// that the backdrop its view chose.
    #[test]
    fn the_glass_shows_the_photo_where_its_view_does_on_its_backdrop() {
        let ctx = egui::Context::default();
        let photo = Rect::from_min_size(Pos2::ZERO, Vec2::new(600., 400.));
        let size = [600, 400];
        // The pane shows the photo's left half; the pointer is at its edge.
        let seen = Rect::from_min_max(Pos2::ZERO, Pos2::new(300., 400.));
        let pointer = Pos2::new(300., 200.);
        let placed = Placed {
            centre: pointer,
            aim: pointer,
            radius: 100.,
            context: 1.,
            clear: 0.,
            parked: None,
            badge_hot: false,
            faces: None,
            fitted: None,
            off_photo: false,
            backdrop: Some(Color32::WHITE),
        };
        let texture = egui::TextureId::User(7);
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200., 800.))),
                ..Default::default()
            },
            |ui| {
                let lens = placed.lens_on_table(photo, size, 2., 1.).unwrap();
                paint_lens(
                    ui,
                    &lens.seen_in(photo, seen, size),
                    None,
                    Some(texture),
                    size,
                );
            },
        );
        output.textures_delta.clear();
        let photo_mesh: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Mesh(m) if m.texture_id == texture => Some(m),
                _ => None,
            })
            .collect();
        assert!(!photo_mesh.is_empty(), "the photo's seen half in the glass");
        for mesh in photo_mesh {
            assert!(
                mesh.vertices.iter().all(|v| v.pos.x <= pointer.x + 0.5),
                "past the pane's edge, the glass shows no photo"
            );
        }
        let backdrop = output.shapes.iter().any(|s| {
            matches!(&s.shape, egui::Shape::Circle(c)
                if c.center == pointer && c.radius == 100. && c.fill == Color32::WHITE)
        });
        assert!(backdrop, "the view's backdrop under the photo");
    }

    /// A lens kept in the window moves its glass, bezel and heel inside it,
    /// and still shows what is under the pointer.
    #[test]
    fn a_lens_kept_in_the_window_still_shows_what_is_under_the_pointer() {
        let photo = Rect::from_min_size(Pos2::new(100., 680.), Vec2::new(150., 80.));
        let size = [1500, 800];
        let window = Rect::from_min_size(Pos2::ZERO, Vec2::new(1200., 760.));
        let pointer = Pos2::new(130., 750.);
        let placed = Placed {
            centre: pointer,
            aim: pointer,
            radius: 100.,
            context: 1.,
            clear: 0.,
            parked: None,
            badge_hot: false,
            faces: None,
            fitted: None,
            off_photo: false,
            backdrop: None,
        };
        let region = placed.lens(photo, size, 1., 1.).unwrap().region(size);
        let kept = placed.kept_in(window);
        let outer = kept.radius + BEZEL;
        assert!(window.contains_rect(Rect::from_center_size(kept.centre, Vec2::splat(2. * outer))));
        assert_eq!(kept.lens(photo, size, 1., 1.).unwrap().region(size), region);
        // One already inside stays where it is.
        let inside = Placed {
            centre: Pos2::new(600., 380.),
            aim: Pos2::new(600., 380.),
            ..kept
        };
        assert_eq!(inside.kept_in(window).centre, Pos2::new(600., 380.));
    }

    /// The glass beside the pointer sits clear of it on every side, at every
    /// size the grip allows.
    #[test]
    fn the_glass_beside_the_pointer_never_covers_it() {
        use std::f32::consts::FRAC_PI_4;
        let pointer = Rect::from_center_size(Pos2::ZERO, Vec2::splat(2. * POINTER));
        for radius in [LEAST_DIAMETER / 2., DIAMETER / 2., MOST_DIAMETER / 2.] {
            let outer = radius + BEZEL;
            for angle in [-FRAC_PI_4, -3. * FRAC_PI_4, FRAC_PI_4, 3. * FRAC_PI_4] {
                let centre = Pos2::ZERO + beside(angle, radius);
                let nearest = pointer.clamp(centre);
                assert!(
                    (centre - nearest).length() >= outer + CLEARANCE - 0.01,
                    "the body covers the pointer at {angle}"
                );
            }
        }
    }

    /// The glass sits above and to the right of the pointer, and moves to
    /// its left near the window's right edge, below it near the top, and
    /// both in the top right corner.
    #[test]
    fn the_glass_beside_the_pointer_turns_from_the_window_edges() {
        use std::f32::consts::FRAC_PI_4;
        let window = Rect::from_min_size(Pos2::ZERO, Vec2::new(1200., 800.));
        let radius = DIAMETER / 2.;
        assert_eq!(side(Pos2::new(600., 400.), radius, window), -FRAC_PI_4);
        assert_eq!(
            side(Pos2::new(1100., 400.), radius, window),
            -3. * FRAC_PI_4
        );
        assert_eq!(side(Pos2::new(600., 100.), radius, window), FRAC_PI_4);
        assert_eq!(side(Pos2::new(1100., 100.), radius, window), 3. * FRAC_PI_4);
        for p in [
            Pos2::new(600., 400.),
            Pos2::new(1100., 400.),
            Pos2::new(600., 100.),
            Pos2::new(1100., 100.),
        ] {
            let centre = p + beside(side(p, radius, window), radius);
            let body = Rect::from_center_size(centre, Vec2::splat(2. * (radius + BEZEL)));
            assert!(window.contains_rect(body), "cut off beside {p:?}");
        }
    }

    /// Following the pointer, the glass shows the point the pointer is on,
    /// from beside it, and shows the pointer as a crosshair.
    #[test]
    fn the_following_glass_shows_what_the_pointer_is_on_from_beside_it() {
        let ctx = egui::Context::default();
        let mut editor = developing(&ctx);
        editor.view.zoom.on = true;
        editor.view.zoom.level = 1.;
        editor.toggle_magnifier();
        let pointer = Pos2::new(250., 350.);
        let mut cursor = egui::CursorIcon::Default;
        for _ in 0..3 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(600.))),
                    events: vec![egui::Event::PointerMoved(pointer)],
                    ..Default::default()
                },
                |ui| {
                    editor.viewport_ui(ui);
                },
            );
            output.textures_delta.clear();
            cursor = output.platform_output.cursor_icon;
        }
        assert_eq!(cursor, egui::CursorIcon::Crosshair);
        // The 800-pixel photo is centred in the 600-point view at 100%: the
        // pointer is on its pixel (350, 450).
        let [x, y, w, h] = editor.preview.magnifier.pending.expect("asked for");
        let middle = Pos2::new(x as f32 + w as f32 / 2., y as f32 + h as f32 / 2.);
        assert!(
            (middle - Pos2::new(350., 450.)).length() <= 13.,
            "{middle:?}"
        );
        let glass = Pos2::ZERO + pointer.to_vec2() + beside(-std::f32::consts::FRAC_PI_4, 100.);
        assert!(glass.x > pointer.x && glass.y < pointer.y);
    }

    /// Parked with Track Pointer, the loupe shows what the pointer is on
    /// while it is over the photo, and keeps showing that point while the
    /// pointer rests on the loupe or leaves the view.
    #[test]
    fn a_loupe_tracking_the_pointer_shows_what_it_was_last_on() {
        let ctx = egui::Context::default();
        let mut editor = developing(&ctx);
        editor.view.zoom.on = true;
        editor.view.zoom.level = 1.;
        editor.view.magnifier.set_mode(super::Mode::Track);
        editor.toggle_magnifier();
        let frame = |editor: &mut Editor, event: egui::Event| {
            for _ in 0..2 {
                ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(600.))),
                        events: vec![event.clone()],
                        ..Default::default()
                    },
                    |ui| {
                        editor.viewport_ui(ui);
                    },
                )
                .textures_delta
                .clear();
            }
            let [x, y, w, h] = editor.preview.magnifier.pending.expect("asked for");
            Pos2::new(x as f32 + w as f32 / 2., y as f32 + h as f32 / 2.)
        };
        // The photo's pixel (550, 250) is under the point (450, 150).
        let shown = frame(
            &mut editor,
            egui::Event::PointerMoved(Pos2::new(450., 150.)),
        );
        assert!((shown - Pos2::new(550., 250.)).length() <= 13., "{shown:?}");
        // The loupe sits in the view's bottom left until moved.
        let inset = 100. + BEZEL + HOME_MARGIN;
        let on_loupe = Pos2::new(inset, 600. - inset);
        assert_eq!(
            frame(&mut editor, egui::Event::PointerMoved(on_loupe)),
            shown
        );
        assert_eq!(frame(&mut editor, egui::Event::PointerGone), shown);
        assert_eq!(editor.view.magnifier.at, None, "the loupe stays put");
        let moved = frame(
            &mut editor,
            egui::Event::PointerMoved(Pos2::new(300., 300.)),
        );
        assert!((moved - Pos2::new(400., 400.)).length() <= 13., "{moved:?}");
    }

    /// The parked loupe with Track Eyes over a 600 by 400 point photo, for a
    /// frame with `events`: where it aims, and its faces tab.
    fn place_eyes(
        ctx: &egui::Context,
        magnifier: &mut Magnifier,
        events: Vec<egui::Event>,
        eyes: &Eyes,
    ) -> (Pos2, Option<(Rect, String)>) {
        let photo = Rect::from_min_size(Pos2::ZERO, Vec2::new(600., 400.));
        let mut out = None;
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(photo),
                events,
                ..Default::default()
            },
            |ui| {
                let hover = ui.ctx().pointer_hover_pos();
                let placed = magnifier
                    .place(ui, hover, photo, photo, 1., Corner::default(), eyes)
                    .expect("parked");
                let tab = placed.faces.as_ref().map(|t| (t.rect, t.said.clone()));
                out = Some((placed.aim, tab));
            },
        )
        .textures_delta
        .clear();
        out.expect("drawn")
    }

    /// A click at `at`, over three frames: moved there, pressed and let go.
    fn click_eyes_tab(ctx: &egui::Context, m: &mut Magnifier, at: Pos2, eyes: &Eyes) {
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        place_eyes(ctx, m, vec![egui::Event::PointerMoved(at)], eyes);
        place_eyes(ctx, m, vec![button(true)], eyes);
        place_eyes(ctx, m, vec![button(false)], eyes);
    }

    /// Parked with Track Eyes, the loupe shows the main subject's eye, and
    /// the arrows on its rim step from face to face, round from the last to
    /// the first; the face chosen is kept for its photo, another photo
    /// showing its own main subject's. With no face, it tracks the pointer
    /// and says why.
    #[test]
    fn a_loupe_tracking_eyes_shows_the_main_face_and_steps_between_faces() {
        let ctx = egui::Context::default();
        let near = |a: Pos2, b: Pos2| assert!((a - b).length() < 0.01, "{a:?} is not {b:?}");
        let mut m = Magnifier {
            on: true,
            modes: [Mode::Eyes; Screen::COUNT],
            ..Default::default()
        };
        let three = Eyes::Found {
            photo: 1,
            at: found(&[[0.2, 0.3], [0.5, 0.5], [0.8, 0.4]]),
            main: 1,
        };
        let (aim, tab) = place_eyes(&ctx, &mut m, vec![], &three);
        near(aim, Pos2::new(300., 200.));
        let (rect, said) = tab.expect("a tab with three faces");
        assert_eq!(said, "2 of 3");
        let next = Pos2::new(rect.right() - TAB_ARROW, rect.center().y);
        let back = Pos2::new(rect.left() + TAB_ARROW, rect.center().y);
        click_eyes_tab(&ctx, &mut m, next, &three);
        let (aim, tab) = place_eyes(&ctx, &mut m, vec![], &three);
        near(aim, Pos2::new(480., 160.));
        assert_eq!(tab.unwrap().1, "3 of 3");
        click_eyes_tab(&ctx, &mut m, next, &three);
        near(
            place_eyes(&ctx, &mut m, vec![], &three).0,
            Pos2::new(120., 120.),
        );
        click_eyes_tab(&ctx, &mut m, back, &three);
        near(
            place_eyes(&ctx, &mut m, vec![], &three).0,
            Pos2::new(480., 160.),
        );
        // Another photo shows its own main subject's eye; back on the first,
        // the face chosen there is still shown.
        let other = Eyes::Found {
            photo: 2,
            at: found(&[[0.1, 0.1], [0.9, 0.9]]),
            main: 0,
        };
        near(
            place_eyes(&ctx, &mut m, vec![], &other).0,
            Pos2::new(60., 40.),
        );
        near(
            place_eyes(&ctx, &mut m, vec![], &three).0,
            Pos2::new(480., 160.),
        );
        // One face: the glass shows it, and there is no tab.
        let one = Eyes::Found {
            photo: 3,
            at: found(&[[0.25, 0.75]]),
            main: 0,
        };
        let (aim, tab) = place_eyes(&ctx, &mut m, vec![], &one);
        near(aim, Pos2::new(150., 300.));
        assert!(tab.is_none());
        // None: the pointer is tracked, and the tab says why.
        let none = Eyes::Missing("No faces found");
        let pointer = Pos2::new(100., 80.);
        let (aim, tab) = place_eyes(
            &ctx,
            &mut m,
            vec![egui::Event::PointerMoved(pointer)],
            &none,
        );
        near(aim, pointer);
        assert_eq!(tab.map(|t| t.1).as_deref(), Some("No faces found"));
    }

    /// The faces tab is part of the parked loupe where it stands clear of its
    /// body too: the wheel there steps the level, and neither it nor a drag
    /// reaches the photo under it, on the words or on an arrow.
    #[test]
    fn the_wheel_and_a_drag_on_the_faces_tab_stay_with_the_loupe() {
        let ctx = egui::Context::default();
        let mut m = Magnifier {
            on: true,
            modes: [Mode::Eyes; Screen::COUNT],
            ..Default::default()
        };
        let eyes = Eyes::Found {
            photo: 1,
            at: found(&[[0.2, 0.3], [0.8, 0.4]]),
            main: 0,
        };
        let view = Rect::from_min_size(Pos2::ZERO, Vec2::new(600., 400.));
        // The tab, whether the photo under the loupe has the pointer, and
        // whether the loupe reads the wheel at `at`.
        let frame = |m: &mut Magnifier, at: Pos2, events: Vec<egui::Event>| {
            let mut out = None;
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(view),
                    events: [vec![egui::Event::PointerMoved(at)], events].concat(),
                    ..Default::default()
                },
                |ui| {
                    let sense = egui::Sense::click_and_drag();
                    let photo = ui.interact(view, egui::Id::new("photo"), sense);
                    let hover = ui.ctx().pointer_hover_pos();
                    let placed = m
                        .place(ui, hover, view, view, 1., Corner::default(), &eyes)
                        .expect("parked");
                    let tab = placed.faces.as_ref().expect("a tab").rect;
                    let wheel = placed.wheel_area().contains(at);
                    out = Some((tab, photo.hovered() || photo.dragged(), wheel));
                },
            )
            .textures_delta
            .clear();
            out.expect("drawn")
        };
        let (tab, ..) = frame(&mut m, Pos2::new(5., 5.), vec![]);
        let wheel = |y| egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: Vec2::new(0., y),
            phase: egui::TouchPhase::Move,
            modifiers: Default::default(),
        };
        for x in [
            tab.center().x,
            tab.left() + TAB_ARROW,
            tab.right() - TAB_ARROW,
        ] {
            let at = Pos2::new(x, tab.top() + 4.);
            frame(&mut m, at, vec![]);
            let level = m.level(1.);
            let (_, photo, reads) = frame(&mut m, at, vec![wheel(1.)]);
            assert!(!photo && reads, "{x}");
            assert_ne!(m.level(1.), level, "{x}");
            frame(&mut m, at, vec![wheel(-1.)]);
            assert_eq!(m.level(1.), level, "{x}");
        }
        // Dragged by the words, the loupe moves with the pointer, in the same
        // frame, and the photo doesn't.
        let at = Pos2::new(tab.center().x, tab.top() + 4.);
        let press = egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        };
        frame(&mut m, at, vec![press]);
        let (moved, photo, _) = frame(&mut m, at - Vec2::new(40., 0.), vec![]);
        assert!(!photo);
        assert!((moved.center().x - tab.center().x + 40.).abs() < 0.5);
        // A wheel in the first frame without the tab is not the loupe's: over
        // no photo, one with a single face, or one whose faces aren't read.
        let at = at - Vec2::new(40., 0.);
        let release = egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        };
        frame(&mut m, at, vec![release]);
        let one = Eyes::Found {
            photo: 2,
            at: found(&[[0.5, 0.5]]),
            main: 0,
        };
        for eyes in [None, Some(&one), Some(&Eyes::Unread)] {
            for _ in 0..2 {
                frame(&mut m, at, vec![]);
            }
            let chosen = m.level;
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(view),
                    events: vec![wheel(1.)],
                    ..Default::default()
                },
                |ui| {
                    let corner = Corner::default();
                    let placed = match eyes {
                        Some(eyes) => m.place(ui, Some(at), view, view, 1., corner, eyes),
                        None => m.empty(ui, view, corner, true),
                    };
                    assert!(placed.is_some_and(|p| p.faces.is_none()));
                },
            )
            .textures_delta
            .clear();
            assert_eq!(m.level, chosen);
        }
    }

    /// Over no photo the parked loupe draws no faces tab, so none takes the
    /// pointer or the wheel above it, with finding people on or off.
    #[test]
    fn the_loupe_over_no_photo_leaves_the_place_of_its_faces_tab_alone() {
        for people in [true, false] {
            let ctx = egui::Context::default();
            let mut m = Magnifier {
                on: true,
                modes: [Mode::Eyes; Screen::COUNT],
                ..Default::default()
            };
            let view = Rect::from_min_size(Pos2::ZERO, Vec2::new(600., 400.));
            // The loupe, whether what is under it has the pointer, and whether
            // the loupe reads the wheel at `at`.
            let mut frame = |at: Pos2| {
                let mut out = None;
                ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(view),
                        events: vec![egui::Event::PointerMoved(at)],
                        ..Default::default()
                    },
                    |ui| {
                        let sense = egui::Sense::click_and_drag();
                        let under = ui.interact(view, egui::Id::new("under"), sense);
                        let placed = m
                            .empty(ui, view, Corner::default(), people)
                            .expect("parked");
                        let wheel = placed.wheel_area().contains(at);
                        out = Some((placed.bounds(), under.hovered(), wheel));
                    },
                )
                .textures_delta
                .clear();
                out.expect("drawn")
            };
            let (loupe, ..) = frame(Pos2::new(5., 5.));
            let above = Pos2::new(loupe.center().x, loupe.top() - TAB_HEIGHT / 4.);
            frame(above);
            let (_, under, wheel) = frame(above);
            assert!(under && !wheel, "{people}");
        }
    }

    /// While the photo loads, the parked loupe over its stand-in with Track
    /// Eyes shows the eye placed on the stand-in, as on the photo once it is
    /// in, rather than another part of it; while the eyes are still being
    /// placed, it waits with an empty glass.
    #[test]
    fn a_stand_in_shows_the_eye_with_track_eyes() {
        let ctx = egui::Context::default();
        let mut m = Magnifier {
            on: true,
            modes: [Mode::Eyes; Screen::COUNT],
            ..Default::default()
        };
        let photo = Rect::from_min_size(Pos2::ZERO, Vec2::new(600., 400.));
        let eyes = Eyes::Found {
            photo: 1,
            at: found(&[[0.8, 0.25]]),
            main: 0,
        };
        let texture = egui::TextureId::Managed(1);
        // Where the glass aims, and whether it painted the stand-in.
        let mut draw = |eyes: &Eyes| {
            let mut aim = None;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(photo),
                    ..Default::default()
                },
                |ui| {
                    aim = m
                        .stand_in(
                            ui,
                            texture,
                            StandInAt::whole(photo, photo),
                            [3000, 2000],
                            photo,
                            Corner::default(),
                            eyes,
                        )
                        .map(|p| p.aim);
                },
            );
            output.textures_delta.clear();
            let painted = output
                .shapes
                .iter()
                .any(|s| matches!(&s.shape, egui::Shape::Mesh(mesh) if mesh.texture_id == texture));
            (aim.expect("parked"), painted)
        };
        let (aim, painted) = draw(&eyes);
        assert!((aim - Pos2::new(480., 100.)).length() < 0.01, "{aim:?}");
        assert!(painted, "the stand-in, enlarged");
        let (_, painted) = draw(&Eyes::Placing);
        assert!(!painted, "an empty glass while the eyes are placed");
    }

    /// A camera preview of the whole frame stands in for a cropped photo,
    /// drawn past the crop and cut to it: Track Pointer's point is kept on
    /// the photo, so the glass shows the same point once the photo's pixels
    /// replace the preview, and before the pointer has been on it, the
    /// photo's middle rather than a cropped-out part. Track Eyes' eye,
    /// placed on the preview, stays where it is on the screen.
    #[test]
    fn a_stand_in_cut_to_the_crop_tracks_the_photo() {
        let ctx = egui::Context::default();
        let mut m = Magnifier {
            on: true,
            modes: [Mode::Track; Screen::COUNT],
            ..Default::default()
        };
        let view = Rect::from_min_size(Pos2::ZERO, Vec2::new(600., 400.));
        // The crop, the frame's top right quarter.
        let photo = Rect::from_min_max(Pos2::new(300., 0.), Pos2::new(600., 200.));
        let drawn = StandInAt {
            at: view,
            seen: photo,
            photo,
        };
        let texture = egui::TextureId::Managed(1);
        let aim = |m: &mut Magnifier, pointer: Option<Pos2>, eyes: &Eyes, loaded: bool| {
            let mut aim = None;
            let events = pointer.map(egui::Event::PointerMoved).into_iter();
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(view),
                    events: events.collect(),
                    ..Default::default()
                },
                |ui| {
                    let placed = match loaded {
                        false => m.stand_in(
                            ui,
                            texture,
                            drawn,
                            [3000, 2000],
                            view,
                            Corner::default(),
                            eyes,
                        ),
                        true => m.place(ui, None, photo, view, 0.4, Corner::default(), eyes),
                    };
                    aim = placed.map(|p| p.aim);
                },
            );
            output.textures_delta.clear();
            aim.expect("parked")
        };
        let near = |a: Pos2, b: Pos2| assert!(a.distance(b) < 0.01, "{a:?} {b:?}");
        near(aim(&mut m, None, &Eyes::Off, false), photo.center());
        let pointer = Pos2::new(450., 150.);
        near(aim(&mut m, Some(pointer), &Eyes::Off, false), pointer);
        near(aim(&mut m, None, &Eyes::Off, true), pointer);
        // An eye at (480, 100) on the screen, as a fraction of the preview.
        m.modes = [Mode::Eyes; Screen::COUNT];
        let eyes = Eyes::Found {
            photo: 1,
            at: found(&[[0.8, 0.25]]),
            main: 0,
        };
        near(aim(&mut m, None, &eyes, false), Pos2::new(480., 100.));
    }

    /// The glass shows the backdrop of the view it aims into: Develop's or
    /// its Reference View's, noted this pass, and none from a pass before.
    #[test]
    fn the_glass_shows_the_backdrop_of_the_view_it_aims_into() {
        let ctx = egui::Context::default();
        let mut m = Magnifier::default();
        let left = Rect::from_min_max(Pos2::ZERO, Pos2::new(100., 100.));
        let right = Rect::from_min_max(Pos2::new(100., 0.), Pos2::new(200., 100.));
        let mut pass = |note: bool| {
            let mut seen = [None; 2];
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                if note {
                    m.note_backdrop(ui, left, Color32::WHITE);
                    m.note_backdrop(ui, right, Color32::BLACK);
                }
                seen = [Pos2::new(50., 50.), Pos2::new(150., 50.)].map(|p| m.backdrop_at(ui, p));
            });
            output.textures_delta.clear();
            seen
        };
        assert_eq!(pass(true), [Some(Color32::WHITE), Some(Color32::BLACK)]);
        assert_eq!(pass(false), [None, None]);
    }

    /// Track Eyes fits the level to the face: the highest at which the glass
    /// shows half the face, from 0.125× for a large face up to 8× for a
    /// small one, whatever the view's zoom.
    #[test]
    fn track_eyes_fits_the_level_to_the_face() {
        let level = |face, diameter, view| LEVELS[fit_face(face, diameter, view)].0;
        // At Fit (0.2), a face 80 points across is 400 image pixels: a glass
        // 200 points across shows half of it at 1×, and 2× would show less.
        assert_eq!(level(80., 200., 0.2), 1.);
        assert_eq!(level(81., 200., 0.2), 0.5);
        assert_eq!(level(40., 200., 0.2), 2.);
        assert_eq!(level(20., 200., 0.2), 4.);
        assert_eq!(level(4., 200., 0.2), 8.);
        // A face 160 points across, 800 image pixels, shows at 0.5×, one
        // twice that at 0.25×, and one twice that again, as from a
        // medium-format camera, at 0.125×.
        assert_eq!(level(160., 200., 0.2), 0.5);
        assert_eq!(level(320., 200., 0.2), 0.25);
        assert_eq!(level(640., 200., 0.2), 0.125);
        // Larger than 0.125× can show, it shows as much of it as it can.
        assert_eq!(level(1600., 200., 0.2), 0.125);
        // A larger glass shows more of it.
        assert_eq!(level(40., 400., 0.2), 4.);
        // Zoomed in to 100%, a face 200 points across is 200 image pixels.
        assert_eq!(level(200., 200., 1.), 2.);
        assert_eq!(level(0., 200., 1.), 8.);
    }

    /// Parked on a face with Track Eyes, the loupe shows the level fitted to
    /// it in place of the one chosen, lower or higher, and the menu and the
    /// toolbar say so; a level chosen at this zoom, or Adapt to Zoom Changes
    /// off, shows as chosen; and with no face, it shows the level as the
    /// other modes do.
    #[test]
    fn a_loupe_tracking_eyes_shows_the_level_fitted_to_the_face() {
        let ctx = egui::Context::default();
        let photo = Rect::from_min_size(Pos2::ZERO, Vec2::new(600., 400.));
        let mut m = Magnifier {
            on: true,
            modes: [Mode::Eyes; Screen::COUNT],
            ..Default::default()
        };
        let place = |m: &mut Magnifier, face: f32, view: f32| {
            let eyes = Eyes::Found {
                photo: 1,
                at: vec![Eye {
                    at: [0.5, 0.5],
                    face,
                    id: 0,
                }],
                main: 0,
            };
            let mut level = 0.;
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(photo),
                    ..Default::default()
                },
                |ui| {
                    let placed = m
                        .place(ui, None, photo, photo, view, Corner::default(), &eyes)
                        .expect("parked");
                    level = m.level_of(&placed, view);
                },
            )
            .textures_delta
            .clear();
            level
        };
        // A face two fifths of the photo, 240 of its 600 points, at Fit
        // (0.2): 1200 image pixels, half of which the 200 point glass shows
        // at 0.25×.
        assert_eq!(place(&mut m, 0.4, 0.2), 0.25);
        // Half that, 600 image pixels, shows at 0.5×.
        assert_eq!(place(&mut m, 0.2, 0.2), 0.5);
        assert_eq!(m.level(0.2), 0.5, "as the toolbar names it");
        assert_eq!(m.level, FIRST_LEVEL, "1× is still the level chosen");
        // A small face is shown larger than 1×.
        assert_eq!(place(&mut m, 0.02, 0.2), 4.);
        // The wheel steps from the level shown, and the level chosen shows
        // at this zoom.
        m.scroll(-1., 0.2);
        assert_eq!(place(&mut m, 0.02, 0.2), 2.);
        assert_eq!(place(&mut m, 0.4, 0.2), 2.);
        // At another zoom it fits the face again.
        assert_eq!(place(&mut m, 0.2, 0.25), 0.5);
        m.raise = false;
        assert_eq!(place(&mut m, 0.2, 0.25), 2.);
        m.raise = true;
        // With no face, the level as the other modes show it: the 2× chosen
        // at 20% would magnify the view at 25% eight times, so 1×.
        let none = Eyes::Missing("No faces found");
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(photo),
                ..Default::default()
            },
            |ui| {
                let placed = m
                    .place(ui, None, photo, photo, 0.25, Corner::default(), &none)
                    .expect("parked");
                assert_eq!(m.level_of(&placed, 0.25), 1.);
            },
        )
        .textures_delta
        .clear();
        assert_eq!(m.level(0.25), 1.);
    }

    /// Over no photo whose zoom is known yet, the parked loupe has nothing to
    /// open to: its glass stays at rest rather than widening without end.
    #[test]
    fn the_parked_loupe_over_no_known_zoom_stays_at_rest() {
        let ctx = egui::Context::default();
        let view = Rect::from_min_size(Pos2::ZERO, Vec2::new(600., 400.));
        let mut m = Magnifier {
            on: true,
            modes: [Mode::Parked; Screen::COUNT],
            ..Default::default()
        };
        m.over_scale(0.);
        for _ in 0..3 {
            let mut placed = None;
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(view),
                    ..Default::default()
                },
                |ui| placed = m.empty(ui, view, Corner::default(), false),
            )
            .textures_delta
            .clear();
            let placed = placed.expect("the parked loupe");
            assert_eq!((placed.context, placed.clear), (1., 0.));
        }
    }

    /// Track Pointer's point off the photo on the grid's table stays the
    /// grid's: a view of one photo, the pointer off its photo, shows the last
    /// point the pointer had on a photo rather than one past its edge.
    #[test]
    fn track_pointer_s_point_on_the_table_stays_with_its_view() {
        let ctx = egui::Context::default();
        let view = Rect::from_min_size(Pos2::ZERO, Vec2::new(600., 400.));
        let photo = Rect::from_min_size(Pos2::new(100., 100.), Vec2::new(300., 200.));
        let mut m = Magnifier {
            on: true,
            modes: [Mode::Track; Screen::COUNT],
            ..Default::default()
        };
        let aim = |m: &mut Magnifier, hover: Option<Pos2>, table: Option<Pos2>| {
            let mut aim = Pos2::ZERO;
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(view),
                    ..Default::default()
                },
                |ui| {
                    if let Some(at) = table {
                        m.track_on_table(ui, at, photo);
                    }
                    let none = Eyes::Off;
                    let placed = m.place(ui, hover, photo, view, 0.1, Corner::default(), &none);
                    aim = placed.expect("the parked loupe").aim;
                },
            )
            .textures_delta
            .clear();
            aim
        };
        m.show_in(Screen::Grid);
        let on_photo = Pos2::new(200., 150.);
        assert_eq!(aim(&mut m, Some(on_photo), None), on_photo);
        let below = Pos2::new(200., 340.);
        assert_eq!(aim(&mut m, None, Some(below)), below);
        assert_eq!(aim(&mut m, None, None), below, "the grid keeps it");
        m.show_in(Screen::Loupe);
        assert_eq!(
            aim(&mut m, None, None),
            on_photo,
            "the Loupe's is on the photo"
        );
        m.show_in(Screen::Grid);
        assert_eq!(aim(&mut m, None, None), below);
        // Back on a photo, the point on the table goes.
        assert_eq!(aim(&mut m, Some(on_photo), None), on_photo);
        m.show_in(Screen::Loupe);
        assert_eq!(aim(&mut m, None, None), on_photo);
    }

    /// Shown a point of another photo, as the filmstrip's under the pointer,
    /// the parked loupe aims at it in every mode but Track Eyes on a face,
    /// where it shows the face's eye, fitted to it; the point it tracks on
    /// the photo in its view is left as it was, for when the pointer leaves
    /// the strip.
    #[test]
    fn a_parked_loupe_shows_a_point_of_the_filmstrip() {
        let ctx = egui::Context::default();
        let view = Rect::from_min_size(Pos2::ZERO, Vec2::new(600., 400.));
        let thumb = Rect::from_min_size(Pos2::new(100., 350.), Vec2::new(60., 40.));
        let pointer = Pos2::new(115., 360.);
        let face = Eyes::Found {
            photo: 2,
            at: vec![Eye {
                at: [0.75, 0.5],
                face: 0.3,
                id: 0,
            }],
            main: 0,
        };
        let place = |m: &mut Magnifier, eyes: &Eyes| {
            let mut aim = Pos2::ZERO;
            let mut fitted = None;
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(view),
                    ..Default::default()
                },
                |ui| {
                    let p =
                        m.place_showing(ui, pointer, thumb, view, 0.02, Corner::default(), eyes);
                    (aim, fitted) = (p.aim, p.fitted);
                },
            )
            .textures_delta
            .clear();
            (aim, fitted)
        };
        for mode in [Mode::Parked, Mode::Track, Mode::Eyes] {
            let mut m = Magnifier {
                on: true,
                modes: [mode; Screen::COUNT],
                track: Some([0.25, 0.25]),
                ..Default::default()
            };
            assert_eq!(place(&mut m, &Eyes::Unread).0, pointer, "{mode:?}");
            assert_eq!(m.track, Some([0.25, 0.25]), "{mode:?}");
            let (aim, fitted) = place(&mut m, &face);
            if mode == Mode::Eyes {
                assert_eq!(aim, Pos2::new(145., 370.));
                assert!(fitted.is_some());
            } else {
                assert_eq!(aim, pointer, "{mode:?}");
            }
        }
    }

    /// The magnifier's menu offers Track Eyes only while faces are found.
    #[test]
    fn the_menu_offers_track_eyes_only_with_faces_found() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut m = Magnifier::default();
        let menu = |m: &mut Magnifier, eyes: bool| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(600.))),
                    ..Default::default()
                },
                |ui| {
                    m.menu(ui, 1., eyes);
                },
            );
            output.textures_delta.clear();
            let tree = output
                .platform_output
                .accesskit_update
                .expect("accessibility");
            let item = tree
                .nodes
                .iter()
                .find(|(_, n)| {
                    n.label()
                        .is_some_and(|l| l.starts_with("Stay in Place, Track Eyes"))
                })
                .map(|(_, n)| n.clone())
                .expect("Track Eyes is listed");
            item.is_disabled()
        };
        assert!(menu(&mut m, false), "greyed out without faces");
        assert!(!menu(&mut m, true));
    }

    /// A photo for the parked loupe's shots: a gradient with a checker, rings
    /// and fine lines in it, 600 by 400 image pixels.
    fn parked_photo(ctx: &egui::Context) -> egui::TextureHandle {
        let (w, h) = (600usize, 400usize);
        let rgb: Vec<u8> = (0..w * h)
            .flat_map(|i| {
                let (x, y) = ((i % w) as f32, (i / w) as f32);
                let ring = (((x - 420.).hypot(y - 150.) / 9.) as u32).is_multiple_of(2);
                if x > 80. && x < 240. && y > 220. && y < 340. {
                    let on = ((x / 4.) as u32 + (y / 4.) as u32).is_multiple_of(2);
                    return if on { [235; 3] } else { [40; 3] };
                }
                if (x - 420.).hypot(y - 150.) < 110. && ring {
                    return [250, 210, 90];
                }
                if (x as u32 + y as u32).is_multiple_of(23) {
                    return [20, 20, 30];
                }
                [
                    (60. + x / 5.) as u8,
                    (90. + y / 4.) as u8,
                    (190. - x / 6.) as u8,
                ]
            })
            .collect();
        ctx.load_texture(
            "parked-photo",
            egui::ColorImage::from_rgb([w, h], &rgb),
            egui::TextureOptions::LINEAR,
        )
    }

    /// Draws the photo at `photo` and the parked loupe on it, `held` as far
    /// open as that, from 0 to 1.
    fn draw_parked(e: &mut Editor, ui: &egui::Ui, photo: Rect, held: f32, eyes: &Eyes) {
        let size = [600, 400];
        let texture = e.preview.texture.as_ref().expect("the photo").id();
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.));
        ui.painter().image(texture, photo, uv, Color32::WHITE);
        let ppp = ui.ctx().pixels_per_point();
        let scale = view_scale(photo, size, ppp);
        let view = ui.max_rect();
        let mut placed = e
            .view
            .magnifier
            .place(ui, None, photo, view, scale, Corner::default(), eyes)
            .expect("parked");
        if held > 0. {
            let open = e.view.magnifier.level(scale) / scale;
            placed.context = 1. + (open - 1.) * held;
            placed.clear = held;
        }
        let level = e.view.magnifier.level_of(&placed, scale);
        let lens = placed.lens(photo, size, level, ppp).expect("fits");
        paint_lens(ui, &lens, None, Some(texture), size);
    }

    /// The parked loupe at rest on the photo; held, half open and open to
    /// clear glass with the circle on what it will magnify; and over the
    /// photo's bottom edge.
    #[test]
    fn shots_magnifier_parked() {
        for (name, held, at) in [
            ("magnifier_parked", 0., [0.62, 0.45]),
            ("magnifier_parked_opening", 0.5, [0.8, 0.5]),
            ("magnifier_parked_held", 1., [0.8, 0.5]),
            // Over the photo's bottom edge, the backdrop past it.
            ("magnifier_parked_edge", 0., [0.4, 0.921]),
        ] {
            crate::app::ui::shots::shot(
                name,
                Vec2::new(560., 380.),
                |e, ctx| {
                    e.preview.texture = Some(parked_photo(ctx).into());
                    e.view.magnifier.set_mode(super::Mode::Parked);
                    e.view.magnifier.at = Some(at);
                },
                |e, ctx| {
                    crate::app::ui::shots::panel(ctx, 560., |ui| {
                        ui.set_height(380.);
                        let photo = Rect::from_min_size(Pos2::new(40., 30.), Vec2::new(480., 320.));
                        draw_parked(e, ui, photo, held, &Eyes::Off);
                    });
                },
            );
        }
        // The smallest loupe at the lowest level: the longest name in its heel.
        crate::app::ui::shots::shot(
            "magnifier_parked_smallest_eighth",
            Vec2::new(560., 380.),
            |e, ctx| {
                e.preview.texture = Some(parked_photo(ctx).into());
                e.view.magnifier.set_mode(super::Mode::Parked);
                e.view.magnifier.at = Some([0.62, 0.45]);
                e.view.magnifier.diameter = LEAST_DIAMETER;
                e.view.magnifier.raise = false;
                e.view.magnifier.level =
                    LEVELS.len() - 1 - LEVELS.iter().rev().position(|(l, _)| *l == 0.125).unwrap();
            },
            |e, ctx| {
                crate::app::ui::shots::panel(ctx, 560., |ui| {
                    ui.set_height(380.);
                    let photo = Rect::from_min_size(Pos2::new(40., 30.), Vec2::new(480., 320.));
                    draw_parked(e, ui, photo, 0., &Eyes::Off);
                });
            },
        );
    }

    /// A stand-in preview's shape, at the long edge the photo is taken to
    /// have: upright or turned, as the preview already is.
    #[test]
    fn a_stand_in_takes_its_preview_s_shape_at_the_long_edge() {
        assert_eq!(
            stand_in_size(6000, Vec2::new(300., 200.)),
            Some([6000, 4000])
        );
        assert_eq!(
            stand_in_size(6000, Vec2::new(200., 300.)),
            Some([4000, 6000])
        );
        assert_eq!(stand_in_size(0, Vec2::new(300., 200.)), None);
        assert_eq!(stand_in_size(6000, Vec2::ZERO), None);
    }

    /// At the view's own zoom, a badge the view drew on the photo under the
    /// glass, as a stack's count, shows over that photo in the glass, as it
    /// does on the photos beside it, rather than under the photo's pixels.
    /// So it does for a camera preview of a cropped edit, whose uncropped
    /// frame reaches over a photo drawn after it.
    #[test]
    fn a_badge_on_the_photo_shows_over_it_in_the_glass() {
        let photo = Rect::from_min_size(Pos2::new(100., 100.), Vec2::new(200., 200.));
        let uncropped = photo.expand(150.);
        let texture = egui::TextureId::User(1);
        let neighbour = egui::TextureId::User(2);
        let badge = Color32::from_rgb(200, 10, 20);
        for frame in [photo, uncropped] {
            let ctx = egui::Context::default();
            let mut m = Magnifier {
                on: true,
                ..Default::default()
            };
            let size = [frame.width() as u32, frame.height() as u32];
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(600., 600.))),
                    ..Default::default()
                },
                |ui| {
                    let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.));
                    ui.painter().image(texture, photo, uv, Color32::WHITE);
                    ui.painter().rect_filled(
                        Rect::from_center_size(photo.center(), Vec2::splat(20.)),
                        0.,
                        badge,
                    );
                    // The next cell's photo, inside the uncropped frame.
                    let next = Rect::from_min_size(Pos2::new(310., 100.), Vec2::splat(80.));
                    ui.painter().image(neighbour, next, uv, Color32::WHITE);
                    let table = [Table::drawn(ui, ui.max_rect())];
                    let placed = m
                        .place_on_canvas(
                            ui,
                            Some(photo.center()),
                            frame,
                            ui.max_rect(),
                            1.,
                            Corner::default(),
                            &Eyes::Off,
                        )
                        .expect("placed");
                    // At 1×, the glass shows the photo at the view's own zoom.
                    let lens = placed.lens_on_table(frame, size, 1., 1.).expect("fits");
                    let part = [
                        photo.min.x - frame.min.x,
                        photo.min.y - frame.min.y,
                        photo.width(),
                        photo.height(),
                    ];
                    paint_lens_on_table(
                        ui,
                        &lens,
                        None,
                        Some((texture, part)),
                        size,
                        None,
                        frame,
                        photo,
                        photo,
                        &table,
                    );
                },
            );
            output.textures_delta.clear();
            let meshes: Vec<&egui::Mesh> = output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Mesh(m) => Some(&**m),
                    _ => None,
                })
                .collect();
            let photo_in_glass = meshes
                .iter()
                .rposition(|m| m.texture_id == texture)
                .expect("the photo in the glass");
            assert!(
                meshes[photo_in_glass + 1..]
                    .iter()
                    .any(|m| m.vertices.iter().any(|v| v.color == badge)),
                "the badge, over the photo in the glass, in a frame of {frame:?}"
            );
        }
    }

    /// The table keeps the photos' own pixels while magnified, and fades
    /// icons with the other details, though they are images too.
    #[test]
    fn the_table_tells_a_photo_from_an_icon() {
        let image = |side: f32, texture| {
            egui::Shape::image(
                texture,
                Rect::from_min_size(Pos2::ZERO, Vec2::splat(side)),
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.)),
                Color32::WHITE,
            )
        };
        let texture = egui::TextureId::User(7);
        assert!(is_photo(&image(120., texture)));
        assert!(!is_photo(&image(16., texture)));
        // A panorama's thumbnail at the grid's least size.
        let panorama = egui::Shape::image(
            texture,
            Rect::from_min_size(Pos2::ZERO, Vec2::new(90., 22.5)),
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.)),
            Color32::WHITE,
        );
        assert!(is_photo(&panorama));
        assert!(!is_photo(&image(120., egui::TextureId::default())));
    }

    /// The long edge a loading photo is taken to have is the catalog's,
    /// looked up once per photo, else the last photo's.
    #[test]
    fn a_loading_photo_s_size_is_the_catalog_s_else_the_last_photo_s() {
        let (a, b) = (crate::catalog::PhotoId(1), crate::catalog::PhotoId(2));
        let mut m = Magnifier::default();
        let looked = std::cell::Cell::new(0);
        let looked = &looked;
        let lookup = |long| {
            move || {
                looked.set(looked.get() + 1);
                long
            }
        };
        let (here, there) = (
            std::path::Path::new("/a.dng"),
            std::path::Path::new("/b.dng"),
        );
        assert_eq!(m.guess_long(a, here, lookup(None)), None);
        m.note_size([5000, 3000]);
        assert_eq!(m.guess_long(a, here, lookup(None)), Some(5000));
        assert_eq!(looked.get(), 1, "looked up once for the photo");
        assert_eq!(m.guess_long(b, there, lookup(Some(8000))), Some(8000));
        assert_eq!(m.guess_long(b, there, lookup(None)), Some(8000));
        assert_eq!(looked.get(), 2);
        // The same id in another catalog, of another file, is looked up again.
        assert_eq!(m.guess_long(b, here, lookup(Some(12000))), Some(12000));
        assert_eq!(looked.get(), 3);
    }

    /// A photo the catalog had no size for is looked up again once its size
    /// may have been saved, rather than the miss being kept while it shows.
    #[test]
    fn a_photo_s_missing_size_is_looked_up_again() {
        let a = crate::catalog::PhotoId(1);
        let path = std::path::Path::new("/a.dng");
        let mut m = Magnifier::default();
        let start = std::time::Instant::now();
        assert_eq!(m.guess_long_at(a, path, || None, start), None);
        let soon = start + RECHECK_RECORDED / 2;
        assert_eq!(
            m.guess_long_at(a, path, || panic!("looked up again at once"), soon),
            None
        );
        let later = start + RECHECK_RECORDED;
        assert_eq!(m.guess_long_at(a, path, || Some(6000), later), Some(6000));
        let much_later = later + 10 * RECHECK_RECORDED;
        assert_eq!(
            m.guess_long_at(a, path, || panic!("a size found is kept"), much_later),
            Some(6000)
        );
    }

    /// The parked loupe while the next photo loads under it, the photo's
    /// preview shown: its glass shows the preview enlarged, the rest of it as
    /// ever; and empty, over a photo in the filmstrip it can't show.
    #[test]
    fn shots_magnifier_waiting() {
        for (name, stand_in) in [("magnifier_waiting", true), ("magnifier_empty", false)] {
            crate::app::ui::shots::shot(
                name,
                Vec2::new(560., 380.),
                |e, ctx| {
                    e.preview.texture = Some(parked_photo(ctx).into());
                    e.view.magnifier.set_mode(super::Mode::Eyes);
                    e.view.magnifier.at = Some([0.62, 0.45]);
                },
                |e, ctx| {
                    crate::app::ui::shots::panel(ctx, 560., |ui| {
                        ui.set_height(380.);
                        let photo = Rect::from_min_size(Pos2::new(40., 30.), Vec2::new(480., 320.));
                        let texture = e.preview.texture.as_ref().expect("the photo").id();
                        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.));
                        ui.painter().image(texture, photo, uv, Color32::WHITE);
                        let view = ui.max_rect();
                        if stand_in {
                            let size = stand_in_size(3000, photo.size()).expect("a size");
                            e.view.magnifier.stand_in(
                                ui,
                                texture,
                                StandInAt::whole(photo, photo),
                                size,
                                view,
                                Corner::default(),
                                &Eyes::Off,
                            );
                        } else {
                            e.view.magnifier.empty(ui, view, Corner::default(), false);
                        }
                    });
                },
            );
        }
    }

    /// The pointer, as the system draws it over the lens that follows it, in
    /// the shots, which show no system pointer.
    fn paint_crosshair(ui: &egui::Ui, at: Pos2) {
        let painter = ui.ctx().layer_painter(egui::LayerId::new(
            egui::Order::Debug,
            egui::Id::new("shot-pointer"),
        ));
        for (width, color) in [(3., Color32::WHITE), (1., Color32::BLACK)] {
            let stroke = Stroke::new(width, color);
            painter.line_segment([at - Vec2::new(9., 0.), at + Vec2::new(9., 0.)], stroke);
            painter.line_segment([at - Vec2::new(0., 9.), at + Vec2::new(0., 9.)], stroke);
        }
    }

    /// The lens beside the pointer over the photo, above and to its right,
    /// below it near the window's top, and to its left near its right edge;
    /// and the loupe parked with Track Pointer, showing what the pointer is
    /// on across the photo.
    #[test]
    fn shots_magnifier_beside_the_pointer() {
        for (name, mode, pointer) in [
            (
                "magnifier_follow",
                super::Mode::Follow,
                Pos2::new(200., 260.),
            ),
            (
                "magnifier_follow_top",
                super::Mode::Follow,
                Pos2::new(200., 80.),
            ),
            (
                "magnifier_follow_right",
                super::Mode::Follow,
                Pos2::new(470., 250.),
            ),
            // On the canvas beside the photo, where its edge comes into the glass.
            (
                "magnifier_follow_beside",
                super::Mode::Follow,
                Pos2::new(26., 230.),
            ),
            ("magnifier_track", super::Mode::Track, Pos2::new(420., 140.)),
        ] {
            crate::app::ui::shots::shot(
                name,
                Vec2::new(560., 380.),
                |e, ctx| {
                    e.preview.texture = Some(parked_photo(ctx).into());
                    e.view.magnifier.set_mode(mode);
                },
                |e, ctx| {
                    crate::app::ui::shots::panel(ctx, 560., |ui| {
                        ui.set_height(380.);
                        let photo = Rect::from_min_size(Pos2::new(40., 30.), Vec2::new(480., 320.));
                        let size = [600, 400];
                        let texture = e.preview.texture.as_ref().expect("the photo").id();
                        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.));
                        ui.painter().image(texture, photo, uv, Color32::WHITE);
                        let ppp = ui.ctx().pixels_per_point();
                        let scale = view_scale(photo, size, ppp);
                        let view = ui.max_rect();
                        let magnifier = &mut e.view.magnifier;
                        let placed = magnifier
                            .place_on_canvas(
                                ui,
                                Some(pointer),
                                photo,
                                view,
                                scale,
                                Corner::default(),
                                &Eyes::Off,
                            )
                            .expect("placed");
                        let level = magnifier.level_of(&placed, scale);
                        let lens = placed.lens_on_table(photo, size, level, ppp).expect("fits");
                        paint_lens(ui, &lens, None, Some(texture), size);
                        paint_crosshair(ui, pointer);
                    });
                },
            );
        }
    }

    /// The parked loupe's level, clicked, opens the magnifier's menu, with
    /// Stay in Place chosen.
    #[test]
    fn shots_magnifier_parked_menu() {
        // Without faces found, Track Eyes is greyed out; with them, offered.
        for (name, eyes) in [
            ("magnifier_parked_menu", Eyes::Off),
            ("magnifier_parked_menu_eyes", Eyes::Unread),
        ] {
            crate::app::ui::shots::shot_clicking(
                name,
                Vec2::new(560., 520.),
                &["Magnifier level"],
                None,
                |e, ctx| {
                    e.preview.texture = Some(parked_photo(ctx).into());
                    e.view.magnifier.set_mode(super::Mode::Parked);
                    e.view.magnifier.at = Some([0.35, 0.4]);
                },
                |e, ctx| {
                    crate::app::ui::shots::panel(ctx, 560., |ui| {
                        ui.set_height(520.);
                        let photo = Rect::from_min_size(Pos2::new(40., 30.), Vec2::new(480., 320.));
                        draw_parked(e, ui, photo, 0., &eyes);
                    });
                },
            );
        }
    }

    /// The parked loupe with Track Eyes: on the second of three faces, the
    /// tab on its rim saying so between its arrows, the next arrow hovered;
    /// on a photo's one face, with no tab; and on a photo with none, the tab
    /// saying so while it tracks the pointer; and on a face as wide as the
    /// photo, fitted to it at 0.5×. Its eyes here are the rings' middle, the
    /// checker's and a line's.
    #[test]
    fn shots_magnifier_eyes() {
        let three = Eyes::Found {
            photo: 1,
            at: found(&[[0.25, 0.7], [0.7, 0.375], [0.9, 0.2]]),
            main: 1,
        };
        let one = Eyes::Found {
            photo: 2,
            at: found(&[[0.7, 0.375]]),
            main: 0,
        };
        let none = Eyes::Missing("No faces found");
        let large = Eyes::Found {
            photo: 3,
            at: vec![Eye {
                at: [0.7, 0.375],
                face: 1.,
                id: 0,
            }],
            main: 0,
        };
        for (name, eyes, at, hover) in [
            ("magnifier_eyes", three, [0.3, 0.62], true),
            ("magnifier_eyes_large_face", large, [0.3, 0.62], false),
            ("magnifier_eyes_one", one, [0.3, 0.62], false),
            ("magnifier_eyes_none", none, [0.72, 0.6], false),
            // Small, near the view's top: the tab still clears the glass,
            // saying the longest reason it gives.
            (
                "magnifier_eyes_top",
                Eyes::Missing(crate::app::library::people::placing::UNREADABLE),
                [0.5, 0.25],
                false,
            ),
        ] {
            let hovered = hover.then_some("Next face");
            crate::app::ui::shots::shot_clicking(
                name,
                Vec2::new(560., 380.),
                &[],
                hovered,
                |e, ctx| {
                    e.preview.texture = Some(parked_photo(ctx).into());
                    e.view.magnifier.set_mode(super::Mode::Eyes);
                    e.view.magnifier.at = Some(at);
                    if name == "magnifier_eyes_top" {
                        e.view.magnifier.diameter = LEAST_DIAMETER;
                    }
                },
                |e, ctx| {
                    crate::app::ui::shots::panel(ctx, 560., |ui| {
                        ui.set_height(380.);
                        let photo = Rect::from_min_size(Pos2::new(40., 30.), Vec2::new(480., 320.));
                        draw_parked(e, ui, photo, 0., &eyes);
                    });
                },
            );
        }
    }

    /// The parked loupe over a RAW's camera preview, standing in while its
    /// 1:1 preview is built: the camera mark in its heel, its tip shown, of a
    /// preview of the whole photo and of a reduced one; at rest beside the
    /// level; at the smallest size the grip allows, where the mark must
    /// still clear the glass; and over an edited JPEG's own file.
    #[test]
    fn shots_magnifier_camera_preview() {
        let id = egui::Id::new("shot-camera");
        let camera = |photo| CameraMark::new(id, [600, 400], photo);
        for (name, mark, diameter, hover) in [
            ("magnifier_camera_preview", camera(None), DIAMETER, true),
            (
                "magnifier_camera_preview_reduced",
                camera(Some([2424, 1616])),
                DIAMETER,
                true,
            ),
            (
                "magnifier_camera_preview_at_rest",
                camera(None),
                DIAMETER,
                false,
            ),
            (
                "magnifier_camera_preview_small",
                camera(None),
                LEAST_DIAMETER,
                false,
            ),
            (
                "magnifier_file_preview",
                CameraMark::file(id),
                DIAMETER,
                true,
            ),
        ] {
            let label = mark.tip.clone();
            crate::app::ui::shots::shot_clicking(
                name,
                Vec2::new(560., 380.),
                &[],
                hover.then_some(label.as_str()),
                |e, ctx| {
                    e.preview.texture = Some(parked_photo(ctx).into());
                    e.view.magnifier.set_mode(super::Mode::Parked);
                    e.view.magnifier.at = Some([0.55, 0.42]);
                    e.view.magnifier.diameter = diameter;
                },
                move |e, ctx| {
                    crate::app::ui::shots::panel(ctx, 560., |ui| {
                        ui.set_height(380.);
                        let photo = Rect::from_min_size(Pos2::new(40., 30.), Vec2::new(480., 320.));
                        let size = [600, 400];
                        let texture = e.preview.texture.as_ref().expect("the photo").id();
                        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.));
                        ui.painter().image(texture, photo, uv, Color32::WHITE);
                        let ppp = ui.ctx().pixels_per_point();
                        let scale = view_scale(photo, size, ppp);
                        let placed = e
                            .view
                            .magnifier
                            .place(
                                ui,
                                None,
                                photo,
                                ui.max_rect(),
                                scale,
                                Corner::default(),
                                &Eyes::Off,
                            )
                            .expect("parked");
                        let level = e.view.magnifier.level_of(&placed, scale);
                        let lens = placed.lens(photo, size, level, ppp).expect("fits");
                        let whole = [0., 0., 600., 400.];
                        let mark = CameraMark {
                            id: mark.id,
                            tip: mark.tip.clone(),
                        };
                        paint_lens_with(
                            ui,
                            &lens,
                            Some((texture, whole)),
                            Some((texture, whole)),
                            size,
                            Some(&mark),
                        );
                    });
                },
            );
        }
    }

    /// The camera mark says the lens shows the camera's preview, and names
    /// one well short of the photo by its long edge, turned or not; a photo
    /// of unknown size is not said to be larger.
    #[test]
    fn the_camera_mark_names_a_reduced_preview_by_its_size() {
        let tip = |preview, photo| CameraMark::new(egui::Id::NULL, preview, photo).tip;
        let reduced = "Camera preview, 1616 px, not your edit";
        assert_eq!(tip([1616, 1080], Some([6000, 4000])), reduced);
        assert_eq!(tip([1080, 1616], Some([6000, 4000])), reduced);
        let whole = "Camera preview, not your edit";
        assert_eq!(tip([6000, 4000], Some([6000, 4000])), whole);
        // A few columns short of the sensor's default crop is the whole photo.
        assert_eq!(tip([5976, 3984], Some([6000, 4000])), whole);
        assert_eq!(tip([1616, 1080], None), whole);
    }

    /// The region is wider than the circle, stays put for small moves, and stays
    /// inside the photo.
    #[test]
    fn region_follows_the_pointer_in_steps() {
        let size = [6000, 4000];
        let r = region_around([3000., 2000.], 400., size);
        assert_eq!(r[2], 640);
        assert!(r[0] as f32 <= 3000. - 200. && (r[0] + r[2]) as f32 >= 3000. + 200.);
        assert_eq!(region_around([3040., 2030.], 400., size), r);
        assert_ne!(region_around([3060., 2000.], 400., size), r);
        let corner = region_around([10., 10.], 400., size);
        assert_eq!([corner[0], corner[1]], [0, 0]);
        let far = region_around([5999., 3999.], 400., size);
        assert_eq!([far[0] + far[2], far[1] + far[3]], size);
    }

    /// The lens magnifies the view at least twice: at Fit it shows the level
    /// chosen, near 100% 2× and at 150% 4×, and the level chosen is kept for
    /// when the view zooms out again.
    #[test]
    fn the_lens_magnifies_the_view_at_least_twice() {
        let magnifier = Magnifier::default();
        assert_eq!(magnifier.level(0.2), 1.);
        assert_eq!(magnifier.level(0.5), 1.);
        assert_eq!(magnifier.level(0.6), 2.);
        assert_eq!(magnifier.level(0.95), 2.);
        assert_eq!(magnifier.level(1.), 2.);
        assert_eq!(magnifier.level(1.5), 4.);
        assert_eq!(magnifier.level(2.5), 8.);
        assert_eq!(magnifier.level(4.), 8.);
        // Past what the top level can double, the top level.
        assert_eq!(magnifier.level(16.), 8.);
        let magnifier = Magnifier {
            level: index(4.),
            ..Default::default()
        };
        assert_eq!(magnifier.level(1.), 4.);
    }

    /// Adapt to Zoom Changes lowers the level too, where the one chosen would
    /// magnify the view more than six times: a photo fitted at 12% shows 0.5×
    /// rather than 1×, 8.3 times the view. 1× stays down to a Fit of 1/6, as
    /// 1:1 pixels are what focus is checked by.
    #[test]
    fn the_lens_magnifies_a_small_fit_at_most_six_times() {
        let magnifier = Magnifier::default();
        assert_eq!(magnifier.level(0.12), 0.5);
        assert_eq!(magnifier.level(0.16), 0.5);
        assert_eq!(magnifier.level(0.17), 1.);
        // No lower than 0.5×, where even it magnifies more: the levels below
        // it show only when chosen.
        assert_eq!(magnifier.level(0.05), 0.5);
        assert_eq!(magnifier.level(0.01), 0.5);
        let mut magnifier = Magnifier::default();
        magnifier.choose(index(0.125), 0.05);
        assert_eq!(magnifier.level(0.05), 0.125);
        // Kept, as any level chosen is, where it still magnifies the view twice.
        assert_eq!(magnifier.level(0.04), 0.125);
        assert_eq!(magnifier.level(1.), 2.);
        // 4× chosen shows 1× at 20%, and 4× again at 100%.
        let magnifier = Magnifier {
            level: index(4.),
            ..Default::default()
        };
        assert_eq!(magnifier.level(0.2), 1.);
        assert_eq!(magnifier.level(1.), 4.);
        // 8× chosen at Fit is kept there, and shows 4× at 100%.
        let mut magnifier = Magnifier::default();
        magnifier.choose(index(8.), 0.12);
        assert_eq!(magnifier.level(0.12), 8.);
        assert_eq!(magnifier.level(1.), 4.);
        assert_eq!(magnifier.level(2.), 8.);
        // Off, the level chosen shows at any zoom.
        magnifier.raise = false;
        assert_eq!(magnifier.level(1.), 8.);
    }

    /// A wheel notch steps from the level the lens shows, a part notch waits for
    /// the rest of it, and down stops at the least level that magnifies the view
    /// twice.
    #[test]
    fn the_wheel_steps_from_the_level_shown() {
        let mut magnifier = Magnifier::default();
        magnifier.scroll(0.5, 0.2);
        assert_eq!(magnifier.level(0.2), 1.);
        magnifier.scroll(0.5, 0.2);
        assert_eq!(magnifier.level(0.2), 2.);
        magnifier.scroll(1., 0.2);
        magnifier.scroll(1., 0.2);
        magnifier.scroll(1., 0.2);
        assert_eq!(magnifier.level(0.2), 8.);
        magnifier.scroll(-1., 0.2);
        assert_eq!(magnifier.level(0.2), 4.);
        // Near 100% the lens shows 2× though 1× is chosen; up steps from 2×.
        let mut magnifier = Magnifier::default();
        assert_eq!(magnifier.level(0.95), 2.);
        magnifier.scroll(1., 0.95);
        assert_eq!(magnifier.level(0.95), 4.);
        magnifier.scroll(-1., 0.95);
        assert_eq!(magnifier.level(0.95), 2.);
    }

    /// Adapt to Zoom Changes yields to a level chosen: the wheel or the menu
    /// sets one below what it would raise the lens to, which shows at that
    /// zoom; a change of zoom raises it again.
    #[test]
    fn a_level_chosen_overrides_adapting_to_the_zoom() {
        let mut magnifier = Magnifier::default();
        magnifier.scroll(-1., 0.95);
        assert_eq!(magnifier.level(0.95), 1.);
        // Within a hair of that zoom, as the toolbar and the lens measure it.
        assert_eq!(magnifier.level(0.951), 1.);
        assert_eq!(magnifier.level(1.5), 4.);
        assert_eq!(magnifier.level(0.2), 1.);
        // Chosen from the menu, at 150%.
        magnifier.choose(index(2.), 1.5);
        assert_eq!(magnifier.level(1.5), 2.);
        assert_eq!(magnifier.level(0.95), 2.);
        assert_eq!(magnifier.level(2.5), 8.);
    }

    /// With Adapt to Zoom Changes off, the lens shows the level chosen at any zoom, smaller
    /// than the view or not, and the wheel steps down to 0.125×.
    #[test]
    fn without_adapting_to_zoom_changes_the_lens_shows_the_level_chosen() {
        let mut magnifier = Magnifier {
            raise: false,
            ..Default::default()
        };
        assert_eq!(magnifier.level(1.5), 1.);
        magnifier.scroll(1., 1.5);
        assert_eq!(magnifier.level(1.5), 2.);
        magnifier.scroll(-1., 1.5);
        magnifier.scroll(-1., 1.5);
        assert_eq!(magnifier.level(1.5), 0.5);
        magnifier.scroll(-1., 1.5);
        magnifier.scroll(-1., 1.5);
        assert_eq!(magnifier.level(1.5), 0.125);
        magnifier.scroll(-1., 1.5);
        assert_eq!(magnifier.level(1.5), 0.125);
        magnifier.scroll(1., 1.5);
        magnifier.scroll(1., 1.5);
        magnifier.scroll(1., 1.5);
        assert_eq!(magnifier.level(1.5), 1.);
        // Turned back on, the 1× chosen at this zoom stays; another zoom
        // raises it.
        magnifier.raise = true;
        assert_eq!(magnifier.level(1.5), 1.);
        assert_eq!(magnifier.level(1.6), 4.);
    }

    /// Zoomed in, the wheel over the lens steps its level, from the least that
    /// magnifies the view twice down to 0.125× if asked, and doesn't pan the photo
    /// under it.
    #[test]
    fn zoomed_in_the_wheel_over_the_lens_sets_its_level() {
        let ctx = egui::Context::default();
        let mut editor = developing(&ctx);
        editor.view.zoom.on = true;
        editor.view.zoom.level = 1.;
        editor.toggle_magnifier();
        let frame = |editor: &mut Editor, delta: f32| {
            let mut events = vec![egui::Event::PointerMoved(Pos2::new(100., 100.))];
            if delta != 0. {
                events.push(egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: Vec2::new(0., delta),
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(200.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    editor.viewport_ui(ui);
                },
            )
            .textures_delta
            .clear();
        };
        frame(&mut editor, 0.);
        let pan = editor.view.zoom.pan;
        assert_eq!(editor.toolbar_magnifier_level(), 2.);
        let steps = [
            (1., 4.),
            (1., 8.),
            (1., 8.),
            (-1., 4.),
            (-1., 2.),
            (-1., 1.),
            (-1., 0.5),
            (-1., 0.25),
            (-1., 0.125),
            (-1., 0.125),
        ];
        for (delta, level) in steps {
            frame(&mut editor, delta);
            // The rest of a smooth scroll, which would pan.
            frame(&mut editor, 0.);
            frame(&mut editor, 0.);
            assert_eq!(editor.view.magnifier.level(1.), level);
            assert_eq!(editor.toolbar_magnifier_level(), level);
            assert_eq!(editor.view.zoom.pan, pan);
        }
        // Off, the wheel pans as before.
        editor.toggle_magnifier();
        frame(&mut editor, -1.);
        frame(&mut editor, 0.);
        assert_ne!(editor.view.zoom.pan, pan);
    }

    /// Before alone (\) magnifies Before's recipe in Before's magnifier lane,
    /// leaving After's lane unused.
    #[test]
    fn before_only_magnifies_before_in_its_own_lane() {
        use crate::app::develop::before_after::Compare;
        let ctx = egui::Context::default();
        let mut editor = developing(&ctx);
        editor.core.document.edit.setup_mut().exposure = 2.0;
        editor.view.compare = Compare::BeforeOnly;
        editor.toggle_magnifier();

        let frame = |editor: &mut Editor, at: Pos2| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(200.))),
                    events: vec![egui::Event::PointerMoved(at)],
                    ..Default::default()
                },
                |ui| {
                    editor.viewport_ui(ui);
                },
            )
            .textures_delta
            .clear();
        };
        let centre = Pos2::new(100., 100.);
        frame(&mut editor, centre);
        frame(&mut editor, centre);
        let asked = editor
            .preview
            .before_magnifier
            .submitted
            .as_ref()
            .expect("BeforeOnly submits to before_magnifier");
        assert_eq!(asked.recipe.exposure, 0.0, "Before uses Before's settings");
        assert!(
            editor.preview.magnifier.submitted.is_none(),
            "After's magnifier lane stays unused in BeforeOnly"
        );
    }

    /// Side-by-side Before/After mirrors paired lenses across both halves when
    /// following the pointer (just like Compare with focus linked), and shares
    /// one parked loupe across both halves.
    #[test]
    fn side_by_side_before_after_mirrors_lenses_and_shares_parked_loupe() {
        use crate::app::develop::before_after::{Axis, Compare};
        let ctx = egui::Context::default();
        let mut editor = developing(&ctx);
        editor.core.document.edit.setup_mut().exposure = 2.0;
        editor.view.compare = Compare::SideBySide(Axis::LeftRight);
        editor.toggle_magnifier();

        let frame = |editor: &mut Editor, at: Pos2| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(600., 300.))),
                    events: vec![egui::Event::PointerMoved(at)],
                    ..Default::default()
                },
                |ui| {
                    editor.viewport_ui(ui);
                },
            )
            .textures_delta
            .clear();
        };

        // Hover the After (right) half: frame 1 lays out, frame 2 asks for
        // readout samples (yielding the magnifier to the edit render), and
        // frame 3 submits both paired magnifier lenses.
        let after_pt = Pos2::new(450., 150.);
        frame(&mut editor, after_pt);
        frame(&mut editor, after_pt);
        frame(&mut editor, after_pt);
        let after_job = editor
            .preview
            .magnifier
            .submitted
            .as_ref()
            .expect("After lens submitted");
        let before_job = editor
            .preview
            .before_magnifier
            .submitted
            .as_ref()
            .expect("mirrored Before lens submitted");
        assert_eq!(after_job.recipe.exposure, 2.0);
        assert_eq!(before_job.recipe.exposure, 0.0);
        assert_eq!(
            after_job.region, before_job.region,
            "paired lenses sample the same region"
        );

        // Hover the Before (left) half: both lenses still submit together.
        editor.preview.magnifier.clear();
        editor.preview.before_magnifier.clear();
        let before_pt = Pos2::new(150., 150.);
        frame(&mut editor, before_pt);
        frame(&mut editor, before_pt);
        assert!(editor.preview.before_magnifier.submitted.is_some());
        assert!(editor.preview.magnifier.submitted.is_some());

        // Parked Stay in Place: one loupe, showing whichever half it sits over.
        editor.preview.magnifier.clear();
        editor.preview.before_magnifier.clear();
        editor.view.magnifier.set_mode(Mode::Parked);
        editor.view.magnifier.park_at([0.2, 0.5]);
        frame(&mut editor, Pos2::new(590., 10.));
        assert!(
            editor.preview.before_magnifier.submitted.is_some(),
            "parked over Before shows Before"
        );
        assert!(editor.preview.magnifier.submitted.is_none());

        editor.preview.magnifier.clear();
        editor.preview.before_magnifier.clear();
        editor.view.magnifier.park_at([0.8, 0.5]);
        frame(&mut editor, Pos2::new(590., 10.));
        assert!(
            editor.preview.magnifier.submitted.is_some(),
            "parked over After shows After"
        );
        assert!(editor.preview.before_magnifier.submitted.is_none());

        // Parked Track Pointer: shows whichever half the pointer is on.
        editor.preview.magnifier.clear();
        editor.preview.before_magnifier.clear();
        editor.view.magnifier.set_mode(Mode::Track);
        editor.view.magnifier.park_at([0.85, 0.85]);
        frame(&mut editor, before_pt);
        frame(&mut editor, before_pt);
        assert!(
            editor.preview.before_magnifier.submitted.is_some(),
            "Track Pointer on Before shows Before"
        );
        assert!(editor.preview.magnifier.submitted.is_none());

        // Moving over After outside the parked loupe switches to After.
        editor.preview.magnifier.clear();
        editor.preview.before_magnifier.clear();
        let after_clear = Pos2::new(350., 80.);
        frame(&mut editor, after_clear);
        frame(&mut editor, after_clear);
        assert!(
            editor.preview.magnifier.submitted.is_some(),
            "Track Pointer on After shows After"
        );
        assert!(editor.preview.before_magnifier.submitted.is_none());

        // Turning off clears both lanes.
        editor.toggle_magnifier();
        assert!(editor.preview.magnifier.submitted.is_none());
        assert!(editor.preview.before_magnifier.submitted.is_none());
    }

    /// Split Before/After behaves like one image: a single lens samples Before
    /// on Before's side of the divider and After on After's side, both when
    /// following the pointer and when parked.
    #[test]
    fn split_before_after_samples_whichever_side_is_aimed_at() {
        use crate::app::develop::before_after::{Axis, Compare};
        let ctx = egui::Context::default();
        let mut editor = developing(&ctx);
        editor.core.document.edit.setup_mut().exposure = 2.0;
        editor.view.compare = Compare::Split(Axis::LeftRight);
        editor.toggle_magnifier();

        let frame = |editor: &mut Editor, at: Pos2| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(400.))),
                    events: vec![egui::Event::PointerMoved(at)],
                    ..Default::default()
                },
                |ui| {
                    editor.viewport_ui(ui);
                },
            )
            .textures_delta
            .clear();
        };

        // Follow Pointer on Before (left) side: only Before renders.
        let left = Pos2::new(140., 200.);
        frame(&mut editor, left);
        frame(&mut editor, left);
        assert_eq!(
            editor
                .preview
                .before_magnifier
                .submitted
                .as_ref()
                .expect("Before side")
                .recipe
                .exposure,
            0.0
        );
        assert!(
            editor.preview.magnifier.submitted.is_none(),
            "Split shows one lens, not a mirrored pair"
        );

        // Follow Pointer on After (right) side: only After renders.
        editor.preview.before_magnifier.clear();
        let right = Pos2::new(260., 200.);
        frame(&mut editor, right);
        frame(&mut editor, right);
        assert_eq!(
            editor
                .preview
                .magnifier
                .submitted
                .as_ref()
                .expect("After side")
                .recipe
                .exposure,
            2.0
        );
        assert!(editor.preview.before_magnifier.submitted.is_none());

        // Parked Stay in Place: moving across the divider switches sides.
        editor.preview.magnifier.clear();
        editor.preview.before_magnifier.clear();
        editor.view.magnifier.set_mode(Mode::Parked);
        editor.view.magnifier.park_at([0.3, 0.5]);
        frame(&mut editor, Pos2::new(10., 10.));
        assert!(editor.preview.before_magnifier.submitted.is_some());
        assert!(editor.preview.magnifier.submitted.is_none());

        editor.preview.magnifier.clear();
        editor.preview.before_magnifier.clear();
        editor.view.magnifier.park_at([0.7, 0.5]);
        frame(&mut editor, Pos2::new(10., 10.));
        assert!(editor.preview.magnifier.submitted.is_some());
        assert!(editor.preview.before_magnifier.submitted.is_none());
    }

    /// Reference View magnifies the reference photo when hovered or parked
    /// over it, drops the old lane texture when switching between Reference
    /// and the edit so neither flashes the other's sharp pixels, and still
    /// works when the edit shows the camera thumbnail.
    #[test]
    fn reference_view_magnifies_reference_and_clears_stale_lane_on_switch() {
        use crate::app::develop::before_after::Compare;
        let ctx = egui::Context::default();
        let mut editor = developing(&ctx);
        editor.core.document.edit.setup_mut().exposure = 2.0;

        let ref_image = Arc::new(CameraImage {
            recovered: Default::default(),
            width: 600,
            height: 600,
            pixels: vec![[0.5; 3]; 360_000].into(),
            metadata: Metadata {
                width: 600,
                height: 600,
                wb: [1.; 3],
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        });
        let ref_recipe = Recipe {
            exposure: -1.5,
            ..Default::default()
        };
        editor.show_reference(crate::catalog::PhotoId(42), ref_image.clone(), ref_recipe);
        editor.preview.reference.texture = Some(
            ctx.load_texture(
                "ref-photo",
                egui::ColorImage::filled([200, 200], Color32::DARK_GRAY),
                egui::TextureOptions::LINEAR,
            )
            .into(),
        );
        editor.toggle_magnifier();

        let frame = |editor: &mut Editor, at: Pos2| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800., 400.))),
                    events: vec![egui::Event::PointerMoved(at)],
                    ..Default::default()
                },
                |ui| {
                    editor.reference_and_viewport_ui(ui);
                },
            )
            .textures_delta
            .clear();
        };

        // First lay out the panels, then hover Reference (left half).
        let ref_pt = Pos2::new(200., 220.);
        frame(&mut editor, ref_pt);
        frame(&mut editor, ref_pt);
        let job = editor
            .preview
            .magnifier
            .submitted
            .as_ref()
            .expect("Reference lens submitted");
        assert!(Arc::ptr_eq(&job.image, &ref_image));
        assert_eq!(job.recipe.exposure, -1.5);
        let ref_scale = editor
            .view
            .develop_magnifier
            .scale
            .expect("Reference scale recorded")
            .2;

        // Pretend Reference's sharp render arrived, then move pointer to Edit.
        let task = editor.preview.magnifier.task.id();
        editor.magnifier_rendered(
            crate::app::worker::Pane::Magnifier,
            &ctx,
            crate::app::worker::PreviewSurface::CpuRgb8 {
                image: crate::rendered::Rendered {
                    width: 1,
                    height: 1,
                    pixels: vec![[1.; 3]],
                },
                display_rgb: vec![255; 3],
                navigator: None,
            },
            crate::app::worker::RenderStage::Fit,
            task,
        );
        assert!(editor.preview.magnifier.texture.is_some());

        let edit_pt = Pos2::new(600., 220.);
        frame(&mut editor, edit_pt);
        frame(&mut editor, edit_pt);
        assert!(
            editor.preview.magnifier.texture.is_none(),
            "switching from Reference to Edit drops Reference's sharp texture"
        );
        let job = editor
            .preview
            .magnifier
            .submitted
            .as_ref()
            .expect("Edit lens submitted");
        assert!(!Arc::ptr_eq(&job.image, &ref_image));
        assert_eq!(job.recipe.exposure, 2.0);
        assert_ne!(
            editor.view.develop_magnifier.scale.map(|(_, _, s)| s),
            Some(ref_scale)
        );

        // Parked Stay in Place over Reference shows Reference.
        editor.preview.magnifier.clear();
        editor.view.magnifier.set_mode(Mode::Parked);
        editor.view.magnifier.park_at([0.2, 0.5]);
        frame(&mut editor, Pos2::new(790., 10.));
        let job = editor
            .preview
            .magnifier
            .submitted
            .as_ref()
            .expect("parked on Reference");
        assert!(Arc::ptr_eq(&job.image, &ref_image));

        // Even while the edit shows CameraThumbnail, Reference still magnifies.
        editor.preview.magnifier.clear();
        editor.view.magnifier.set_mode(Mode::Follow);
        editor.view.compare = Compare::CameraThumbnail;
        frame(&mut editor, ref_pt);
        frame(&mut editor, ref_pt);
        let job = editor
            .preview
            .magnifier
            .submitted
            .as_ref()
            .expect("Reference still magnifies beside CameraThumbnail");
        assert!(Arc::ptr_eq(&job.image, &ref_image));
    }

    #[test]
    fn closing_or_clearing_reference_invalidates_pending_reference_magnifier() {
        let ctx = egui::Context::default();
        let make_image = |v: f32| {
            Arc::new(CameraImage {
                recovered: Default::default(),
                width: 800,
                height: 600,
                pixels: vec![[v; 3]; 480_000].into(),
                metadata: Metadata {
                    width: 800,
                    height: 600,
                    wb: [1.; 3],
                    ..Default::default()
                },
                fast: false,
                scale_factor: 1.,
                scale_clipped: 0,
                hdr: Default::default(),
                infrared: Default::default(),
            })
        };
        let mut editor = developing(&ctx);
        editor.core.document.set_image(make_image(0.3));
        let ref_image = make_image(0.6);
        editor.show_reference(crate::catalog::PhotoId(99), ref_image, Recipe::default());
        editor.toggle_magnifier();
        let frame = |e: &mut Editor, pos: Pos2| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800., 440.))),
                    events: vec![egui::Event::PointerMoved(pos)],
                    ..Default::default()
                },
                |ui| e.reference_and_viewport_ui(ui),
            )
            .textures_delta
            .clear();
        };
        let ref_pt = Pos2::new(200., 220.);
        frame(&mut editor, ref_pt);
        frame(&mut editor, ref_pt);
        assert_eq!(
            editor.preview.magnifier.source,
            Some(DevelopPane::Reference)
        );
        let stale_task = editor.preview.magnifier.task.id();

        editor.close_reference_view();
        assert!(editor.preview.magnifier.submitted.is_none());
        assert!(editor.preview.magnifier.source.is_none());
        // Late completion from the closed reference must be ignored.
        editor.magnifier_rendered(
            crate::app::worker::Pane::Magnifier,
            &ctx,
            crate::app::worker::PreviewSurface::CpuRgb8 {
                image: crate::rendered::Rendered {
                    width: 1,
                    height: 1,
                    pixels: vec![[1.; 3]],
                },
                display_rgb: vec![255; 3],
                navigator: None,
            },
            crate::app::worker::RenderStage::Fit,
            stale_task,
        );
        assert!(
            editor.preview.magnifier.texture.is_none(),
            "stale Reference magnifier result must not upload after close"
        );
    }

    #[test]
    fn parked_loupe_stays_over_reference_well_while_new_reference_loads() {
        let ctx = egui::Context::default();
        let make_image = |v: f32| {
            Arc::new(CameraImage {
                recovered: Default::default(),
                width: 800,
                height: 600,
                pixels: vec![[v; 3]; 480_000].into(),
                metadata: Metadata {
                    width: 800,
                    height: 600,
                    wb: [1.; 3],
                    ..Default::default()
                },
                fast: false,
                scale_factor: 1.,
                scale_clipped: 0,
                hdr: Default::default(),
                infrared: Default::default(),
            })
        };
        let mut editor = developing(&ctx);
        editor.core.document.set_image(make_image(0.3));
        editor.show_reference(
            crate::catalog::PhotoId(99),
            make_image(0.6),
            Recipe::default(),
        );
        editor.view.magnifier.set_mode(Mode::Parked);
        editor.view.magnifier.park_at([0.2, 0.5]);
        editor.toggle_magnifier();
        let frame = |e: &mut Editor| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800., 440.))),
                    ..Default::default()
                },
                |ui| e.reference_and_viewport_ui(ui),
            )
            .textures_delta
            .clear();
        };
        frame(&mut editor);
        frame(&mut editor);
        let before_x = editor
            .view
            .develop_magnifier
            .loupe
            .expect("parked loupe over Reference")
            .center()
            .x;
        assert!(
            before_x < 400.,
            "loupe starts in Reference half: {before_x}"
        );

        // Reference photo is cleared/reloading while Reference View stays open.
        editor.clear_reference();
        frame(&mut editor);
        let during_x = editor
            .view
            .develop_magnifier
            .loupe
            .expect("parked loupe stays drawn in Reference well")
            .center()
            .x;
        assert!(
            (during_x - before_x).abs() < 1.,
            "loupe jumped from {before_x} to {during_x} while Reference unloaded"
        );
        assert!(
            editor.preview.magnifier.submitted.is_none(),
            "loupe parked in empty/loading Reference well must not magnify Active"
        );
    }

    #[test]
    fn track_pointer_ignores_reference_letterbox_margin() {
        let ctx = egui::Context::default();
        let make_image = |w: u32, h: u32, v: f32| {
            Arc::new(CameraImage {
                recovered: Default::default(),
                width: w,
                height: h,
                pixels: vec![[v; 3]; (w * h) as usize].into(),
                metadata: Metadata {
                    width: w,
                    height: h,
                    wb: [1.; 3],
                    ..Default::default()
                },
                fast: false,
                scale_factor: 1.,
                scale_clipped: 0,
                hdr: Default::default(),
                infrared: Default::default(),
            })
        };
        let mut editor = developing(&ctx);
        editor.core.document.set_image(make_image(800, 600, 0.3));
        // Wide banner in Reference leaves tall letterbox margins above and below.
        editor.show_reference(
            crate::catalog::PhotoId(7),
            make_image(800, 100, 0.6),
            Recipe::default(),
        );
        editor.view.magnifier.set_mode(Mode::Track);
        editor.toggle_magnifier();
        let frame = |e: &mut Editor, pos: Pos2| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800., 440.))),
                    events: vec![egui::Event::PointerMoved(pos)],
                    ..Default::default()
                },
                |ui| e.reference_and_viewport_ui(ui),
            )
            .textures_delta
            .clear();
        };
        // Hover Active first.
        frame(&mut editor, Pos2::new(600., 220.));
        frame(&mut editor, Pos2::new(600., 220.));
        assert_eq!(editor.view.develop_magnifier.parked, DevelopPane::After);

        // Move into the top letterbox margin of the Reference pane (inside clip, outside photo).
        let drawn = editor.reference.drawn.as_ref().expect("reference drawn");
        let margin = Pos2::new(
            drawn.shown.clip.center().x,
            (drawn.shown.clip.top() + drawn.shown.photo.top()) * 0.5,
        );
        assert!(drawn.shown.clip.contains(margin));
        assert!(!drawn.shown.photo.contains(margin));
        frame(&mut editor, margin);
        assert_eq!(
            editor.view.develop_magnifier.parked,
            DevelopPane::After,
            "hovering Reference's letterbox margin must not switch tracked pane"
        );
    }

    #[test]
    fn following_lens_does_not_swallow_scroll_pan_while_half_size_raw_refines() {
        let ctx = egui::Context::default();
        let mut editor = developing(&ctx);
        editor.core.document.set_image(Arc::new(CameraImage {
            recovered: Default::default(),
            width: 800,
            height: 600,
            pixels: vec![[0.3; 3]; 480_000].into(),
            metadata: Metadata {
                width: 800,
                height: 600,
                wb: [1.; 3],
                ..Default::default()
            },
            fast: true,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        }));
        assert!(editor.core.document.largest().is_none());
        editor.view.zoom.set(2.);
        editor.view.zoom_key = (true, 2.);
        editor.view.zoom.pan = [0.5, 0.5];
        editor.view.magnifier.set_mode(Mode::Follow);
        editor.toggle_magnifier();
        let center = Pos2::new(400., 300.);
        let mut frame = |events: Vec<egui::Event>| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800., 600.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    editor.viewport_ui(ui);
                },
            )
            .textures_delta
            .clear();
        };
        frame(vec![egui::Event::PointerMoved(center)]);
        frame(vec![
            egui::Event::PointerMoved(center),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: Vec2::new(0., -40.),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        assert!(
            (editor.view.zoom.pan[1] - 0.5).abs() > 1e-4,
            "vertical scroll pan must not be suppressed when following lens has no largest() image"
        );
    }

    #[test]
    fn parked_loupe_stays_over_active_when_switching_to_camera_thumbnail() {
        use crate::app::develop::before_after::Compare;
        let ctx = egui::Context::default();
        let make_image = |v: f32| {
            Arc::new(CameraImage {
                recovered: Default::default(),
                width: 800,
                height: 600,
                pixels: vec![[v; 3]; 480_000].into(),
                metadata: Metadata {
                    width: 800,
                    height: 600,
                    wb: [1.; 3],
                    ..Default::default()
                },
                fast: false,
                scale_factor: 1.,
                scale_clipped: 0,
                hdr: Default::default(),
                infrared: Default::default(),
            })
        };
        let mut editor = developing(&ctx);
        editor.core.document.set_image(make_image(0.3));
        let ref_image = make_image(0.7);
        editor.show_reference(
            crate::catalog::PhotoId(7),
            ref_image.clone(),
            Recipe::default(),
        );
        editor.view.magnifier.set_mode(Mode::Parked);
        editor.view.magnifier.park_at([0.75, 0.5]);
        editor.toggle_magnifier();
        let frame = |e: &mut Editor, pos: Pos2| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800., 440.))),
                    events: vec![egui::Event::PointerMoved(pos)],
                    ..Default::default()
                },
                |ui| e.reference_and_viewport_ui(ui),
            )
            .textures_delta
            .clear();
        };
        let away = Pos2::new(790., 10.);
        frame(&mut editor, away);
        let before_x = editor
            .view
            .develop_magnifier
            .loupe
            .expect("parked loupe over Active")
            .center()
            .x;
        assert!(before_x > 400., "loupe starts in Active half: {before_x}");

        // Switch Active to CameraThumbnail: loupe stays over Active with empty
        // glass instead of jumping into Reference's panel.
        editor.preview.magnifier.clear();
        editor.view.compare = Compare::CameraThumbnail;
        frame(&mut editor, away);
        let during_x = editor
            .view
            .develop_magnifier
            .loupe
            .expect("parked loupe stays over Active")
            .center()
            .x;
        assert!(
            (during_x - before_x).abs() < 1.,
            "loupe jumped from {before_x} to {during_x} on CameraThumbnail"
        );
        assert!(
            editor.preview.magnifier.submitted.is_none(),
            "loupe parked over CameraThumbnail must show empty glass, not Reference"
        );
        assert_eq!(editor.view.develop_magnifier.scale, None);

        // Moving the parked loupe onto Reference still magnifies Reference.
        editor.view.magnifier.park_at([0.2, 0.5]);
        frame(&mut editor, away);
        let job = editor
            .preview
            .magnifier
            .submitted
            .as_ref()
            .expect("Reference magnifies when loupe is parked over Reference");
        assert!(Arc::ptr_eq(&job.image, &ref_image));

        // Track Pointer mode: tracking Active stays empty over Active on
        // CameraThumbnail, while hovering Reference magnifies Reference.
        editor.preview.magnifier.clear();
        editor.view.magnifier.set_mode(Mode::Track);
        editor.view.magnifier.park_at([0.75, 0.5]);
        editor.view.develop_magnifier.parked = DevelopPane::After;
        frame(&mut editor, away);
        let track_x = editor
            .view
            .develop_magnifier
            .loupe
            .expect("Track loupe stays over Active")
            .center()
            .x;
        assert!(
            track_x > 400.,
            "Track loupe stays in Active half: {track_x}"
        );
        assert!(
            editor.preview.magnifier.submitted.is_none(),
            "Track loupe tracking CameraThumbnail must not magnify Reference"
        );
        let ref_pt = editor
            .reference
            .drawn
            .as_ref()
            .expect("reference drawn")
            .shown
            .photo
            .center();
        frame(&mut editor, ref_pt);
        frame(&mut editor, ref_pt);
        let job = editor
            .preview
            .magnifier
            .submitted
            .as_ref()
            .expect("hovering Reference switches Track loupe to Reference");
        assert!(Arc::ptr_eq(&job.image, &ref_image));
    }

    #[test]
    fn track_pointer_keeps_reference_when_crossing_loading_active_placeholder() {
        let ctx = egui::Context::default();
        let make_image = |v: f32| {
            Arc::new(CameraImage {
                recovered: Default::default(),
                width: 800,
                height: 600,
                pixels: vec![[v; 3]; 480_000].into(),
                metadata: Metadata {
                    width: 800,
                    height: 600,
                    wb: [1.; 3],
                    ..Default::default()
                },
                fast: false,
                scale_factor: 1.,
                scale_clipped: 0,
                hdr: Default::default(),
                infrared: Default::default(),
            })
        };
        let mut editor = developing(&ctx);
        let ref_image = make_image(0.7);
        editor.show_reference(
            crate::catalog::PhotoId(7),
            ref_image.clone(),
            Recipe::default(),
        );
        // Active is loading (no texture/region shown -> placeholder path).
        editor.preview.texture = None;
        editor.preview.region = None;
        editor.view.magnifier.set_mode(Mode::Track);
        editor.view.magnifier.park_at([0.75, 0.5]);
        editor.toggle_magnifier();
        let frame = |e: &mut Editor, pos: Pos2| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800., 440.))),
                    events: vec![egui::Event::PointerMoved(pos)],
                    ..Default::default()
                },
                |ui| e.reference_and_viewport_ui(ui),
            )
            .textures_delta
            .clear();
        };
        // First frame draws Reference so we know its photo center.
        frame(&mut editor, Pos2::new(790., 10.));
        let ref_pt = editor
            .reference
            .drawn
            .as_ref()
            .expect("reference drawn")
            .shown
            .photo
            .center();
        frame(&mut editor, ref_pt);
        frame(&mut editor, ref_pt);
        assert_eq!(editor.view.develop_magnifier.parked, DevelopPane::Reference);

        // Move pointer across Active's placeholder (no photo pixels).
        editor.preview.magnifier.clear();
        frame(&mut editor, Pos2::new(600., 220.));
        assert_eq!(
            editor.view.develop_magnifier.parked,
            DevelopPane::Reference,
            "crossing loading Active placeholder must not switch tracked pane off Reference"
        );
        let job = editor
            .preview
            .magnifier
            .submitted
            .as_ref()
            .expect("loupe keeps magnifying Reference");
        assert!(Arc::ptr_eq(&job.image, &ref_image));
    }

    #[test]
    fn paired_before_after_lens_suppresses_mirror_when_lens_distortion_clamps_differently() {
        use crate::app::develop::before_after::{Axis, Compare};
        let ctx = egui::Context::default();
        let mut editor = developing(&ctx);
        editor.core.document.set_image(Arc::new(CameraImage {
            recovered: Default::default(),
            width: 800,
            height: 800,
            pixels: vec![[0.4; 3]; 800 * 800].into(),
            metadata: Metadata {
                width: 800,
                height: 800,
                wb: [1.; 3],
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        }));
        editor.view.compare = Compare::SideBySide(Axis::LeftRight);
        editor.preview.before.texture = editor.preview.texture.clone();
        editor.view.magnifier.set_mode(Mode::Follow);
        editor.toggle_magnifier();
        let frame = |e: &mut Editor, pos: Pos2| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800., 400.))),
                    events: vec![egui::Event::PointerMoved(pos)],
                    ..Default::default()
                },
                |ui| {
                    e.viewport_ui(ui);
                },
            )
            .textures_delta
            .clear();
        };
        // Set Manual Distortion -100 on After only with Constrain Crop off.
        editor.core.document.edit.setup_mut().constrain_crop = false;
        editor.core.document.edit.setup_mut().lens_manual_distortion = -100.;
        frame(&mut editor, Pos2::new(600., 200.));
        let after_rect = editor.view.shown_rect.expect("after shown");
        let near_left = Pos2::new(
            after_rect.left() + after_rect.width() * 0.01,
            after_rect.center().y,
        );
        editor.preview.magnifier.clear();
        editor.preview.before_magnifier.clear();
        frame(&mut editor, near_left);
        frame(&mut editor, near_left);
        assert!(
            editor.preview.magnifier.submitted.is_some(),
            "After lens draws near its left edge"
        );
        assert!(
            editor.preview.before_magnifier.submitted.is_none(),
            "Before mirror must be suppressed when lens distortion makes clamped centres diverge"
        );

        // With equal mappings (no distortion difference), both clamp to the
        // same point and both lenses still show.
        editor.core.document.edit.setup_mut().lens_manual_distortion = 0.;
        editor.preview.magnifier.clear();
        editor.preview.before_magnifier.clear();
        frame(&mut editor, near_left);
        frame(&mut editor, near_left);
        assert!(
            editor.preview.magnifier.submitted.is_some(),
            "After lens draws at left edge with equal mappings"
        );
        assert!(
            editor.preview.before_magnifier.submitted.is_some(),
            "Before mirror stays visible when equal mappings clamp to the same point"
        );
    }

    #[test]
    fn parked_loupe_waits_over_active_while_half_size_raw_refines_beside_reference() {
        let ctx = egui::Context::default();
        let make_image = |v: f32, fast: bool| {
            Arc::new(CameraImage {
                recovered: Default::default(),
                width: 800,
                height: 600,
                pixels: vec![[v; 3]; 480_000].into(),
                metadata: Metadata {
                    width: 800,
                    height: 600,
                    wb: [1.; 3],
                    ..Default::default()
                },
                fast,
                scale_factor: 1.,
                scale_clipped: 0,
                hdr: Default::default(),
                infrared: Default::default(),
            })
        };
        let mut editor = developing(&ctx);
        // Active is a half-size RAW draft still refining its full decode.
        editor.core.document.set_image(make_image(0.3, true));
        editor.preview.refining_full = true;
        assert!(editor.core.document.largest().is_none());
        editor.show_reference(
            crate::catalog::PhotoId(7),
            make_image(0.7, false),
            Recipe::default(),
        );
        editor.view.magnifier.set_mode(Mode::Parked);
        editor.view.magnifier.park_at([0.75, 0.5]);
        editor.toggle_magnifier();
        let frame = |e: &mut Editor, pos: Pos2| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800., 440.))),
                    events: vec![egui::Event::PointerMoved(pos)],
                    ..Default::default()
                },
                |ui| e.reference_and_viewport_ui(ui),
            )
            .textures_delta
            .clear();
        };
        let away = Pos2::new(790., 10.);
        frame(&mut editor, away);
        assert!(
            editor.preview.magnifier.submitted.is_none(),
            "Stay in Place parked over refining Active must wait instead of magnifying Reference"
        );
        let loupe_x = editor
            .view
            .develop_magnifier
            .loupe
            .expect("waiting loupe drawn over Active")
            .center()
            .x;
        assert!(loupe_x > 400., "loupe stays in Active half: {loupe_x}");

        // Track Pointer tracking Active also waits rather than jumping to Reference.
        editor.view.magnifier.set_mode(Mode::Track);
        editor.view.develop_magnifier.parked = DevelopPane::After;
        frame(&mut editor, away);
        assert!(
            editor.preview.magnifier.submitted.is_none(),
            "Track Pointer on refining Active must wait instead of magnifying Reference"
        );
    }

    /// Beside a loaded Reference, the parked loupe over Active, which shows
    /// the camera's JPEG while its RAW decodes, shows that JPEG enlarged as
    /// it does without Reference, whether it stays in place over Active or
    /// tracks the pointer onto it.
    #[test]
    fn parked_loupe_over_active_enlarges_its_camera_jpeg_beside_reference() -> anyhow::Result<()> {
        let (_directory, mut editor, ids) = crate::app::testing::editor_with_catalog(&["a.ARW"])?;
        let ctx = editor.context.clone();
        editor.core.module = crate::app::Module::Develop;
        editor.core.document.catalog_photo = Some(ids[0]);
        let (load, _) = editor.core.document.start_load();
        editor.core.document.metadata = Some(Metadata {
            width: 6000,
            height: 4000,
            wb: [1.; 3],
            ..Default::default()
        });
        editor
            .core
            .tx
            .send(crate::app::worker::Event::Embedded {
                id: load,
                image: image::RgbImage::new(150, 100),
            })
            .unwrap();
        editor.events(&ctx);
        assert!(editor.core.document.largest().is_none(), "still decoding");
        editor.show_reference(
            crate::catalog::PhotoId(7),
            Arc::new(CameraImage {
                recovered: Default::default(),
                width: 800,
                height: 600,
                pixels: vec![[0.7; 3]; 480_000].into(),
                metadata: Metadata {
                    width: 800,
                    height: 600,
                    wb: [1.; 3],
                    ..Default::default()
                },
                fast: false,
                scale_factor: 1.,
                scale_clipped: 0,
                hdr: Default::default(),
                infrared: Default::default(),
            }),
            Recipe::default(),
        );
        editor.view.magnifier.note_size([6000, 4000]);
        editor.view.magnifier.set_mode(Mode::Parked);
        editor.view.magnifier.park_at([0.75, 0.5]);
        editor.toggle_magnifier();
        let jpeg = editor.preview.texture.as_ref().expect("the JPEG").id();
        // Whether the JPEG shows cut to the round glass: more than a
        // rectangle's four corners. Over two frames, as the loupe reads its
        // place from the frame before.
        let in_glass = |e: &mut Editor, pos: Pos2| {
            let mut shown = false;
            for _ in 0..2 {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800., 440.))),
                        events: vec![egui::Event::PointerMoved(pos)],
                        ..Default::default()
                    },
                    |ui| e.reference_and_viewport_ui(ui),
                );
                output.textures_delta.clear();
                shown = output.shapes.iter().any(|s| {
                    matches!(&s.shape, egui::Shape::Mesh(mesh)
                        if mesh.texture_id == jpeg && mesh.vertices.len() > 4)
                });
            }
            shown
        };
        let away = Pos2::new(790., 10.);
        assert!(in_glass(&mut editor, away), "Stay in Place over Active");
        editor.view.magnifier.set_mode(Mode::Track);
        editor.view.develop_magnifier.parked = DevelopPane::After;
        assert!(in_glass(&mut editor, away), "Track Pointer on Active");
        // Tracking Reference, the pointer moved onto Active's JPEG, clear
        // of the loupe, switches it to Active.
        editor.view.develop_magnifier.parked = DevelopPane::Reference;
        let on_jpeg = Pos2::new(440., 140.);
        assert!(
            in_glass(&mut editor, on_jpeg),
            "Track Pointer from Reference onto Active's JPEG"
        );
        assert!(editor.view.develop_magnifier.parked == DevelopPane::After);
        Ok(())
    }

    #[test]
    fn follow_pointer_magnifier_view_reflects_live_zoom_and_clears_on_document_change() {
        let ctx = egui::Context::default();
        let mut editor = developing(&ctx);
        editor.core.document.set_image(Arc::new(CameraImage {
            recovered: Default::default(),
            width: 800,
            height: 600,
            pixels: vec![[0.3; 3]; 480_000].into(),
            metadata: Metadata {
                width: 800,
                height: 600,
                wb: [1.; 3],
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        }));
        editor.view.magnifier.set_mode(Mode::Follow);
        editor.toggle_magnifier();
        let frame = |e: &mut Editor, pos: Pos2| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800., 600.))),
                    events: vec![egui::Event::PointerMoved(pos)],
                    ..Default::default()
                },
                |ui| {
                    e.viewport_ui(ui);
                },
            )
            .textures_delta
            .clear();
        };
        // Hover the photo at Fit.
        let center = Pos2::new(400., 300.);
        frame(&mut editor, center);
        frame(&mut editor, center);
        assert!(editor.magnifier_view() <= 1.0);

        // Move pointer off the photo (e.g. onto the toolbar) and zoom to 200%.
        editor.view.zoom.set(2.0);
        editor.view.zoom_key = (true, 2.0);
        frame(&mut editor, Pos2::new(5., 5.));
        assert!(
            (editor.magnifier_view() - 2.0).abs() < 1e-4,
            "magnifier_view must reflect live 200% zoom, got {}",
            editor.magnifier_view()
        );
        assert!(
            editor.toolbar_magnifier_level() > 2.0,
            "toolbar magnifier level must adapt above 200% zoom, got {}",
            editor.toolbar_magnifier_level()
        );

        // clear_document drops any cached non-After scale so an uncataloged
        // replacement file never inherits the previous document's scale.
        editor.view.develop_magnifier.scale = Some((DevelopPane::Before, None, 0.25));
        editor.view.clear_document();
        assert_eq!(editor.view.develop_magnifier.scale, None);
    }

    #[test]
    fn split_parked_magnifier_tracks_before_beyond_after_crop_and_reports_before_scale() {
        use crate::app::develop::before_after::{Axis, Compare};
        let ctx = egui::Context::default();
        let image = Arc::new(CameraImage {
            recovered: Default::default(),
            width: 800,
            height: 600,
            pixels: vec![[0.4; 3]; 480_000].into(),
            metadata: Metadata {
                width: 800,
                height: 600,
                wb: [1.; 3],
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        });
        let mut editor = developing(&ctx);
        editor.core.document.set_image(image);
        // Apply an After-only constrained transform so After's rendered size
        // differs from Before's and Before extends beyond After at 100%.
        {
            let r = editor.core.document.edit.setup_mut();
            r.exposure = 1.25;
            r.transform.vertical = 0.6;
            r.constrain_crop = true;
        }
        editor.view.compare = Compare::Split(Axis::LeftRight);
        editor.view.magnifier.set_mode(Mode::Track);
        editor.toggle_magnifier();
        let mut now = 0.0;
        let mut frame = |e: &mut Editor, pos: Pos2| {
            now += 1.0;
            ctx.run_ui(
                egui::RawInput {
                    time: Some(now),
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800., 500.))),
                    events: vec![egui::Event::PointerMoved(pos)],
                    ..Default::default()
                },
                |ui| {
                    e.viewport_ui(ui);
                },
            )
            .textures_delta
            .clear();
        };
        // At Fit, hovering Before (left half) updates the toolbar scale to Before's
        // scale, which differs from After's Fit scale.
        frame(&mut editor, Pos2::new(200., 250.));
        frame(&mut editor, Pos2::new(200., 250.));
        let before_scale = editor.magnifier_view();
        let after_fit = editor.fit_level().expect("after fit scale");
        assert!(
            (before_scale - after_fit).abs() > 1e-3,
            "Before scale {before_scale} should differ from After Fit scale {after_fit}"
        );
        assert_eq!(editor.view.develop_magnifier.parked, DevelopPane::Before);
        assert!(editor.preview.before_magnifier.submitted.is_some());

        // At 100% zoom, Before (800x600) extends wider/taller than constrained After;
        // hovering Before pixels outside After's rect still updates Before's aim.
        editor.view.zoom.on = true;
        editor.view.zoom.level = 1.0;
        // First aim near centre of Before, then near the left edge of Before (outside After's rect).
        frame(&mut editor, Pos2::new(350., 250.));
        frame(&mut editor, Pos2::new(350., 250.));
        let centre_region = editor
            .preview
            .before_magnifier
            .submitted
            .as_ref()
            .expect("before submitted")
            .region;
        frame(&mut editor, Pos2::new(50., 250.));
        frame(&mut editor, Pos2::new(50., 250.));
        let edge_region = editor
            .preview
            .before_magnifier
            .submitted
            .as_ref()
            .expect("before submitted at edge")
            .region;
        assert!(
            edge_region[0] < centre_region[0],
            "expected Before region to move left ({edge_region:?} vs {centre_region:?})"
        );
    }

    #[test]
    fn reference_half_decode_waits_and_bypassed_transform_keeps_native_scale() {
        let ctx = egui::Context::default();
        let make_image = |w: u32, h: u32| {
            Arc::new(CameraImage {
                recovered: Default::default(),
                width: w,
                height: h,
                pixels: vec![[0.5; 3]; (w * h) as usize].into(),
                metadata: Metadata {
                    width: w,
                    height: h,
                    wb: [1.; 3],
                    ..Default::default()
                },
                fast: false,
                scale_factor: 1.,
                scale_clipped: 0,
                hdr: Default::default(),
                infrared: Default::default(),
            })
        };
        let mut editor = developing(&ctx);
        editor.core.document.set_image(make_image(800, 600));
        // A Reference with a constrained Transform whose Transform panel is
        // switched off: layout and magnifier must both use the bypassed recipe
        // so 100% zoom reports ~1.0 scale.
        let mut recipe = Recipe::default();
        recipe.transform.vertical = 0.6;
        recipe.constrain_crop = true;
        recipe.panels.set(
            crate::model::panels::Panel::Transform,
            crate::model::panels::PanelState::Off,
        );
        editor.show_reference(crate::catalog::PhotoId(55), make_image(800, 600), recipe);
        editor.reference.zoom.on = true;
        editor.reference.zoom.level = 1.0;
        editor.toggle_magnifier();
        let frame = |e: &mut Editor, pos: Pos2| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800., 440.))),
                    events: vec![egui::Event::PointerMoved(pos)],
                    ..Default::default()
                },
                |ui| e.reference_and_viewport_ui(ui),
            )
            .textures_delta
            .clear();
        };
        let ref_pt = Pos2::new(200., 220.);
        frame(&mut editor, ref_pt);
        frame(&mut editor, ref_pt);
        let scale = editor.magnifier_view();
        assert!(
            (scale - 1.0).abs() < 0.05,
            "100% Reference with bypassed Transform should have ~1.0 scale, got {scale}"
        );
        // Moving pointer off the photo toward the toolbar retains Reference's
        // scale in Follow Pointer mode, and closing Reference clears it.
        frame(&mut editor, Pos2::new(400., 5.));
        assert_eq!(editor.magnifier_view(), scale);
        editor.close_reference_view();
        assert!(editor.view.develop_magnifier.scale.is_none());

        // Live Reference showing a half-size decode (`fast: true`) must NOT be
        // magnified as native detail.
        let mut half = (*make_image(400, 300)).clone();
        half.fast = true;
        editor.core.document.catalog_photo = Some(crate::catalog::PhotoId(88));
        editor.core.document.set_image(Arc::new(half));
        editor.reference.photo = Some(crate::catalog::PhotoId(88));
        editor.open_reference_view();
        editor.preview.magnifier.clear();
        frame(&mut editor, ref_pt);
        frame(&mut editor, ref_pt);
        assert!(
            editor.reference_pane_info(1.0).is_none(),
            "half-size live Reference must wait for full decode before magnifying"
        );
    }

    /// UI shots of the magnifier in Before/After (Side by Side, Split) and
    /// Reference View (Follow Pointer and parked over Reference).
    #[test]
    fn shots_magnifier_before_after_and_reference() {
        use crate::app::develop::before_after::{Axis, Compare};

        let checkerboard = |ctx: &egui::Context, name: &str, bright: Color32, dark: Color32| {
            let mut pixels = Vec::with_capacity(200 * 200);
            for y in 0..200 {
                for x in 0..200 {
                    let c = if ((x / 16) + (y / 16)) % 2 == 0 {
                        bright
                    } else {
                        dark
                    };
                    pixels.push(c);
                }
            }
            ctx.load_texture(
                name,
                egui::ColorImage {
                    size: [200, 200],
                    source_size: Vec2::new(200., 200.),
                    pixels,
                },
                egui::TextureOptions::LINEAR,
            )
        };

        let make_image = |v: f32| {
            Arc::new(CameraImage {
                recovered: Default::default(),
                width: 800,
                height: 800,
                pixels: vec![[v; 3]; 640_000].into(),
                metadata: Metadata {
                    width: 800,
                    height: 800,
                    wb: [1.; 3],
                    ..Default::default()
                },
                fast: false,
                scale_factor: 1.,
                scale_clipped: 0,
                hdr: Default::default(),
                infrared: Default::default(),
            })
        };

        // 1. Before/After Side by Side: paired mirrored lenses.
        crate::app::ui::shots::shot_hovering(
            "magnifier_before_after_side_by_side",
            Vec2::new(840., 440.),
            Some(Pos2::new(620., 260.)),
            |e, ctx| {
                e.core.module = crate::app::Module::Develop;
                e.core.document.set_image(make_image(0.3));
                e.core.document.edit.setup_mut().exposure = 1.5;
                e.view.compare = Compare::SideBySide(Axis::LeftRight);
                e.preview.texture = Some(
                    checkerboard(
                        ctx,
                        "after-shot",
                        Color32::from_rgb(215, 195, 165),
                        Color32::from_rgb(130, 110, 88),
                    )
                    .into(),
                );
                e.preview.before.texture = Some(
                    checkerboard(
                        ctx,
                        "before-shot",
                        Color32::from_rgb(155, 165, 180),
                        Color32::from_rgb(80, 90, 105),
                    )
                    .into(),
                );
                e.toggle_magnifier();
            },
            |e, ctx| {
                egui::Area::new(egui::Id::new("shot-side-by-side"))
                    .fixed_pos(Pos2::ZERO)
                    .show(ctx, |ui| {
                        ui.set_min_size(Vec2::new(840., 440.));
                        ui.set_max_size(Vec2::new(840., 440.));
                        e.viewport_ui(ui);
                    });
            },
        );

        // 2. Before/After Split: single lens on Before's side.
        crate::app::ui::shots::shot_hovering(
            "magnifier_before_after_split",
            Vec2::new(640., 440.),
            Some(Pos2::new(240., 260.)),
            |e, ctx| {
                e.core.module = crate::app::Module::Develop;
                e.core.document.set_image(make_image(0.3));
                e.core.document.edit.setup_mut().exposure = 1.5;
                e.view.compare = Compare::Split(Axis::LeftRight);
                e.preview.texture = Some(
                    checkerboard(
                        ctx,
                        "split-after-shot",
                        Color32::from_rgb(215, 195, 165),
                        Color32::from_rgb(130, 110, 88),
                    )
                    .into(),
                );
                e.preview.before.texture = Some(
                    checkerboard(
                        ctx,
                        "split-before-shot",
                        Color32::from_rgb(155, 165, 180),
                        Color32::from_rgb(80, 90, 105),
                    )
                    .into(),
                );
                e.toggle_magnifier();
            },
            |e, ctx| {
                egui::Area::new(egui::Id::new("shot-split"))
                    .fixed_pos(Pos2::ZERO)
                    .show(ctx, |ui| {
                        ui.set_min_size(Vec2::new(640., 440.));
                        ui.set_max_size(Vec2::new(640., 440.));
                        e.viewport_ui(ui);
                    });
            },
        );

        // 3. Reference View: Follow Pointer over Reference, and parked over Reference.
        for (name, mode, pointer) in [
            (
                "magnifier_reference_follow",
                Mode::Follow,
                Some(Pos2::new(210., 250.)),
            ),
            ("magnifier_reference_parked", Mode::Parked, None),
        ] {
            crate::app::ui::shots::shot_hovering(
                name,
                Vec2::new(840., 440.),
                pointer,
                |e, ctx| {
                    e.core.module = crate::app::Module::Develop;
                    e.core.document.set_image(make_image(0.3));
                    e.show_reference(
                        crate::catalog::PhotoId(42),
                        make_image(0.5),
                        Recipe::default(),
                    );
                    e.preview.texture = Some(
                        checkerboard(
                            ctx,
                            "ref-edit-shot",
                            Color32::from_rgb(215, 195, 165),
                            Color32::from_rgb(130, 110, 88),
                        )
                        .into(),
                    );
                    e.preview.reference.texture = Some(
                        checkerboard(
                            ctx,
                            "ref-side-shot",
                            Color32::from_rgb(140, 185, 160),
                            Color32::from_rgb(70, 110, 90),
                        )
                        .into(),
                    );
                    e.view.magnifier.set_mode(mode);
                    e.view.magnifier.park_at([0.24, 0.55]);
                    e.toggle_magnifier();
                },
                |e, ctx| {
                    egui::Area::new(egui::Id::new(name))
                        .fixed_pos(Pos2::ZERO)
                        .show(ctx, |ui| {
                            ui.set_min_size(Vec2::new(840., 440.));
                            ui.set_max_size(Vec2::new(840., 440.));
                            e.reference_and_viewport_ui(ui);
                        });
                },
            );
        }
    }

    #[test]
    fn follow_pointer_fit_scale_updates_on_resize_for_reference_and_before() {
        use crate::app::develop::before_after::{Axis, Compare};
        let ctx = egui::Context::default();
        let make_image = |w: u32, h: u32| {
            Arc::new(CameraImage {
                recovered: Default::default(),
                width: w,
                height: h,
                pixels: vec![[0.4; 3]; (w * h) as usize].into(),
                metadata: Metadata {
                    width: w,
                    height: h,
                    wb: [1.; 3],
                    ..Default::default()
                },
                fast: false,
                scale_factor: 1.,
                scale_clipped: 0,
                hdr: Default::default(),
                infrared: Default::default(),
            })
        };

        // Reference at Fit: hover Reference, move off to toolbar, resize window.
        let mut editor = developing(&ctx);
        editor.core.document.set_image(make_image(2000, 1500));
        editor.show_reference(
            crate::catalog::PhotoId(77),
            make_image(2000, 1500),
            Recipe::default(),
        );
        editor.view.magnifier.set_mode(Mode::Follow);
        editor.toggle_magnifier();
        let frame_ref = |e: &mut Editor, size: Vec2, pos: Pos2| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                    events: vec![egui::Event::PointerMoved(pos)],
                    ..Default::default()
                },
                |ui| e.reference_and_viewport_ui(ui),
            )
            .textures_delta
            .clear();
        };
        let small = Vec2::new(800., 440.);
        let large = Vec2::new(1600., 880.);
        frame_ref(&mut editor, small, Pos2::new(200., 220.));
        frame_ref(&mut editor, small, Pos2::new(200., 220.));
        let small_ref_scale = editor.magnifier_view();
        assert!(
            small_ref_scale > 0. && small_ref_scale < 0.3,
            "expected small Fit scale for Reference, got {small_ref_scale}"
        );
        // Move pointer off the photo and double the window size.
        frame_ref(&mut editor, large, Pos2::new(400., 5.));
        let large_ref_scale = editor.magnifier_view();
        assert!(
            large_ref_scale > small_ref_scale * 1.8,
            "Reference Fit scale must update on resize while pointer is on toolbar: before={small_ref_scale}, after={large_ref_scale}"
        );
        // Choosing 8× in the toolbar after resize must still display 8× when
        // returning to Reference at the new Fit scale.
        editor
            .view
            .magnifier
            .choose(LEVELS.len() - 1, large_ref_scale);
        frame_ref(&mut editor, large, Pos2::new(400., 440.));
        frame_ref(&mut editor, large, Pos2::new(400., 440.));
        assert_eq!(
            editor.toolbar_magnifier_level(),
            8.,
            "8× chosen after resize must not adapt down on returning to Reference"
        );

        // Before in SideBySide at Fit: hover Before, move off to toolbar, resize window.
        let mut editor = developing(&ctx);
        editor.core.document.set_image(make_image(2000, 1500));
        {
            let r = editor.core.document.edit.setup_mut();
            r.transform.vertical = 0.6;
            r.constrain_crop = true;
        }
        editor.view.compare = Compare::SideBySide(Axis::LeftRight);
        editor.view.magnifier.set_mode(Mode::Follow);
        editor.toggle_magnifier();
        let frame_ba = |e: &mut Editor, size: Vec2, pos: Pos2| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                    events: vec![egui::Event::PointerMoved(pos)],
                    ..Default::default()
                },
                |ui| {
                    e.viewport_ui(ui);
                },
            )
            .textures_delta
            .clear();
        };
        frame_ba(&mut editor, small, Pos2::new(200., 220.));
        frame_ba(&mut editor, small, Pos2::new(200., 220.));
        let small_before_scale = editor.magnifier_view();
        assert!(
            small_before_scale > 0. && small_before_scale < 0.3,
            "expected small Fit scale for Before, got {small_before_scale}"
        );
        frame_ba(&mut editor, large, Pos2::new(800., 5.));
        let large_before_scale = editor.magnifier_view();
        assert!(
            large_before_scale > small_before_scale * 1.8,
            "Before Fit scale must update on resize while pointer is on toolbar: before={small_before_scale}, after={large_before_scale}"
        );
    }

    /// An editor in Develop with a 400 × 300 photo of a catalog open, the
    /// magnifier following the pointer, and the filmstrip's thumbnail of it
    /// the edit's, `thumb` pixels in size.
    fn developing_from_the_strip(
        ctx: &egui::Context,
        dir: &std::path::Path,
        thumb: [u32; 2],
    ) -> (Editor, crate::catalog::PhotoId) {
        let folder = dir.join("photos");
        std::fs::create_dir(&folder).expect("mkdir");
        image::RgbImage::from_fn(200, 150, |_, _| image::Rgb([120, 120, 120]))
            .save(folder.join("open.jpg"))
            .expect("save open");
        let cat_path = dir.join("library.rawmakase");
        crate::catalog::Catalog::create(&cat_path)
            .expect("create catalog")
            .add_folder(&folder)
            .expect("add folder");
        let mut library =
            crate::app::library::Library::load(&cat_path, ctx.clone()).expect("load library");
        library.wait_for_availability();
        let id = library.session.photos()[0].id;
        library
            .cache
            .insert_edited(id, &image::RgbImage::new(thumb[0], thumb[1]));
        library.sync_textures(ctx);
        let mut editor = developing(ctx);
        editor.set_library(library);
        editor.core.document.catalog_photo = Some(id);
        editor.core.document.set_image(Arc::new(CameraImage {
            recovered: Default::default(),
            width: 400,
            height: 300,
            pixels: vec![[0.3; 3]; 120_000].into(),
            metadata: Metadata {
                width: 400,
                height: 300,
                wb: [1.; 3],
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        }));
        editor.view.magnifier.set_mode(Mode::Follow);
        editor.toggle_magnifier();
        (editor, id)
    }

    /// Draws Develop's filmstrip and its magnifier, then the photo, with the
    /// pointer at `pos`, twice: the strip notes the photo under the pointer
    /// as it draws it.
    fn hover_the_strip(
        ctx: &egui::Context,
        editor: &mut Editor,
        pos: Pos2,
    ) -> Vec<egui::epaint::ClippedShape> {
        let mut shapes = Vec::new();
        for _ in 0..2 {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900., 600.))),
                    events: vec![egui::Event::PointerMoved(pos)],
                    ..Default::default()
                },
                |ui| {
                    let open = editor.core.document.catalog_photo;
                    if let Some(mut lib) = editor.library_host() {
                        lib.filmstrip_panel(ui, open, crate::app::library::Module::Develop, None);
                    }
                    editor.filmstrip_magnifier_ui(ui);
                    egui::CentralPanel::default().show(ui, |ui| {
                        editor.reference_and_viewport_ui(ui);
                    });
                },
            );
            out.textures_delta.clear();
            shapes = out.shapes;
        }
        shapes
    }

    #[test]
    fn the_strip_magnifies_the_open_photo_as_develop_renders_it() {
        let ctx = egui::Context::default();
        let dir = tempfile::tempdir().expect("tempdir");
        let (mut editor, id) = developing_from_the_strip(&ctx, dir.path(), [400, 300]);
        editor.preview.magnifier.clear();
        let shapes = hover_the_strip(&ctx, &mut editor, Pos2::new(70., 545.));

        let (hovered, reads) = {
            let lib = editor.library_host().expect("library");
            (lib.hover_lens_hovered(), lib.hover_lens_reads_any())
        };
        assert_eq!(
            hovered,
            Some(id),
            "test setup: the pointer must be on the open photo in the strip"
        );
        // Its edit as it stands, rendered from the photo Develop holds, not a
        // stored preview or the camera's.
        let job = editor
            .preview
            .magnifier
            .submitted
            .as_ref()
            .expect("the lens renders the open photo live");
        assert!(Arc::ptr_eq(
            &job.image,
            editor.core.document.largest().expect("image")
        ));
        assert_eq!(editor.preview.magnifier.source, Some(DevelopPane::After));
        assert!(!reads, "the Library's reader is left alone");
        // The live filmstrip lens paints over the filmstrip table and records
        // its view scale, so moving onto the gap beside the thumbnail keeps
        // the table at that zoom instead of showing a blank sheen glass.
        let scale = editor
            .library_host()
            .expect("library")
            .hover_magnifier_view()
            .expect("live filmstrip lens records its scale for the table");
        assert!(scale > 0., "scale must be positive: {scale}");
        let (thumb_tex, thumb_rect) = shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Mesh(m)
                    if m.texture_id != egui::TextureId::default() && m.vertices.len() == 4 =>
                {
                    let r = s.shape.visual_bounding_rect();
                    r.contains(Pos2::new(70., 545.))
                        .then_some((m.texture_id, r))
                }
                _ => None,
            })
            .next()
            .expect("test setup: filmstrip thumbnail mesh");
        assert_ne!(
            Some(thumb_tex),
            editor.preview.texture.as_ref().map(|t| t.id()),
            "test setup: filmstrip thumbnail must use a distinct texture from Develop's preview"
        );
        let glass_has_table_photo = |shapes: &[egui::epaint::ClippedShape]| {
            shapes.iter().any(|s| match &s.shape {
                egui::Shape::Mesh(m) => m.texture_id == thumb_tex && m.vertices.len() > 4,
                _ => false,
            })
        };
        assert!(
            glass_has_table_photo(&shapes),
            "the live filmstrip lens must paint the filmstrip table beneath it"
        );
        // Moving just off the thumbnail into the strip's gap keeps showing the
        // filmstrip table at the zoom recorded from the live lens.
        let gap_shapes = hover_the_strip(
            &ctx,
            &mut editor,
            Pos2::new(thumb_rect.right() + 2., thumb_rect.center().y),
        );
        assert_eq!(
            editor.library_host().expect("library").hover_lens_hovered(),
            None,
            "test setup: the pointer must be in the filmstrip gap"
        );
        assert!(
            glass_has_table_photo(&gap_shapes),
            "moving into the filmstrip gap after the live lens must keep showing the table"
        );
    }

    /// The lens over the strip's thumbnail of the photo open frames the
    /// photo as the thumbnail renders it, with switched-off panels left out,
    /// and lets the view's render stand in only while that shows the edit.
    #[test]
    fn the_strip_s_live_lens_frames_and_stands_in_as_the_thumbnail_renders() {
        use crate::model::panels::{Panel, PanelState};
        let ctx = egui::Context::default();
        let dir = tempfile::tempdir().expect("tempdir");
        let (mut editor, _) = developing_from_the_strip(&ctx, dir.path(), [400, 300]);
        // With Transform off, its Constrain Crop doesn't frame the photo.
        let recipe = editor.core.document.edit.setup_mut();
        recipe.constrain_crop = true;
        recipe.lens_manual_distortion = 0.5;
        recipe.panels.set(Panel::Transform, PanelState::Off);
        assert_eq!(editor.strip_live_pane(1.).expect("a pane").size, [400, 300]);
        // The view's render of the edit stands in; the camera's JPEG,
        // Before alone, or a slider's Alt view, doesn't.
        editor.preview.texture = Some(
            ctx.load_texture(
                "photo",
                egui::ColorImage::filled([200, 150], Color32::GRAY),
                egui::TextureOptions::LINEAR,
            )
            .into(),
        );
        let fitted = |editor: &Editor| editor.strip_live_pane(1.).expect("a pane").fitted;
        assert!(fitted(&editor).is_some());
        editor.preview.embedded = true;
        assert!(fitted(&editor).is_none());
        editor.preview.embedded = false;
        editor.view.compare = crate::app::develop::before_after::Compare::BeforeOnly;
        assert!(fitted(&editor).is_none());
        editor.view.compare = crate::app::develop::before_after::Compare::Off;
        editor.preview.texture_alt_view = true;
        assert!(fitted(&editor).is_none());
    }

    #[test]
    fn a_strip_thumbnail_of_another_shape_is_not_magnified_live() {
        // A thumbnail not yet redrawn after a crop: where the pointer is on
        // it is not where it is on the photo Develop holds.
        let ctx = egui::Context::default();
        let dir = tempfile::tempdir().expect("tempdir");
        let (mut editor, id) = developing_from_the_strip(&ctx, dir.path(), [300, 300]);
        editor.preview.magnifier.clear();
        hover_the_strip(&ctx, &mut editor, Pos2::new(70., 545.));

        let hovered = editor.library_host().expect("library").hover_lens_hovered();
        assert_eq!(
            hovered,
            Some(id),
            "test setup: the pointer must be on the open photo in the strip"
        );
        assert!(editor.preview.magnifier.submitted.is_none());
    }

    #[test]
    fn filmstrip_hover_on_camera_thumbnail_active_does_not_magnify_reference() {
        use crate::app::develop::before_after::Compare;
        let ctx = egui::Context::default();
        let dir = tempfile::tempdir().expect("tempdir");
        let folder = dir.path().join("photos");
        std::fs::create_dir(&folder).expect("mkdir");
        image::RgbImage::from_fn(200, 150, |_, _| image::Rgb([120, 120, 120]))
            .save(folder.join("active.jpg"))
            .expect("save active");
        let cat_path = dir.path().join("library.rawmakase");
        crate::catalog::Catalog::create(&cat_path)
            .expect("create catalog")
            .add_folder(&folder)
            .expect("add folder");
        let mut library =
            crate::app::library::Library::load(&cat_path, ctx.clone()).expect("load library");
        library.wait_for_availability();
        let active_photo = library.session.photos()[0].clone();
        let active_id = active_photo.id;
        library
            .cache
            .insert_thumb(active_photo.path, &image::RgbImage::new(300, 200));
        library.sync_textures(&ctx);

        let make_image = |v: f32| {
            Arc::new(CameraImage {
                recovered: Default::default(),
                width: 400,
                height: 300,
                pixels: vec![[v; 3]; 120_000].into(),
                metadata: Metadata {
                    width: 400,
                    height: 300,
                    wb: [1.; 3],
                    ..Default::default()
                },
                fast: false,
                scale_factor: 1.,
                scale_clipped: 0,
                hdr: Default::default(),
                infrared: Default::default(),
            })
        };

        let mut editor = developing(&ctx);
        editor.set_library(library);
        editor.core.document.catalog_photo = Some(active_id);
        editor.core.document.set_image(make_image(0.3));
        let ref_image = make_image(0.8);
        editor.show_reference(crate::catalog::PhotoId(99), ref_image, Recipe::default());
        editor.view.compare = Compare::CameraThumbnail;
        editor.view.magnifier.set_mode(Mode::Parked);
        editor.view.magnifier.park_at([0.2, 0.5]);
        editor.toggle_magnifier();

        let size = Vec2::new(900., 600.);
        let mut strip_point = None;
        let mut run = |e: &mut Editor, pos: Pos2| {
            strip_point = None;
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                    events: vec![egui::Event::PointerMoved(pos)],
                    ..Default::default()
                },
                |ui| {
                    if let Some(mut lib) = e.library_host() {
                        lib.filmstrip_panel(
                            ui,
                            Some(active_id),
                            crate::app::library::Module::Develop,
                            None,
                        );
                        strip_point = lib.hover_lens_point_on(ui, active_id);
                    }
                    egui::CentralPanel::default().show(ui, |ui| {
                        e.reference_and_viewport_ui(ui);
                    });
                },
            )
            .textures_delta
            .clear();
        };
        run(&mut editor, Pos2::new(450., 10.));

        // Hover Active's thumbnail in the filmstrip (bottom-left of the strip).
        let strip_pos = Pos2::new(70., 545.);
        editor.preview.magnifier.clear();
        run(&mut editor, strip_pos);
        run(&mut editor, strip_pos);

        assert!(
            strip_point.is_some(),
            "test setup: pointer at {strip_pos:?} must hover Active in filmstrip"
        );
        assert!(
            editor.preview.magnifier.submitted.is_none(),
            "hovering Active's filmstrip thumbnail while Active shows CameraThumbnail must not magnify Reference"
        );
        assert_eq!(editor.view.develop_magnifier.scale, None);
    }
}

#[cfg(test)]
#[path = "magnifier_editor_tests.rs"]
mod editor_tests;
