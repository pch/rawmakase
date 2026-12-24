//! The eyes the magnifier's Track Eyes shows ([`Eyes`]): of each face found in
//! a photo, the eye nearer the camera, placed on the photo as its view shows
//! it ([`Shows`]), as the face boxes are ([`super::boxes`]). Which eye and which
//! face come first are `rawmakase_faces::eyes`'s.
use super::super::compare::Framing;
use super::super::{LibraryCore, LibraryHost, LibraryUi};
use super::placing::{Job, Placed, Placing, Wanted};
use crate::app::view::magnifier::{Eye, Eyes};
use crate::catalog::PhotoId;
use std::ops::DerefMut;

/// What a view of the Library's own shows of a photo, which its faces are
/// placed on.
#[derive(Clone, Copy, Debug)]
pub(in crate::app) enum Shows<'a> {
    /// The photo as its faces were found in it: the file of a JPEG, TIFF or
    /// PNG without an edit, or a RAW's camera preview, upright and uncropped.
    AsFound,
    /// A RAW's camera preview standing in for its edit, turned and cropped as
    /// the edit does; the edit's other geometry isn't followed, by the preview
    /// nor by its faces ([`Framing`]).
    Framed(Framing),
    /// A stored render of the photo's edit, which its preview identity names:
    /// faces are placed through the edit as it was rendered
    /// ([`super::placing`]).
    Rendered(&'a str),
    /// Nothing faces can be placed on, for the reason given.
    Unplaced(&'static str),
}

impl<C: DerefMut<Target = LibraryCore>, U: DerefMut<Target = LibraryUi>> LibraryHost<C, U> {
    /// What Track Eyes can show on photo `photo`, whose faces `to_view` places
    /// on its view (a point of the upright photo, as fractions of its width and
    /// height, to fractions of the photo's place on the screen; `None` behind
    /// the camera). `found_aspect` is the width over the height of the frame
    /// `to_view` takes points in: faces found in another frame aren't placed
    /// ([`super::boxes::fits`]). `view_aspect` is the photo's on the screen.
    /// Only faces whose eye the view shows count, each with its face's width as
    /// the view shows it. Looked up only when `tracks`, the magnifier tracking
    /// eyes; [`Eyes::Off`] while finding people is off.
    pub(in crate::app) fn magnifier_eyes(
        &mut self,
        tracks: bool,
        photo: PhotoId,
        found_aspect: f32,
        view_aspect: f32,
        to_view: impl Fn([f32; 2]) -> Option<[f32; 2]>,
    ) -> Eyes {
        if !self.finds_people() {
            return Eyes::Off;
        }
        if !tracks {
            return Eyes::Unread;
        }
        let master = self
            .photo(photo)
            .map_or(photo, |p| p.master.unwrap_or(p.id));
        let data = self.people_data();
        let found_in = data.sizes.get(&master).copied();
        if !super::boxes::fits(found_in, found_aspect) {
            return Eyes::Missing("Faces don't fit this crop");
        }
        // Distances on the faces are measured in the frame they were found in.
        let found_aspect = found_in.map_or(found_aspect, |(w, h)| w as f32 / h.max(1) as f32);
        let shown = |[x, y]: [f32; 2]| (0. ..=1.).contains(&x) && (0. ..=1.).contains(&y);
        // The face's width as a fraction of the view's, measured across the
        // middle of its box through the view, so as the edit turns and
        // scales it; the box's own where the view can't place both ends.
        let width = |[x, y, w, h]: [f32; 4]| {
            let middle = y + h / 2.;
            let ends = to_view([x, middle]).zip(to_view([x + w, middle]));
            ends.map_or(w, |(a, b)| (b[0] - a[0]).hypot((b[1] - a[1]) / view_aspect))
        };
        let mut faces: Vec<([f32; 4], Eye)> = data
            .by_photo
            .get(&master)
            .into_iter()
            .flatten()
            .filter_map(|i| {
                let face = &data.faces[*i];
                let eye = rawmakase_faces::eyes::nearer_eye(&face.landmarks, found_aspect);
                let at = to_view(eye).filter(|p| shown(*p))?;
                let face_width = width(face.bbox);
                Some((
                    face.bbox,
                    Eye {
                        at,
                        face: face_width,
                        id: face.id.0,
                    },
                ))
            })
            .collect();
        if faces.is_empty() {
            return Eyes::Missing("No faces found");
        }
        // Left to right, as the arrows step through them.
        faces.sort_by(|a, b| a.1.at[0].total_cmp(&b.1.at[0]));
        let boxes: Vec<_> = faces.iter().map(|(bbox, _)| *bbox).collect();
        let main = rawmakase_faces::eyes::main_face(&boxes, found_aspect).unwrap_or(0);
        Eyes::Found {
            photo: master.0 as u64,
            at: faces.into_iter().map(|(_, eye)| eye).collect(),
            main,
        }
    }

    /// [`Self::magnifier_eyes`] over a photo the Library draws itself (the
    /// grid, Survey, the filmstrip, Compare and the Loupe's own view), drawn
    /// at `drawn` as `shows` says: as fractions of `drawn`. A render's faces
    /// are placed once its edit's geometry is worked out, and
    /// [`Eyes::Placing`] until then.
    pub(in crate::app) fn library_magnifier_eyes(
        &mut self,
        tracks: bool,
        photo: PhotoId,
        drawn: eframe::egui::Rect,
        shows: Shows<'_>,
    ) -> Eyes {
        if !self.finds_people() {
            return Eyes::Off;
        }
        if !tracks {
            return Eyes::Unread;
        }
        let view_aspect = drawn.width() / drawn.height().max(1.);
        match shows {
            Shows::AsFound
                if self.photo(photo).and_then(|p| self.cache.thumbnail_turn(p))
                    != Some(Default::default()) =>
            {
                Eyes::Missing("Faces don't fit this orientation")
            }
            Shows::AsFound => self.magnifier_eyes(true, photo, view_aspect, view_aspect, Some),
            Shows::Framed(framing) => {
                let [l, t, r, b] = framing.crop;
                let (w, h) = ((r - l).max(1e-3), (b - t).max(1e-3));
                // The camera's preview is upright: its shape is the whole
                // turned frame's, turned back.
                let whole = view_aspect * h / w;
                let found = if framing.turn.quarters % 2 == 1 {
                    1. / whole
                } else {
                    whole
                };
                self.magnifier_eyes(true, photo, found, view_aspect, |p| {
                    let [x, y] = framing.turn.point(p);
                    Some([(x - l) / w, (y - t) / h])
                })
            }
            Shows::Rendered(identity) => {
                let Some(path) = self.photo(photo).map(|p| p.path.clone()) else {
                    return Eyes::Missing("No faces found");
                };
                let wanted = Wanted {
                    photo,
                    path,
                    identity: identity.to_owned(),
                };
                match self.placing().get(&wanted) {
                    None => Eyes::Placing,
                    Some(Placed::Unplaced(why)) => Eyes::Missing(why),
                    Some(Placed::Ready(geometry)) => {
                        let map = geometry.mapping();
                        let found = map.frame().aspect();
                        self.magnifier_eyes(true, photo, found, view_aspect, |p| {
                            map.to_view_in_front(p)
                        })
                    }
                }
            }
            Shows::Unplaced(why) => Eyes::Missing(why),
        }
    }

    /// Looks up (or enqueues) the render geometry for `wanted` so Loupe face
    /// boxes and Track Eyes can place faces over a stored preview.
    pub(in crate::app::library) fn placing_get(&mut self, wanted: &Wanted) -> Option<Placed> {
        self.placing().get(wanted)
    }

    /// The renders' geometry, worked out on a thread started when first
    /// needed.
    fn placing(&mut self) -> &mut Placing {
        let wake = self.core.wake();
        self.ui
            .people
            .placing
            .get_or_insert_with(|| Placing::start(wake))
    }

    /// The renders the views placed faces on since this was last called,
    /// whose edits are to be captured ([`Self::place_faces`]).
    pub(in crate::app) fn placing_wants(&mut self) -> Vec<Wanted> {
        self.ui
            .people
            .placing
            .as_mut()
            .map_or_else(Vec::new, Placing::take_wants)
    }

    /// Works out the geometry of the renders `jobs` capture, records
    /// `unreadable` renders whose edits couldn't be read, and drops stale
    /// cached 1:1 lookups for `stale` photos whose edit identity has moved on.
    pub(in crate::app) fn place_faces(
        &mut self,
        jobs: Vec<Job>,
        unreadable: Vec<Wanted>,
        stale: Vec<PhotoId>,
    ) {
        if !jobs.is_empty() || !unreadable.is_empty() {
            let placing = self.placing();
            for job in jobs {
                placing.submit(job);
            }
            for wanted in unreadable {
                placing.unreadable(wanted);
            }
        }
        for id in stale {
            self.ui.stamps.forget(id);
            self.ui.compare.one_to_one.remove(&id);
            if self.ui.hover_lens.found_photo() == Some(id) {
                self.ui.hover_lens.forget_one_to_one();
            }
            if self.loupe_stored().is_some_and(|s| s.photo == id) {
                self.forget_loupe_stored();
            }
        }
    }
}
