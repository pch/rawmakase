//! The Crop tool's guide overlays, Straighten ruler and aspect swap, as in Lightroom's
//! Crop & Straighten (docs/transform.md#crop-and-straighten). The overlays' rules and
//! lines are [`crate::edit_session::crop_guides`]'s; this takes their keys and keeps
//! them in the session file, and `viewport.rs` and `guided_tool.rs` draw them. The
//! aspect presets, the ratio they lock and X's swap are [`crate::edit_session::crop`]'s,
//! and the ruler's angle and History step [`crate::edit_session::straighten`]'s; this
//! measures the straightened photo they work on and keeps the ruler's state in points.
use crate::edit_session::crop;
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

impl crate::app::Editor {
    /// The straightened photo's width and height, which the crop's 0–1 coordinates span.
    pub(in crate::app) fn crop_frame(&self) -> Option<Vec2> {
        let im = self.core.document.full()?;
        let r = Recipe {
            crop: [0., 0., 1., 1.],
            constrain_crop: false,
            ..self.core.document.edit.recipe().clone()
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
        if self.view.aspect == crop::FREE {
            return None;
        }
        crop::constraint(self.view.aspect, self.crop_frame()?.into())
    }
    /// X: swaps the crop between portrait and landscape, keeping its aspect. A sliver
    /// too thin to swap whole is held to the minimum size instead of its ratio.
    pub(in crate::app) fn swap_crop_orientation(&mut self) {
        let Some(photo) = self.crop_frame() else {
            return;
        };
        self.view.aspect = crop::swapped_aspect(self.view.aspect, photo.into());
        let ratio = self.crop_constraint();
        self.change_edit(None, |r| {
            r.crop = crop::swap_orientation(r.crop, photo.into());
            if let Some(ratio) = ratio
                && let Some(fitted) = crop::fit(r.crop, ratio)
            {
                r.crop = fitted;
            }
        });
    }
    /// The Crop tool's keys: X swaps the crop's orientation, A locks or unlocks its
    /// aspect, O cycles the guide overlay
    /// and Shift+O turns it. The caller leaves them alone while a text field has focus.
    pub(in crate::app) fn crop_keys(&mut self, ctx: &egui::Context) {
        use crate::app::shell::commands::registry::bindings as b;
        let keys = crate::app::shell::frame_keys::FrameKeys::of(ctx);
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
    /// uncropped photo already opened with it. It is kept, after a relaunch too, as
    /// the lock, and as the aspect uncropped photos open with when
    /// [`ViewState::remember_aspect`] is on.
    ///
    /// [`ViewState::remember_aspect`]: crate::app::develop::state::ViewState::remember_aspect
    pub(in crate::app) fn choose_aspect(&mut self, aspect: f32) {
        self.view.aspect = aspect;
        self.fit_aspect();
        if aspect != self.view.chosen_aspect {
            self.view.chosen_aspect = aspect;
            let _ = self.save_session();
        }
    }
    /// Fits the open photo's crop to its recorded camera aspect marker (for
    /// example Sony's 2.35:1 guide). When the marker ratio is not a standard
    /// preset, `chosen_aspect` stays at `Original` so unrelated photos opened
    /// with Remember Aspect are not cropped to this photo's marker.
    pub(in crate::app) fn choose_aspect_marker(&mut self, aspect: f32) {
        if !aspect.is_finite() || aspect <= 0. {
            return;
        }
        let view_aspect = if let Some(photo) = self.crop_frame()
            && (photo.x - photo.y).abs() < 1e-3
        {
            let source = self
                .core
                .document
                .metadata
                .as_ref()
                .or_else(|| self.core.document.full().map(|im| &im.metadata))
                .map(crate::model::orientation::Orientation::source)
                .unwrap_or_default();
            if source.with_recipe(self.core.document.edit.recipe()).turns % 2 == 1 {
                1. / aspect
            } else {
                aspect
            }
        } else {
            aspect
        };
        self.view.aspect = view_aspect;
        self.fit_aspect();
        let persisted = crop::chosen_aspect(aspect);
        if persisted != self.view.chosen_aspect {
            self.view.chosen_aspect = persisted;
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
        if self.view.chosen_aspect != crop::FREE {
            self.choose_aspect(crop::FREE);
            return;
        }
        let Some(photo) = self.crop_frame() else {
            return;
        };
        let shown = crop::aspect_shown(self.core.document.edit.recipe().crop, photo.into());
        self.view.aspect = shown;
        self.view.chosen_aspect = crop::chosen_aspect(shown);
        self.fit_aspect();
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
        let Some(im) = self.core.document.full().cloned() else {
            return;
        };
        let (generation, _) = self.core.document.straighten.start();
        let id = self.core.document.load_id();
        let base = self.core.document.edit.recipe().clone();
        let analysed = base.clone();
        crate::app::task::spawn(
            self.core.tx.clone(),
            self.core.wake.clone(),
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
        if self.core.document.edit.recipe().straighten_pending()
            && !self.core.document.straighten.is_running()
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
        if generation != self.core.document.straighten.id() {
            return;
        }
        self.core.document.straighten.finish(generation);
        if analysed.straighten_pending() {
            self.pending_straighten_measured(analysed, result);
            return;
        }
        if crate::app::develop::upright::inputs(analysed)
            != crate::app::develop::upright::inputs(self.core.document.edit.recipe())
        {
            self.start_auto_straighten();
            return;
        }
        let angle = match result {
            Ok(Some(angle)) => angle,
            Ok(None) => {
                self.core
                    .messages
                    .warn("Auto straighten found no horizon or verticals to level");
                return;
            }
            Err(e) => {
                self.core.messages.fail(e);
                return;
            }
        };
        // A drag still under way is recorded first, so undoing it keeps the angle.
        if self.core.document.edit.history().in_gesture() {
            self.finish_gesture();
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
        self.core.document.edit.store_analysis(&mut store);
        // A Before copied from the edit before the measurement arrived.
        if let Some(before) = &mut self.core.document.before {
            store(before, false);
        }
        // Only the photo as shown speaks in the top bar.
        if shown && measured.is_none() {
            self.core.messages.warn(failure.unwrap_or_else(|| {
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
