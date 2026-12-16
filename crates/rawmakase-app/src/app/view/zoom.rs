//! Window-free zoom, pan and glide state shared by Develop and the Library's
//! Loupe.
use crate::app::image_buffer::Rect2;
use crate::catalog::PhotoId;

/// The closest zoom the slider and Cmd+= reach: 1600%, or twice Fit for a photo
/// tiny beside the view; and the farthest the slider and Cmd+- reach below Fit:
/// 6.25%, or half Fit for a huge photo that fits even smaller.
const MAX_LEVEL: f32 = 16.;
pub const MIN_LEVEL: f32 = 1. / 16.;

/// The farthest zoom out for a photo that fits at `fit`; the slider's start.
pub fn min_level(fit: f32) -> f32 {
    MIN_LEVEL.min(fit / 2.)
}

/// The closest zoom for a photo that fits at `fit`; the slider's end.
pub fn max_level(fit: f32) -> f32 {
    MAX_LEVEL.max(fit * 2.)
}

/// How much more than the view a 1:1 region renders on each side, as a
/// fraction of the view's width and height.
const REGION_MARGIN: f32 = 0.25;
/// The longest edge a region with its margin renders at: the texture size
/// every GPU supports (wgpu's default limit).
const REGION_EDGE: u32 = 8192;
/// Cmd+= and Cmd+- zoom by this factor, half a doubling, so each press looks like
/// the same step whatever the level.
const STEP: f32 = std::f32::consts::SQRT_2;

/// The zoom levels the slider's menu offers besides Fit, as Lightroom's
/// Navigator menu does. 6.25%, 12.5% and 25% are below Fit for most photos,
/// leaving room around the frame.
pub const PRESETS: [(f32, &str); 9] = [
    (0.0625, "6.25%"),
    (0.125, "12.5%"),
    (0.25, "25%"),
    (0.5, "50%"),
    (1., "100%"),
    (2., "200%"),
    (4., "400%"),
    (8., "800%"),
    (16., "1600%"),
];

/// The level one zoom step in (`up`) or out from `current` reaches, for a photo
/// that fits at `fit`; 0 is Fit. A step across 100% or Fit stops there, going
/// either way; from Fit itself, zooming out steps below it, down to
/// `min_level(fit)`.
pub fn stepped(current: f32, fit: f32, up: bool) -> f32 {
    const NEAR: f32 = 1e-3;
    let next = if up { current * STEP } else { current / STEP };
    let at_100 = if up {
        current < 1. - NEAR && next > 1. + NEAR
    } else {
        current > 1. + NEAR && next < 1. - NEAR
    };
    let below_fit = current < fit * (1. - NEAR);
    let above_fit = current > fit * (1. + NEAR);
    let at_fit = if up {
        below_fit && next >= fit * (1. - NEAR)
    } else {
        above_fit && next <= fit * (1. + NEAR)
    };
    // A step reaching both stops at the nearer one it moves to: going in, the
    // lower; going out, the higher.
    let fit_first = if up { fit < 1. } else { fit > 1. };
    match (at_100, at_fit) {
        (true, true) => return if fit_first { 0. } else { 1. },
        (true, false) => return 1.,
        (false, true) => return 0.,
        (false, false) => {}
    }
    // At a limit, a step stays put rather than going the other way.
    let next = next.clamp(min_level(fit), max_level(fit));
    if (up && next < current) || (!up && next > current) {
        current
    } else {
        next
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zoom {
    /// Zoomed rather than fitted.
    pub on: bool,
    /// Screen pixels per image pixel when zoomed (1 = 100%), and the level a
    /// click or Z toggles to from Fit.
    pub level: f32,
    /// The centre of the view, as a fraction of the photo's width and height.
    pub pan: [f32; 2],
    /// The click-to-zoom level to restore on returning to Fit after pinching or
    /// stepping or dragging below Fit, so pinching back out near Fit or
    /// `Cmd+-` then `Cmd+=` does not hijack click-to-zoom or overwrite the
    /// saved session level.
    return_level: Option<f32>,
}

impl Default for Zoom {
    fn default() -> Self {
        Self {
            on: false,
            level: 1.,
            pan: [0.5, 0.5],
            return_level: None,
        }
    }
}

impl Zoom {
    /// Fitted, with `level` from the session as the level a click zooms to:
    /// 100% when there is none, and within the levels a step reaches.
    pub fn from_session(level: Option<f32>) -> Self {
        let level = level
            .filter(|l| l.is_finite() && *l > 0.)
            .map_or(1., |l| l.clamp(MIN_LEVEL, MAX_LEVEL));
        Self {
            level,
            ..Self::default()
        }
    }
    /// The click-to-zoom level kept in the session: the restored level while
    /// zoomed by a pinch or temporarily stepped or dragged below Fit,
    /// otherwise [`Self::level`].
    pub fn saved_level(&self) -> f32 {
        self.return_level.unwrap_or(self.level)
    }
    /// Screen rectangle of a whole photo of `size` image pixels laid out in `area`:
    /// fitted in Fit, otherwise `level` screen pixels per image pixel around `pan`,
    /// centred when smaller than `area`. `ppp` is pixels per point.
    ///
    /// A photo larger than the view fits at the size its Fit render comes out at
    /// ([`crate::develop::quality::fit_size`]), with its corner on a whole screen
    /// pixel, so the render is drawn one texel to one pixel. Off by a fraction of a
    /// pixel in place or size, it would be softened throughout, as linear filtering
    /// averages neighbouring pixels.
    pub fn photo_rect(&self, area: Rect2, size: [f32; 2], ppp: f32) -> Rect2 {
        if !self.on {
            let k = (area.width() / size[0]).min(area.height() / size[1]);
            // A photo no larger than the view is scaled up to fill it.
            let reduced = ppp > 0. && k * ppp < 1.;
            if !reduced {
                return Rect2::from_center_size(area.center(), [size[0] * k, size[1] * k]);
            }
            let (w, h) = crate::develop::quality::fit_size(
                size[0].round() as u32,
                size[1].round() as u32,
                [(area.width() * ppp) as u32, (area.height() * ppp) as u32],
            );
            let drawn = [w as f32 / ppp, h as f32 / ppp];
            let center = area.center();
            let snap = |v: f32| (v * ppp).round() / ppp;
            let min = [
                snap(center[0] - drawn[0] / 2.),
                snap(center[1] - drawn[1] / 2.),
            ];
            return Rect2::from_min_size(min, drawn);
        }
        let scale = self.level / ppp;
        let size = [size[0] * scale, size[1] * scale];
        let place = |pan: f32, lo: f32, len: f32, size: f32| {
            if size <= len {
                lo + (len - size) / 2.
            } else {
                (lo + len / 2. - pan * size).clamp(lo + len - size, lo)
            }
        };
        let min = [
            place(self.pan[0], area.left(), area.width(), size[0]),
            place(self.pan[1], area.top(), area.height(), size[1]),
        ];
        Rect2::from_min_size(min, size)
    }
    /// The part of a photo `size` image pixels in view, as fractions `[x, y, w,
    /// h]` of it, in a view `viewport` pixels in size: placed as `photo_rect`
    /// places it, at any level. None at Fit, or when all of it shows.
    pub fn shown(&self, viewport: [f32; 2], size: [f32; 2]) -> Option<[f32; 4]> {
        if !self.on {
            return None;
        }
        let drawn = [size[0] * self.level, size[1] * self.level];
        let part = |pan: f32, len: f32, drawn: f32| {
            let w = (len / drawn).min(1.);
            ((pan - w / 2.).clamp(0., 1. - w), w)
        };
        let (x, w) = part(self.pan[0], viewport[0], drawn[0]);
        let (y, h) = part(self.pan[1], viewport[1], drawn[1]);
        (w < 1. || h < 1.).then_some([x, y, w, h])
    }
    /// The 1:1 region `[x, y, w, h]` of a photo `width` × `height` image pixels
    /// that a view `viewport` pixels in size shows when zoomed to 100% or more;
    /// None below 100%, where the whole photo is rendered at the zoomed size.
    pub fn region(&self, viewport: [f32; 2], width: u32, height: u32) -> Option<[u32; 4]> {
        if !self.on || self.level < 1. {
            return None;
        }
        let z = self.level;
        let w = ((viewport[0] / z).ceil() as u32).clamp(1, width);
        let h = ((viewport[1] / z).ceil() as u32).clamp(1, height);
        let x = (self.pan[0] * width as f32 - w as f32 / 2.)
            .round()
            .clamp(0., (width - w) as f32) as u32;
        let y = (self.pan[1] * height as f32 - h as f32 / 2.)
            .round()
            .clamp(0., (height - h) as f32) as u32;
        Some([x, y, w, h])
    }
    /// The 1:1 region to render for a view `viewport` pixels in size, as
    /// [`Self::region`] but with a margin around it, so a drag moves pixels
    /// already rendered instead of rendering on every frame: on a GPU that is
    /// not much faster than the frames, that work held back the frames shown.
    /// `last`, the region last asked for, is kept while it still covers the
    /// view and is no larger than a new one would be.
    pub fn render_region(
        &self,
        viewport: [f32; 2],
        width: u32,
        height: u32,
        last: Option<[u32; 4]>,
    ) -> Option<[u32; 4]> {
        let [x, y, w, h] = self.region(viewport, width, height)?;
        let grow = |at: u32, len: u32, total: u32| {
            let margin = (len as f32 * REGION_MARGIN).round() as u32;
            let grown = (len + 2 * margin).min(REGION_EDGE.max(len)).min(total);
            let start = (at + len / 2).saturating_sub(grown / 2).min(total - grown);
            (start, grown)
        };
        let (gx, gw) = grow(x, w, width);
        let (gy, gh) = grow(y, h, height);
        let covers = |[lx, ly, lw, lh]: [u32; 4]| {
            lx <= x
                && ly <= y
                && lx + lw >= x + w
                && ly + lh >= y + h
                && lx + lw <= width
                && ly + lh <= height
                && lw <= gw
                && lh <= gh
        };
        Some(last.filter(|l| covers(*l)).unwrap_or([gx, gy, gw, gh]))
    }
    /// Lightroom's click on the photo: from Fit, zooms keeping `pos` (on the
    /// photo drawn at `rect` in `area`, `size` image pixels) under the pointer;
    /// zoomed, back to Fit (restoring any transient return level).
    pub fn toggle_at(&mut self, pos: [f32; 2], rect: Rect2, area: Rect2, size: [f32; 2], ppp: f32) {
        if self.on {
            self.fit();
        } else {
            let rect_size = rect.size();
            let point = [
                (pos[0] - rect.min[0]) / rect_size[0],
                (pos[1] - rect.min[1]) / rect_size[1],
            ];
            let scale = self.level / ppp;
            let size = [size[0] * scale, size[1] * scale];
            let origin = [pos[0] - point[0] * size[0], pos[1] - point[1] * size[1]];
            let center = area.center();
            let pan = [
                (center[0] - origin[0]) / size[0],
                (center[1] - origin[1]) / size[1],
            ];
            self.pan = [pan[0].clamp(0., 1.), pan[1].clamp(0., 1.)];
            self.on = true;
        }
    }
    /// Moves the photo `delta` points, as a hand drag or a two-finger scroll
    /// moves it, when it is drawn `drawn` points in size in a view `area`
    /// points in size. The pan stops where the photo's edge meets the view's,
    /// so moving back moves the photo at once; along a side the photo fits,
    /// it stays centred.
    pub fn pan_by(&mut self, delta: [f32; 2], drawn: [f32; 2], area: [f32; 2]) {
        for d in 0..2 {
            if !drawn[d].is_finite()
                || drawn[d] <= 0.
                || !area[d].is_finite()
                || !delta[d].is_finite()
            {
                continue;
            }
            let half = (area[d].max(0.) / drawn[d] / 2.).min(0.5);
            self.pan[d] = (self.pan[d] - delta[d] / drawn[d]).clamp(half, 1. - half);
        }
    }
    /// A pinch by `factor` (above 1 spreads) with the pointer at `pos`: zooms
    /// from the level `rect` is drawn at, keeping the point of the photo
    /// under the pointer there. `rect` is where the photo of `size` image
    /// pixels is drawn in `area` now; `fit` is the level it fits at. Goes as
    /// close and as far out as the slider, past Fit, so the photo can be seen
    /// small, from afar. Preserves the prior click-to-zoom level across every
    /// pinch level so returning to Fit restores it. Returns whether the zoom
    /// changed.
    #[allow(clippy::too_many_arguments)]
    pub fn pinch(
        &mut self,
        factor: f32,
        pos: [f32; 2],
        rect: Rect2,
        area: Rect2,
        size: [f32; 2],
        ppp: f32,
        fit: f32,
    ) -> bool {
        let rect_size = rect.size();
        if !factor.is_finite()
            || factor <= 0.
            || !ppp.is_finite()
            || ppp <= 0.
            || !fit.is_finite()
            || fit <= 0.
            || !pos[0].is_finite()
            || !pos[1].is_finite()
            || !size[0].is_finite()
            || !size[1].is_finite()
            || size[0] <= 0.
            || size[1] <= 0.
            || !rect_size[0].is_finite()
            || !rect_size[1].is_finite()
            || rect_size[0] <= 0.
            || rect_size[1] <= 0.
        {
            return false;
        }
        // The level shown, from the size the photo is drawn at: while a zoom
        // still glides there, not the level it glides to.
        let current = rect_size[0] * ppp / size[0];
        if !current.is_finite() || current <= 0. {
            return false;
        }
        let level = (current * factor).clamp(min_level(fit), max_level(fit));
        let target = if self.on { self.level } else { fit };
        let same = |a: f32, b: f32| (a - b).abs() <= a * 1e-6;
        // Nothing to do only where the zoom already shows, and is to stay,
        // at this level: at a limit, a glide away from it just begun still
        // gives way to the pinch.
        if !level.is_finite() || (same(level, current) && same(level, target)) {
            return false;
        }
        let point = [
            (pos[0] - rect.min[0]) / rect_size[0],
            (pos[1] - rect.min[1]) / rect_size[1],
        ];
        // Keep the prior click-to-zoom level across every pinch level so
        // pinching back out near Fit never leaves click-to-zoom / Z stuck
        // there or overwrites the saved session level.
        self.return_level.get_or_insert(self.level);
        self.on = true;
        self.level = level;
        let scale = level / ppp;
        let drawn = [size[0] * scale, size[1] * scale];
        let origin = [pos[0] - point[0] * drawn[0], pos[1] - point[1] * drawn[1]];
        let center = area.center();
        self.pan = [
            (center[0] - origin[0]) / drawn[0],
            (center[1] - origin[1]) / drawn[1],
        ];
        self.pan_by([0., 0.], drawn, area.size());
        true
    }
    /// Returns to Fit, restoring the prior click-to-zoom level when this zoom
    /// was entered by a pinch or by stepping or dragging below Fit.
    pub fn fit(&mut self) {
        self.on = false;
        if let Some(level) = self.return_level.take() {
            self.level = level;
        }
    }
    /// Returns to Fit with `level` as the click-to-zoom level. A double-click
    /// on the zoom slider fits, but its first click has already moved the zoom
    /// and made that spot the click-to-zoom level; this puts back the level
    /// from before it, as Fit from the level menu would have kept it.
    pub fn fit_keeping(&mut self, level: f32) {
        self.on = false;
        self.level = level;
        self.return_level = None;
    }
    /// Sets an explicit level (menu pick, `Cmd+0`, `Cmd+1`); 0 fits.
    pub fn set(&mut self, level: f32) {
        if level <= 0. {
            self.fit();
        } else {
            self.on = true;
            self.level = level;
            self.return_level = None;
        }
    }
    /// Sets a level chosen by stepping (`Cmd+-`/`Cmd+=`) or dragging the slider.
    /// Going below `fit` remembers the prior click-to-zoom level so returning to
    /// Fit restores it instead of making a below-Fit step the click target.
    pub fn set_transient(&mut self, level: f32, fit: f32) {
        if level <= 0. {
            self.fit();
        } else if level < fit * (1. - 1e-3) {
            self.return_level.get_or_insert(self.level);
            self.on = true;
            self.level = level;
        } else {
            self.set(level);
        }
    }
}

/// A minimap click or drag moving the view: the pan eases to where it points
/// instead of jumping there. A point on the minimap is twenty or more on the
/// photo, so a mouse reporting whole points, and frames that get no motion
/// between others that get several, would move the photo in uneven leaps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glide {
    target: [f32; 2],
    /// The pan this glide last set: anything else moving it (a hand drag)
    /// ends the glide.
    at: [f32; 2],
    /// The photo it pans. Moving on keeps the zoom and pan, so the next photo
    /// would otherwise glide on to a point chosen on this one.
    photo: Option<PhotoId>,
}

impl Glide {
    /// The time constant of the ease, in seconds.
    const TAU: f32 = 0.05;
    pub fn to(target: [f32; 2], from: [f32; 2], photo: Option<PhotoId>) -> Self {
        Self {
            target,
            at: from,
            photo,
        }
    }
    /// Where the view is going, as a fraction of the photo's width and height.
    pub fn target(&self) -> [f32; 2] {
        self.target
    }
    /// Moves `zoom`'s pan on `photo` `dt` seconds further towards the target.
    /// Returns whether it has further to go; not once something else moved the
    /// pan, or on another photo.
    pub fn step(&mut self, zoom: &mut Zoom, photo: Option<PhotoId>, dt: f32) -> bool {
        const NEAR: f32 = 1e-5;
        let moved = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs().max((a[1] - b[1]).abs());
        if !zoom.on || photo != self.photo || moved(zoom.pan, self.at) > NEAR {
            return false;
        }
        let k = 1. - (-dt.max(0.) / Self::TAU).exp();
        let pan = [0, 1].map(|i| zoom.pan[i] + (self.target[i] - zoom.pan[i]) * k);
        // Within a tenth of a pixel of a photo 10,000 pixels across.
        let arrived = moved(pan, self.target) < 1e-5;
        zoom.pan = if arrived { self.target } else { pan };
        self.at = zoom.pan;
        !arrived
    }
}

/// A level chosen on the zoom slider; 0 is Fit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ZoomChoice {
    /// Dragged or stepped: the photo follows at once, as an eased zoom would
    /// trail behind every move of the knob.
    Moved(f32),
    /// Picked from the level's menu: eased, as the zoom keys are.
    Picked(f32),
    /// Double-clicked: Fit, eased, with this click-to-zoom level put back from
    /// before the double-click's first click moved it (see [`Zoom::fit_keeping`]).
    Refit(f32),
}

impl ZoomChoice {
    pub fn level(self) -> f32 {
        match self {
            Self::Moved(l) | Self::Picked(l) => l,
            Self::Refit(_) => 0.,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pinch goes as far out as a step does and back in past Fit, and,
    /// fitted, out from there; the click-to-zoom level is preserved across
    /// every pinch level (including ending just above Fit) and restored on
    /// returning to Fit.
    #[test]
    fn a_pinch_goes_where_steps_go() {
        let area = Rect2::from_min_size([0., 0.], [200., 200.]);
        let size = [400., 400.];
        let fit = 0.5;
        let mut zoom = Zoom::from_session(Some(2.));
        zoom.set_transient(0.25, fit);
        let rect = zoom.photo_rect(area, size, 1.);
        assert!(zoom.pinch(0.01, [100., 100.], rect, area, size, 1., fit));
        assert!(zoom.on);
        assert_eq!(zoom.level, min_level(fit));
        assert_eq!(zoom.saved_level(), 2.);
        // Out of the photo's middle, it stays in the middle.
        assert_eq!(zoom.pan, [0.5, 0.5]);
        let rect = zoom.photo_rect(area, size, 1.);
        assert!(zoom.pinch(64., [100., 100.], rect, area, size, 1., fit));
        assert!((zoom.level - 4.).abs() < 1e-4, "{}", zoom.level);
        assert_eq!(zoom.saved_level(), 2.);
        let rect = zoom.photo_rect(area, size, 1.);
        assert!(zoom.pinch(0.01, [100., 100.], rect, area, size, 1., fit));
        assert!(zoom.on);
        assert_eq!(zoom.level, min_level(fit));
        // Returning to Fit restores the original click-to-zoom level.
        zoom.fit();
        assert_eq!(zoom.level, 2.);
        // Fitted, a pinch in and back out to just above Fit still keeps the
        // original click-to-zoom level instead of overwriting it.
        let rect = zoom.photo_rect(area, size, 1.);
        assert!(zoom.pinch(3., [100., 100.], rect, area, size, 1., fit));
        let rect = zoom.photo_rect(area, size, 1.);
        assert!(zoom.pinch(0.52 / 1.5, [100., 100.], rect, area, size, 1., fit));
        assert!(zoom.on && zoom.level > fit && zoom.level < 0.55);
        assert_eq!(zoom.saved_level(), 2.);
        zoom.fit();
        assert_eq!(zoom.level, 2.);
        // Fitted, a pinch out shrinks the photo below Fit, keeping that level.
        let rect = zoom.photo_rect(area, size, 1.);
        assert!(zoom.pinch(0.5, [100., 100.], rect, area, size, 1., fit));
        assert!(zoom.on);
        assert!((zoom.level - 0.25).abs() < 1e-4, "{}", zoom.level);
        assert_eq!(zoom.saved_level(), 2.);
        zoom.fit();
        assert_eq!(zoom.level, 2.);
    }

    /// Degenerate geometry or factors never poison pan with NaN or snap the
    /// zoom, and a no-op pinch while already at Fit stays at Fit.
    #[test]
    fn pan_by_and_pinch_ignore_degenerate_inputs_and_noop_pinch_at_fit() {
        let area = Rect2::from_min_size([0., 0.], [200., 200.]);
        let size = [400., 400.];
        let fit = 0.5;
        let mut zoom = Zoom {
            on: true,
            level: 1.,
            pan: [0.4, 0.6],
            ..Zoom::default()
        };
        zoom.pan_by([0., 0.], [0., 400.], [200., 200.]);
        zoom.pan_by([10., 10.], [-100., f32::NAN], [200., 200.]);
        zoom.pan_by([10., f32::NAN], [400., 400.], [-20., f32::NAN]);
        assert!(zoom.pan[0].is_finite() && (0. ..=1.).contains(&zoom.pan[0]));
        assert!(zoom.pan[1].is_finite() && (0. ..=1.).contains(&zoom.pan[1]));

        let mut fitted = Zoom::from_session(Some(2.));
        let rect = fitted.photo_rect(area, size, 1.);
        for bad_factor in [0., -2., f32::NAN, f32::INFINITY] {
            let before = fitted;
            assert!(!fitted.pinch(bad_factor, [100., 100.], rect, area, size, 1., fit));
            assert_eq!(fitted, before);
        }
        let zero_rect = Rect2::from_min_size([0., 0.], [0., 0.]);
        let before = fitted;
        assert!(!fitted.pinch(2., [100., 100.], zero_rect, area, size, 1., fit));
        assert_eq!(fitted, before);
        // Already at Fit with no glide active: a factor of 1 leaves Fit alone.
        assert!(!fitted.pinch(1., [100., 100.], rect, area, size, 1., fit));
        assert!(!fitted.on);
        assert_eq!(fitted, before);
    }

    /// A minimap drag eases the view to where it points, frame by frame, and
    /// gives way to anything else moving it.
    #[test]
    fn a_glide_eases_the_pan_to_its_target_and_gives_way() {
        let mut zoom = Zoom {
            on: true,
            ..Zoom::default()
        };
        let photo = Some(PhotoId(1));
        let mut glide = Glide::to([0.7, 0.3], zoom.pan, photo);
        assert!(glide.step(&mut zoom, photo, 1. / 60.));
        let first = zoom.pan;
        assert!(first[0] > 0.5 && first[0] < 0.7 && first[1] < 0.5 && first[1] > 0.3);
        // It arrives in well under half a second.
        let mut frames = 1;
        while glide.step(&mut zoom, photo, 1. / 60.) {
            frames += 1;
            assert!(frames < 30, "still gliding: {:?}", zoom.pan);
        }
        assert_eq!(zoom.pan, [0.7, 0.3]);
        // A hand drag mid-glide ends it where the hand put the view.
        let mut glide = Glide::to([0.2, 0.2], zoom.pan, photo);
        glide.step(&mut zoom, photo, 1. / 60.);
        zoom.pan = [0.6, 0.6];
        assert!(!glide.step(&mut zoom, photo, 1. / 60.));
        assert_eq!(zoom.pan, [0.6, 0.6]);
        // As does going back to Fit.
        let mut glide = Glide::to([0.2, 0.2], zoom.pan, photo);
        zoom.on = false;
        assert!(!glide.step(&mut zoom, photo, 1. / 60.));
        // And moving on to another photo, which keeps the zoom and pan.
        zoom.on = true;
        let pan = zoom.pan;
        let mut glide = Glide::to([0.2, 0.2], pan, photo);
        assert!(!glide.step(&mut zoom, Some(PhotoId(2)), 1. / 60.));
        assert_eq!(zoom.pan, pan);
    }

    /// A 1:1 region renders with a margin around the view, kept while a drag
    /// stays within it and rendered again once the view leaves it; never past
    /// the photo or the largest texture a GPU takes.
    #[test]
    fn a_region_renders_with_a_margin_a_drag_stays_within() {
        let mut zoom = Zoom {
            on: true,
            ..Zoom::default()
        };
        let view = [1000., 600.];
        let region = |zoom: &Zoom, last| zoom.render_region(view, 6000, 4000, last);
        let first = region(&zoom, None).unwrap();
        assert_eq!(first, [2250, 1550, 1500, 900]);
        // A drag of 200 pixels stays within the margin of 250.
        zoom.pan[0] += 200. / 6000.;
        assert_eq!(region(&zoom, Some(first)), Some(first));
        // One of 300 leaves it: a new region around the view.
        zoom.pan[0] = 0.5 + 300. / 6000.;
        assert_eq!(region(&zoom, Some(first)), Some([2550, 1550, 1500, 900]));
        // A region rendered at a lower zoom, larger than one at this zoom
        // needs, is not kept.
        zoom.pan = [0.5, 0.5];
        zoom.level = 2.;
        assert_eq!(region(&zoom, Some(first)), Some([2625, 1775, 750, 450]));
        // At a corner the margin stays on the photo.
        zoom.level = 1.;
        zoom.pan = [0., 1.];
        assert_eq!(region(&zoom, None), Some([0, 3100, 1500, 900]));
        // A view almost as large as the GPU's largest texture gets what margin
        // fits, and one larger than the photo the whole photo.
        let wide = zoom.render_region([7000., 600.], 20000, 4000, None);
        assert_eq!(wide.map(|r| r[2]), Some(8192));
        let all = zoom.render_region([7000., 5000.], 6000, 4000, None);
        assert_eq!(all, Some([0, 0, 6000, 4000]));
    }

    /// The part of the photo in view, wherever the zoom is: below 100% too, when
    /// the photo is larger than the view; none when it all shows.
    #[test]
    fn the_part_in_view_is_known_at_any_zoom() {
        let photo = [6000., 4000.];
        let view = [1200., 800.];
        let half = Zoom {
            on: true,
            level: 0.5,
            ..Zoom::default()
        };
        let [x, y, w, h] = half.shown(view, photo).expect("a part in view");
        assert!((w - 0.4).abs() < 1e-5 && (h - 0.4).abs() < 1e-5);
        assert!((x - 0.3).abs() < 1e-5 && (y - 0.3).abs() < 1e-5);
        // Panned to a corner, it stops at the photo's edge.
        let corner = Zoom {
            pan: [0., 1.],
            ..half
        };
        let [x, y, ..] = corner.shown(view, photo).unwrap();
        assert!(x.abs() < 1e-5 && (y - 0.6).abs() < 1e-5);
        // At Fit, or zoomed out until it all shows, there is nothing to outline.
        assert_eq!(Zoom::default().shown(view, photo), None);
        let small = Zoom { level: 0.1, ..half };
        assert_eq!(small.shown(view, photo), None);
    }
}
