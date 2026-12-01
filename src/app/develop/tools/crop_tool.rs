//! The Crop tool's guide overlays, Straighten ruler and aspect swap, as in Lightroom's
//! Crop & Straighten (docs/transform.md#crop-and-straighten). The overlays' rules and
//! lines are [`crate::edit_session::crop_guides`]'s; this takes their keys and keeps
//! them in the session file, and `viewport.rs` and `guided_tool.rs` draw them.
use crate::model::recipe::Recipe;
use eframe::egui::{self, Pos2, Vec2};

pub(in crate::app) use crate::edit_session::crop_guides::{
    Attention, CropGuides, Guide, GuideShow,
};

/// The overlay chosen in the session `s`: names it does not know read as the
/// defaults, and an orientation the overlay doesn't have as its last.
pub(in crate::app) fn guides_from_session(
    s: &crate::app::preferences::session::CropGuideLayout,
) -> CropGuides {
    CropGuides::new(
        Guide::from_key(&s.guide).unwrap_or_default(),
        s.orientation,
        GuideShow::from_key(&s.show).unwrap_or_default(),
    )
}
pub(in crate::app) fn guides_to_session(
    g: CropGuides,
) -> crate::app::preferences::session::CropGuideLayout {
    crate::app::preferences::session::CropGuideLayout {
        guide: g.guide().key().into(),
        orientation: g.orientation().into(),
        show: g.show().key().into(),
    }
}

/// The Straighten ruler: off, picked in the Crop panel and waiting for a drag, or being
/// drawn on the photo (from the panel, or with Cmd held), in screen points.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::app) enum Ruler {
    #[default]
    Off,
    Armed,
    Drawing {
        from: Pos2,
        to: Pos2,
    },
}

/// Shortest Straighten ruler, in points, that sets an angle: a click or a slip of the
/// pointer is not a line.
pub(in crate::app) const MIN_RULER: f32 = 10.;

/// The Straighten angle that makes the ruler drawn from `from` to `to` on the photo as
/// shown level or, when it is nearer upright, plumb; `current` is the angle the photo is
/// shown at. None for a ruler too short to go by. Positions are in screen points, y down.
pub(in crate::app) fn ruler_angle(from: Pos2, to: Pos2, current: f32) -> Option<f32> {
    let d = to - from;
    if d.length() < MIN_RULER {
        return None;
    }
    // The ruler's angle, clockwise from level, folded to within a quarter turn of it.
    let angle = d.y.atan2(d.x).to_degrees();
    let off = (angle + 45.).rem_euclid(90.) - 45.;
    // Straighten turns the photo clockwise, so turning it back by `off` levels the line.
    Some((current - off).clamp(-45., 45.))
}

/// History's step for the angle a Straighten ruler sets: "Straighten +1.25".
pub(in crate::app) fn ruler_step(angle: f32) -> crate::app::history::Step {
    crate::app::history::Step::new("Straighten", format!("{angle:+.2}"))
}

/// The crop with its width and height swapped (X), as large as fits on the photo and
/// centred where it was. `photo` is the straightened photo's width and height, which
/// the crop's 0–1 coordinates span.
pub(in crate::app) fn swap_orientation(crop: [f32; 4], photo: Vec2) -> [f32; 4] {
    let (cx, cy) = ((crop[0] + crop[2]) / 2., (crop[1] + crop[3]) / 2.);
    // Width and height in pixels, swapped, then shrunk to fit the photo.
    let (w, h) = ((crop[3] - crop[1]) * photo.y, (crop[2] - crop[0]) * photo.x);
    let k = (photo.x / w).min(photo.y / h).min(1.);
    let (w, h) = (w * k / photo.x, h * k / photo.y);
    let cx = cx.clamp(w / 2., 1. - w / 2.);
    let cy = cy.clamp(h / 2., 1. - h / 2.);
    [cx - w / 2., cy - h / 2., cx + w / 2., cy + h / 2.]
}

/// The aspect preset value after X: presets are long side over short in the photo's
/// own orientation, and their reciprocal stands for the other one. The photo's own
/// ratio (negative) becomes the ratio of the swapped photo; Free stays Free.
pub(in crate::app) fn swapped_aspect(aspect: f32, photo: Vec2) -> f32 {
    if aspect > 0. {
        1. / aspect
    } else if aspect < 0. {
        // As `fit_aspect` reads a preset: for a portrait photo it is short over long.
        let ratio = photo.x / photo.y;
        if photo.y > photo.x { ratio } else { 1. / ratio }
    } else {
        aspect
    }
}

/// The aspect the Crop tool's menu names for `crop`, in the menu's values: Original
/// at the photo's own ratio, a preset either way round (X swaps them), or else the
/// crop's exact ratio, shown as Custom. `photo` is the straightened photo's width and
/// height, which the crop's 0–1 coordinates span. Presets are long side over short
/// for a landscape photo and short over long for a portrait one, as
/// [`crate::app::Editor::crop_constraint`] reads them.
pub(in crate::app) fn crop_aspect_shown(crop: [f32; 4], photo: Vec2) -> f32 {
    let photo = photo.x / photo.y;
    let ratio = (crop[2] - crop[0]) / (crop[3] - crop[1]) * photo;
    let aspect = if photo < 1. { 1. / ratio } else { ratio };
    let near = |a: f32, b: f32| (a / b - 1.).abs() < 0.005;
    if near(ratio, photo) {
        return -1.;
    }
    crate::app::develop::panels::inspector::ASPECTS
        .iter()
        .map(|(a, ..)| *a)
        .filter(|a| *a > 0.)
        .flat_map(|a| [a, 1. / a])
        .find(|a| near(aspect, *a))
        .unwrap_or(aspect)
}

/// The ratio a crop locked to `aspect`, in the menu's values, keeps: its width over
/// its height in 0–1 coordinates on the straightened photo, `photo` across. `None`
/// for Free (0). Presets are long side over short for a landscape photo and short
/// over long for a portrait one; Original is the photo's own ratio.
pub(in crate::app) fn constraint(aspect: f32, photo: Vec2) -> Option<f32> {
    if aspect == 0. {
        return None;
    }
    let aspect = if aspect < 0. {
        photo.x / photo.y
    } else if photo.y > photo.x {
        1. / aspect
    } else {
        aspect
    };
    Some(aspect * photo.y / photo.x)
}

/// The aspect the padlock chooses for a crop the menu names `shown`
/// ([`crop_aspect_shown`]): that preset, either way round, or Original for a
/// Custom ratio, which the session has no name for.
pub(in crate::app) fn chosen_aspect(shown: f32) -> f32 {
    crate::app::develop::panels::inspector::ASPECTS
        .iter()
        .map(|(a, ..)| *a)
        .find(|a| *a == shown || (*a > 0. && 1. / *a == shown))
        .unwrap_or(-1.)
}

impl crate::app::Editor {
    /// The straightened photo's width and height, which the crop's 0–1 coordinates span.
    pub(in crate::app) fn crop_frame(&self) -> Option<Vec2> {
        let im = self.document.full()?;
        let r = Recipe {
            crop: [0., 0., 1., 1.],
            constrain_crop: false,
            ..self.document.edit.recipe().clone()
        };
        let g = crate::develop::Geometry::new(im, &r, 0);
        Some(Vec2::new(g.oriented_width, g.oriented_height))
    }
    /// The ratio every crop gesture keeps: the crop's width over its height in its 0–1
    /// coordinates on the straightened photo ([`Self::crop_frame`]). `None` when the
    /// aspect is unlocked (Free) or no photo is decoded.
    ///
    /// This is the only place a gesture learns whether, and to what, the crop is
    /// constrained: handle drags ask it, and so must any later gesture that resizes or
    /// moves the crop. None reads [`ViewState::aspect`] or the chosen aspect itself,
    /// or infers a ratio from the crop.
    ///
    /// [`ViewState::aspect`]: crate::app::develop::state::ViewState::aspect
    pub(in crate::app) fn crop_constraint(&self) -> Option<f32> {
        if self.view.aspect == 0. {
            return None;
        }
        constraint(self.view.aspect, self.crop_frame()?)
    }
    /// X: swaps the crop between portrait and landscape, keeping its aspect.
    pub(in crate::app) fn swap_crop_orientation(&mut self) {
        let Some(photo) = self.crop_frame() else {
            return;
        };
        let r = self.document.edit.recipe_mut();
        r.crop = swap_orientation(r.crop, photo);
        self.view.aspect = swapped_aspect(self.view.aspect, photo);
    }
    /// The Crop tool's keys: X swaps the crop's orientation, A locks or unlocks its
    /// aspect, O cycles the guide overlay
    /// and Shift+O turns it. The caller leaves them alone while a text field has focus.
    pub(in crate::app) fn crop_keys(&mut self, ctx: &egui::Context) {
        use crate::app::shell::commands::registry::bindings as b;
        let keys = crate::app::shell::keymap::FrameKeys::of(ctx);
        // The modifiers held with each key press, which a quick release of Shift
        // before the frame does not change.
        for press in keys.presses() {
            if keys.is(&press, &b::CROP_SWAP_ORIENTATION) {
                self.swap_crop_orientation();
            } else if keys.is(&press, &b::CROP_ASPECT_LOCK) {
                self.toggle_aspect_lock();
            } else if keys.is(&press, &b::CROP_NEXT_OVERLAY)
                || keys.is(&press, &b::CROP_TURN_OVERLAY)
            {
                let mut guides = self.view.crop_guides;
                if keys.is(&press, &b::CROP_TURN_OVERLAY) {
                    guides.turn();
                } else {
                    guides.cycle();
                }
                self.set_crop_guides(guides);
            } else {
                continue;
            }
            keys.take_press(&press);
        }
    }
    /// Picks `aspect` from the Crop tool's menu: the crop takes it now, even when an
    /// uncropped photo already opened with it, and uncropped photos open with it, here
    /// and after a relaunch.
    pub(in crate::app) fn choose_aspect(&mut self, aspect: f32) {
        self.view.aspect = aspect;
        self.fit_aspect();
        if aspect != self.view.chosen_aspect {
            self.view.chosen_aspect = aspect;
            let _ = self.save_session();
        }
    }
    /// The padlock (A): unlocks the aspect, as choosing Free does, or locks the crop at
    /// the ratio it has now. A ratio the menu has (Original, or a preset either way
    /// round) is then the chosen aspect, as if picked from the menu. A Custom ratio is
    /// locked on this photo only, with Original as the choice: the session has no name
    /// for it, and an uncropped photo opening locked is then left uncropped rather than
    /// cropped to a ratio from another photo.
    pub(in crate::app) fn toggle_aspect_lock(&mut self) {
        if self.view.chosen_aspect != 0. {
            self.choose_aspect(0.);
            return;
        }
        let Some(photo) = self.crop_frame() else {
            return;
        };
        let shown = crop_aspect_shown(self.document.edit.recipe().crop, photo);
        self.view.aspect = shown;
        self.view.chosen_aspect = chosen_aspect(shown);
        let _ = self.save_session();
    }
    /// Changes the guide overlay, saved in the session as a view preference.
    pub(in crate::app) fn set_crop_guides(&mut self, guides: CropGuides) {
        if guides != self.view.crop_guides {
            self.view.crop_guides = guides;
            self.view.crop_guides_changed = Some(std::time::Instant::now());
            let _ = self.save_session();
        }
    }

    /// The Crop panel's Auto: measures the angle Upright's Level would turn the photo by,
    /// off the UI thread; it arrives as [`Event::Straighten`]. Upright's mode is left as
    /// it is.
    ///
    /// [`Event::Straighten`]: crate::app::worker::Event::Straighten
    pub(in crate::app) fn start_auto_straighten(&mut self) {
        let Some(im) = self.document.full().cloned() else {
            return;
        };
        let (generation, _) = self.document.straighten.start();
        let id = self.document.load_id();
        let base = self.document.edit.recipe().clone();
        let analysed = base.clone();
        crate::app::task::spawn(
            self.tx.clone(),
            self.context.clone(),
            move |tx| {
                let result = Ok(crate::develop::upright::straighten_angle(&im, &base));
                let _ = tx.send(crate::app::worker::Event::Straighten {
                    id,
                    generation,
                    analysed: Box::new(base),
                    result,
                });
            },
            // A panic still sends a result, so Auto does not stay disabled.
            move |tx, _| {
                let _ = tx.send(crate::app::worker::Event::Straighten {
                    id,
                    generation,
                    analysed: Box::new(analysed),
                    result: Err("Auto straighten: the analysis failed unexpectedly".to_owned()),
                });
            },
        );
    }
    /// Measures the photo when its Straighten waits for Auto, as after pasting or
    /// undoing to the Crop of a photo whose angle was Auto.
    pub(in crate::app) fn ensure_straighten(&mut self) {
        if self.document.edit.recipe().straighten_pending()
            && !self.document.straighten.is_running()
        {
            self.start_auto_straighten();
        }
    }
    /// Sets the angle Auto straighten found as one History step. One measured before the
    /// photo was turned, flipped or its lens corrections changed no longer fits it, so the
    /// photo is measured again.
    pub(in crate::app) fn auto_straighten_ready(
        &mut self,
        generation: u64,
        analysed: &Recipe,
        result: Result<Option<f32>, String>,
    ) {
        if generation != self.document.straighten.id() {
            return;
        }
        self.document.straighten.finish(generation);
        if analysed.straighten_pending() {
            self.pending_straighten_measured(analysed, result);
            return;
        }
        if crate::app::develop::upright::inputs(analysed)
            != crate::app::develop::upright::inputs(self.document.edit.recipe())
        {
            self.start_auto_straighten();
            return;
        }
        let angle = match result {
            Ok(Some(angle)) => angle,
            Ok(None) => {
                self.messages
                    .warn("Auto straighten found no horizon or verticals to level");
                return;
            }
            Err(e) => {
                self.messages.fail(e);
                return;
            }
        };
        // A drag still under way is recorded first, so undoing it keeps the angle.
        if self.document.edit.history().in_gesture() {
            self.document.edit.finish_gesture();
        }
        self.change_edit(
            Some(crate::app::history::Step::new("Straighten", "Auto")),
            |r| {
                r.set_auto_straighten(Some(angle));
            },
        );
    }
    /// A Straighten Auto copied from another photo, measured on this one. As Upright's
    /// analysis, it is part of the photo rather than an edit: every state in History
    /// still waiting for it, on the photo as measured, gets it, so undoing the Paste
    /// leaves nothing half-applied. One that found nothing leaves the angle as it was.
    fn pending_straighten_measured(
        &mut self,
        analysed: &Recipe,
        result: Result<Option<f32>, String>,
    ) {
        let (measured, failure) = match result {
            Ok(measured) => (measured, None),
            Err(e) => (None, Some(e)),
        };
        let fits = |r: &Recipe| {
            r.straighten_pending()
                && crate::app::develop::upright::inputs(r)
                    == crate::app::develop::upright::inputs(analysed)
        };
        let mut shown = false;
        let mut store = |r: &mut Recipe, is_shown: bool| {
            if !fits(r) {
                return false;
            }
            r.set_auto_straighten(measured);
            shown |= is_shown;
            true
        };
        self.document.edit.store_analysis(&mut store);
        // A Before copied from the edit before the measurement arrived.
        if let Some(before) = &mut self.document.before {
            store(before, false);
        }
        // Only the photo as shown speaks in the top bar.
        if shown && measured.is_none() {
            self.messages.warn(failure.unwrap_or_else(|| {
                "Auto straighten found no horizon or verticals to level".into()
            }));
        }
        self.schedule();
        // Turned or flipped meanwhile: measured again as it is now.
        self.ensure_straighten();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ruler_sets_the_angle_that_levels_or_plumbs_the_line() {
        let at = |x: f32, y: f32| Pos2::new(x, y);
        let near = |a: Option<f32>, b: f32| a.is_some_and(|a| (a - b).abs() < 1e-3);
        // A horizon falling 5° to the right (clockwise) is levelled by turning back 5°,
        // drawn either way.
        let fall = 5f32.to_radians().tan() * 300.;
        assert!(near(ruler_angle(at(0., 0.), at(300., fall), 0.), -5.));
        assert!(near(ruler_angle(at(300., fall), at(0., 0.), 0.), -5.));
        // Rising to the right: turned the other way.
        assert!(near(ruler_angle(at(0., fall), at(300., 0.), 0.), 5.));
        // On top of the angle the photo is shown at.
        assert!(near(ruler_angle(at(0., 0.), at(300., fall), 2.), -3.));
        // Nearly upright lines become plumb, drawn up or down.
        let lean = 4f32.to_radians().tan() * 300.;
        assert!(near(ruler_angle(at(0., 0.), at(lean, 300.), 0.), 4.));
        assert!(near(ruler_angle(at(lean, 300.), at(0., 0.), 0.), 4.));
        assert!(near(ruler_angle(at(lean, 0.), at(0., 300.), 0.), -4.));
        // Level and plumb lines change nothing.
        assert!(near(ruler_angle(at(0., 0.), at(300., 0.), 1.5), 1.5));
        assert!(near(ruler_angle(at(0., 0.), at(0., 300.), 1.5), 1.5));
        // Clicks and slips of the pointer are ignored.
        assert_eq!(ruler_angle(at(5., 5.), at(5., 5.), 0.), None);
        assert_eq!(ruler_angle(at(5., 5.), at(9., 8.), 0.), None);
        // Never beyond Straighten's range.
        assert!(near(ruler_angle(at(0., 290.), at(300., 0.), 40.), 45.));
    }

    #[test]
    fn swapping_keeps_the_aspect_and_stays_on_the_photo() {
        let photo = Vec2::new(6000., 4000.);
        let ratio = |c: [f32; 4]| (c[2] - c[0]) * photo.x / ((c[3] - c[1]) * photo.y);
        for crop in [
            [0., 0., 1., 1.],
            [0.1, 0.2, 0.5, 0.6],
            [0.6, 0.05, 0.98, 0.5],
            [0., 0.223, 1., 0.777],
        ] {
            let swapped = swap_orientation(crop, photo);
            assert!(
                (ratio(swapped) * ratio(crop) - 1.).abs() < 1e-4,
                "{crop:?} -> {swapped:?}"
            );
            assert!(
                swapped[0] >= -1e-6 && swapped[1] >= -1e-6,
                "{crop:?} -> {swapped:?}"
            );
            assert!(
                swapped[2] <= 1. + 1e-6 && swapped[3] <= 1. + 1e-6,
                "{crop:?} -> {swapped:?}"
            );
            // Twice is the same aspect again.
            let back = swap_orientation(swapped, photo);
            assert!((ratio(back) / ratio(crop) - 1.).abs() < 1e-4);
        }
        // A small crop keeps its size and centre.
        let small = swap_orientation([0.4, 0.4, 0.5, 0.5], photo);
        let c = [(small[0] + small[2]) / 2., (small[1] + small[3]) / 2.];
        assert!((c[0] - 0.45).abs() < 1e-6 && (c[1] - 0.45).abs() < 1e-6);
        assert!(((small[2] - small[0]) * photo.x - 0.1 * photo.y).abs() < 1e-2);
    }

    #[test]
    fn swapped_presets_stand_for_the_other_orientation() {
        let landscape = Vec2::new(6000., 4000.);
        let portrait = Vec2::new(4000., 6000.);
        assert_eq!(swapped_aspect(1.25, landscape), 0.8);
        assert_eq!(swapped_aspect(0.8, landscape), 1.25);
        assert_eq!(swapped_aspect(0., landscape), 0.);
        // Original on a 3:2 photo: 2:3, read as a preset is for each orientation.
        assert!((swapped_aspect(-1., landscape) - 2. / 3.).abs() < 1e-6);
        assert!((swapped_aspect(-1., portrait) - 2. / 3.).abs() < 1e-6);
    }

    #[test]
    fn the_ruler_names_its_step_by_the_angle() {
        assert_eq!(
            ruler_step(1.254),
            crate::app::history::Step::new("Straighten", "+1.25")
        );
        assert_eq!(ruler_step(-0.5).value, "-0.50");
    }

    #[test]
    fn a_locked_aspect_keeps_its_ratio_in_crop_coordinates() {
        let landscape = Vec2::new(6000., 4000.);
        let portrait = Vec2::new(4000., 6000.);
        assert_eq!(constraint(0., landscape), None);
        // Original: the whole photo, 1 in 0–1 terms.
        assert_eq!(constraint(-1., landscape), Some(1.));
        // 4 x 5 is 5 wide to 4 high on a landscape photo, 4 wide to 5 high on a
        // portrait one.
        let r = constraint(1.25, landscape).expect("locked");
        assert!((r * landscape.x / landscape.y - 1.25).abs() < 1e-6, "{r}");
        let r = constraint(1.25, portrait).expect("locked");
        assert!((r * portrait.x / portrait.y - 0.8).abs() < 1e-6, "{r}");
    }

    #[test]
    fn the_padlock_chooses_the_preset_shown_or_original() {
        assert_eq!(chosen_aspect(1.25), 1.25);
        // Either way round.
        assert_eq!(chosen_aspect(0.8), 1.25);
        assert_eq!(chosen_aspect(-1.), -1.);
        // Custom.
        assert_eq!(chosen_aspect(1.1), -1.);
    }

    #[test]
    fn guides_round_trip_through_the_session() {
        let g = CropGuides::new(Guide::GoldenSpiral, 3, GuideShow::Always);
        assert_eq!(guides_from_session(&guides_to_session(g)), g);
        // Names it does not know read as the defaults.
        let unknown = crate::app::preferences::session::CropGuideLayout {
            guide: "aspect-ratios".into(),
            orientation: 7,
            show: "sometimes".into(),
        };
        assert_eq!(guides_from_session(&unknown), CropGuides::default());
    }
}

#[cfg(test)]
#[path = "crop_tool_editor_tests.rs"]
mod editor_tests;
