//! The Crop tool apart from whatever draws it, as in Lightroom's Crop &
//! Straighten (docs/transform.md#crop-and-straighten): what a press takes, the
//! crop a drag makes (a handle moves its sides; with Alt, Option on a Mac, the
//! opposite sides move the other way, so the crop resizes about its centre; with
//! Shift a free crop keeps its ratio), the angle and crop a drag outside the crop
//! makes as it turns the photo, the aspect presets and the ratio they lock,
//! fitting a crop to that ratio, and X's swap between portrait and landscape.
//!
//! Frames and units, as each function names its own:
//!
//! - A crop is `[left, top, right, bottom]` in 0–1 coordinates of the
//!   straightened photo, as [`Recipe::crop`] stores it. Its smallest width and
//!   height are [`Recipe::MIN_CROP_SIZE`].
//! - An offset `d` is `[x, y]` in fractions of the straightened photo's width and
//!   height.
//! - The photo's size, `photo`, is the straightened photo's width and height in
//!   any unit (pixels, or points as drawn), which a crop's 0–1 coordinates span.
//! - A crop on screen is `[left, top, right, bottom]` in the front end's own
//!   units, y down, as are the pointer's positions and movements.
//!
//! An aspect in the menu's values is the photo's own ratio (negative,
//! [`ORIGINAL`]), unlocked ([`FREE`]) or a ratio, long side over short in the
//! photo's own orientation (positive; its reciprocal stands for the other
//! orientation, after X). The ratio a gesture keeps is another number: the
//! crop's width over its height in 0–1 coordinates, from [`constraint`].
//!
//! [`Recipe::crop`]: rawmakase_model::model::recipe::Recipe::crop
//! [`Recipe::MIN_CROP_SIZE`]: rawmakase_model::model::recipe::Recipe::MIN_CROP_SIZE
use rawmakase_model::model::image_frame::straighten_zoom;
use rawmakase_model::model::params::STRAIGHTEN_LIMIT;
use rawmakase_model::model::recipe::Recipe;

/// The smallest width and height a crop may have.
const MIN_SIZE: f32 = Recipe::MIN_CROP_SIZE;

/// The smallest half width or height a crop resized about its centre is given: just over
/// half of [`Recipe::MIN_CROP_SIZE`], so rounding the centre's two sides apart never
/// leaves less.
const MIN_HALF: f32 = 0.00501;

/// One of the crop's eight handles: which side it moves across and which up or down,
/// −1 for left or top, 1 for right or bottom, 0 for neither (the middle of a side).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Handle {
    x: i8,
    y: i8,
}

impl Handle {
    /// The four corners, then the four sides, in the order the viewport draws them.
    pub const ALL: [Handle; 8] = [
        Handle { x: -1, y: -1 },
        Handle { x: 1, y: -1 },
        Handle { x: 1, y: 1 },
        Handle { x: -1, y: 1 },
        Handle { x: -1, y: 0 },
        Handle { x: 1, y: 0 },
        Handle { x: 0, y: -1 },
        Handle { x: 0, y: 1 },
    ];

    /// The handle that moves the side `x` across (−1 the left, 1 the right, 0 neither)
    /// and `y` up or down (−1 the top, 1 the bottom, 0 neither): one of the eight, or
    /// `None` for any other pair, the middle of the crop among them.
    pub fn new(x: i8, y: i8) -> Option<Handle> {
        Self::ALL.into_iter().find(|h| h.x == x && h.y == y)
    }

    /// The side it moves across: −1 the left, 1 the right, 0 neither.
    pub fn x(self) -> i8 {
        self.x
    }
    /// The side it moves up or down: −1 the top, 1 the bottom, 0 neither.
    pub fn y(self) -> i8 {
        self.y
    }

    /// Where the handle is drawn on `crop`, a crop on screen.
    pub fn on(self, crop: [f32; 4]) -> [f32; 2] {
        let at = |side: i8, min: f32, max: f32| match side {
            -1 => min,
            1 => max,
            _ => (min + max) / 2.,
        };
        [at(self.x, crop[0], crop[2]), at(self.y, crop[1], crop[3])]
    }

    /// The handle a press at `p` takes on `crop`, a crop on screen: the nearest, closer
    /// than `reach`, in the same units. `None` moves the whole crop.
    pub fn pressed(crop: [f32; 4], p: [f32; 2], reach: f32) -> Option<Handle> {
        Self::ALL
            .into_iter()
            .map(|h| {
                let on = h.on(crop);
                (h, (on[0] - p[0]).hypot(on[1] - p[1]))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .filter(|(_, d)| *d < reach)
            .map(|(h, _)| h)
    }

    /// The side a press at `p` takes anywhere along it on `crop`, a crop on screen:
    /// the nearest side closer than `reach`, in the same units, between its corners.
    fn side_pressed(crop: [f32; 4], p: [f32; 2], reach: f32) -> Option<Handle> {
        let [left, top, right, bottom] = crop;
        let across = (top..=bottom).contains(&p[1]);
        let down = (left..=right).contains(&p[0]);
        [
            (Handle { x: -1, y: 0 }, across, (p[0] - left).abs()),
            (Handle { x: 1, y: 0 }, across, (p[0] - right).abs()),
            (Handle { x: 0, y: -1 }, down, (p[1] - top).abs()),
            (Handle { x: 0, y: 1 }, down, (p[1] - bottom).abs()),
        ]
        .into_iter()
        .filter(|&(_, along, d)| along && d < reach)
        .min_by(|a, b| a.2.total_cmp(&b.2))
        .map(|(h, ..)| h)
    }
}

/// What a press on the Crop tool's photo takes, as Lightroom's pointer shows it: a
/// handle, the whole crop, or the photo to turn it (Straighten).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grip {
    /// A corner or a side, which resizes the crop.
    Handle(Handle),
    /// Inside the crop, away from its handles and sides: moves the whole crop.
    Move,
    /// Outside the crop, away from its handles and sides: turns the photo.
    Turn,
}

impl Grip {
    /// What a press at `p` takes on `crop`, a crop on screen: the nearest handle
    /// closer than `reach` ([`Handle::pressed`]), else a side anywhere along it
    /// closer than `edge`, else the whole crop inside it, or the photo's angle
    /// outside it. `reach` and `edge` are in the crop's units.
    pub fn pressed(crop: [f32; 4], p: [f32; 2], reach: f32, edge: f32) -> Grip {
        if let Some(h) =
            Handle::pressed(crop, p, reach).or_else(|| Handle::side_pressed(crop, p, edge))
        {
            return Grip::Handle(h);
        }
        let inside = (crop[0]..=crop[2]).contains(&p[0]) && (crop[1]..=crop[3]).contains(&p[1]);
        if inside { Grip::Move } else { Grip::Turn }
    }

    /// The handle it takes, `None` for the whole crop or its angle.
    pub fn handle(self) -> Option<Handle> {
        match self {
            Grip::Handle(h) => Some(h),
            Grip::Move | Grip::Turn => None,
        }
    }
}

/// A drag on the crop, from the press to the release. Pressing or releasing Alt or Shift
/// while it is held starts a new part of the drag from the crop as it is then, so the
/// crop does not jump and what the earlier part did stays.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CropDrag {
    /// The crop when this part of the drag began.
    start: [f32; 4],
    /// The handle pressed, or `None` when the drag moves the whole crop.
    handle: Option<Handle>,
    /// How far the pointer had moved from the press when this part began, in the
    /// pointer's units.
    from: [f32; 2],
    /// Whether this part resizes the crop about its centre (Alt held). Moving the whole
    /// crop ignores Alt.
    about_centre: bool,
    /// Whether this part keeps the ratio the crop had when it began, though the aspect
    /// is unlocked (Shift held), as Lightroom does. Moving the whole crop ignores Shift.
    keep_ratio: bool,
    /// How far the pointer had moved from the press at the last frame, which made the
    /// crop a new part starts from.
    moved: [f32; 2],
}

impl CropDrag {
    /// A drag pressed on `handle` of the crop `crop`, with Alt (`about_centre`) and
    /// Shift (`keep_ratio`) held or not.
    pub fn new(
        crop: [f32; 4],
        handle: Option<Handle>,
        about_centre: bool,
        keep_ratio: bool,
    ) -> Self {
        CropDrag {
            start: crop,
            handle,
            from: [0., 0.],
            about_centre: about_centre && handle.is_some(),
            keep_ratio: keep_ratio && handle.is_some(),
            moved: [0., 0.],
        }
    }

    /// The handle the drag holds, or `None` when it moves the whole crop.
    pub fn handle(&self) -> Option<Handle> {
        self.handle
    }

    /// Follows Alt and Shift as they are now, the pointer `moved` from the press, with
    /// the crop at `crop`, as the last frame's pointer made it. When either changes, the
    /// next part of the drag starts from that crop and that pointer, so this frame's
    /// movement still counts. The caller passes Shift as up while the aspect is locked,
    /// where it does nothing.
    pub fn follow_modifiers(&mut self, alt: bool, shift: bool, crop: [f32; 4], moved: [f32; 2]) {
        let next = CropDrag {
            from: self.moved,
            moved,
            ..CropDrag::new(crop, self.handle, alt, shift)
        };
        if (next.about_centre, next.keep_ratio) != (self.about_centre, self.keep_ratio) {
            *self = next;
        } else {
            self.moved = moved;
        }
    }

    /// The crop this drag makes with the pointer `moved` from the press, on a photo
    /// drawn `size` across, in the pointer's units, with the aspect locked to `ratio`
    /// ([`constraint`]) or free (`None`). Shift held on a free crop locks it to the
    /// ratio it had when this part of the drag began. With Alt held a handle resizes
    /// the crop about its centre; locked, it resizes from the opposite corner or side;
    /// else its sides move, or the whole crop does, and the result is fitted to the
    /// ratio. Each side is at least [`Recipe::MIN_CROP_SIZE`], so
    /// [`Recipe::validate`] takes it.
    ///
    /// `size` must be above zero both ways: a photo drawn with no size gives a crop
    /// that is not numbers.
    pub fn crop(&self, moved: [f32; 2], size: [f32; 2], ratio: Option<f32>) -> [f32; 4] {
        let d = [
            (moved[0] - self.from[0]) / size[0],
            (moved[1] - self.from[1]) / size[1],
        ];
        let photo_aspect = size[0] / size[1];
        let s = self.start;
        let ratio = ratio.or_else(|| {
            self.keep_ratio
                .then(|| (s[2] - s[0]) / (s[3] - s[1]))
                .filter(|r| r.is_finite() && *r > 0.)
        });
        let crop = match (self.handle, ratio) {
            (Some(handle), _) if self.about_centre => {
                resize_about_centre(self.start, handle, d, ratio, photo_aspect)
            }
            (Some(handle), Some(ratio)) => {
                resize_locked(self.start, handle, d, ratio, photo_aspect)
            }
            _ => {
                let crop = drag_sides(self.start, self.handle, d);
                ratio.and_then(|r| fit(crop, r)).unwrap_or(crop)
            }
        };
        at_least_minimum(crop)
    }
}

/// `crop` fitted to `ratio` (its width over its height in 0–1 coordinates) about its
/// centre, the larger side shrinking, at no less than [`Recipe::MIN_CROP_SIZE`]
/// either way, so [`Recipe::validate`] takes it. `None` when it is already at the
/// ratio and valid, so it stays exactly as it is: rounding would otherwise nudge an
/// uncropped photo's crop off the whole frame.
pub fn fit(crop: [f32; 4], ratio: f32) -> Option<[f32; 4]> {
    let c = crop;
    let cx = (c[0] + c[2]) / 2.;
    let cy = (c[1] + c[3]) / 2.;
    let mut w = c[2] - c[0];
    let mut h = c[3] - c[1];
    if (w / h / ratio - 1.).abs() < 1e-5 && w >= MIN_SIZE && h >= MIN_SIZE {
        return None;
    }
    if w / h > ratio {
        w = h * ratio;
    } else {
        h = w / ratio;
    }
    let w = w.max(MIN_SIZE);
    let h = h.max(MIN_SIZE);
    Some(at_least_minimum([
        cx - w / 2.,
        cy - h / 2.,
        cx + w / 2.,
        cy + h / 2.,
    ]))
}

/// `crop` with each side at least [`Recipe::MIN_CROP_SIZE`], as [`Recipe::validate`]
/// requires. A side the rules held to the minimum and then placed can round a hair
/// under it, and one they shrank can fall below; such a side becomes the minimum
/// about its middle, on the photo. A side already as long is left exactly as it is.
/// Unlike the XMP reader's `at_least_minimum`, which widens only a side up to 1e-4
/// short and keeps its low edge where it is, this takes a side short by any amount.
fn at_least_minimum(crop: [f32; 4]) -> [f32; 4] {
    let [left, top, right, bottom] = crop;
    let (left, right) = side_at_least_minimum(left, right);
    let (top, bottom) = side_at_least_minimum(top, bottom);
    [left, top, right, bottom]
}

/// One side of [`at_least_minimum`], from `lo` to `hi`.
fn side_at_least_minimum(lo: f32, hi: f32) -> (f32, f32) {
    // NaN is left as it is, for the caller to refuse.
    if hi - lo >= MIN_SIZE || (hi - lo).is_nan() {
        return (lo, hi);
    }
    let mid = ((lo + hi) / 2.).clamp(MIN_SIZE / 2., 1. - MIN_SIZE / 2.);
    let (mut lo, mut hi) = ((mid - MIN_SIZE / 2.).max(0.), (mid + MIN_SIZE / 2.).min(1.));
    // Placing it can still round it a few units in the last place short.
    while hi - lo < MIN_SIZE {
        if hi < 1. {
            hi = hi.next_up();
        } else {
            lo = lo.next_down();
        }
    }
    (lo, hi)
}

/// The crop `start` with `handle`'s sides moved by `d`, or the whole crop moved by `d`
/// within the photo when no handle is held. Each side stops [`MIN_SIZE`] short of the one
/// opposite. The caller then fits the result to the aspect when it is locked.
fn drag_sides(start: [f32; 4], handle: Option<Handle>, d: [f32; 2]) -> [f32; 4] {
    let mut c = start;
    match handle {
        Some(h) => {
            match h.x {
                -1 => c[0] += d[0],
                1 => c[2] += d[0],
                _ => {}
            }
            match h.y {
                -1 => c[1] += d[1],
                1 => c[3] += d[1],
                _ => {}
            }
        }
        None => {
            // A crop read from Lightroom can reach past 0–1 (`xmp/crop.rs`), even on both
            // sides, where these bounds would cross and `clamp` would panic.
            let dx = d[0].clamp((-c[0]).min(0.), (1. - c[2]).max(0.));
            let dy = d[1].clamp((-c[1]).min(0.), (1. - c[3]).max(0.));
            c[0] += dx;
            c[2] += dx;
            c[1] += dy;
            c[3] += dy;
            // A move keeps the crop's size, so the sides' limits below don't apply.
            return c;
        }
    }
    c[0] = c[0].clamp(0., start[2].clamp(MIN_SIZE, 1.) - MIN_SIZE);
    c[1] = c[1].clamp(0., start[3].clamp(MIN_SIZE, 1.) - MIN_SIZE);
    c[2] = c[2].clamp(c[0] + MIN_SIZE, 1.);
    c[3] = c[3].clamp(c[1] + MIN_SIZE, 1.);
    c
}

/// The crop `start` locked to `ratio` ([`constraint`]) and resized by dragging
/// `handle` by `d`, as Lightroom does: the opposite corner, or the opposite side,
/// stays where it is. A side sets its own dimension and the other follows about its
/// middle, moving over to the room on the other side once it meets the photo's edge;
/// a corner takes the size nearest the pointer, measured on the photo as
/// shown, whose width over height is `photo_aspect`. The crop stops at the photo's
/// edge and at its smallest size, and one with no locked size that fits is left as
/// it is.
fn resize_locked(
    start: [f32; 4],
    handle: Handle,
    d: [f32; 2],
    ratio: f32,
    photo_aspect: f32,
) -> [f32; 4] {
    // A crop read from Lightroom can reach past 0–1 (`xmp/crop.rs`); it resizes from the
    // part inside the photo.
    let inside = start.map(|v| v.clamp(0., 1.));
    // Along each axis, the fixed point the crop grows from and the room it has there: the
    // opposite side, or the middle when the handle moves neither side of that axis, which
    // has the whole photo.
    let axis = |side: i8, min: f32, max: f32| match side {
        -1 => (max, max),
        1 => (min, 1. - min),
        _ => ((min + max) / 2., 1.),
    };
    let (ax, room_w) = axis(handle.x, inside[0], inside[2]);
    let (ay, room_h) = axis(handle.y, inside[1], inside[3]);
    let want_w = inside[2] - inside[0] + f32::from(handle.x) * d[0];
    let want_h = inside[3] - inside[1] + f32::from(handle.y) * d[1];
    // The height; the width is `ratio` times it.
    let t = match (handle.x, handle.y) {
        (_, 0) => want_w / ratio,
        (0, _) => want_h,
        _ => {
            // The size along the locked diagonal nearest the pointer, in units of the
            // photo's height so both directions count alike on screen.
            let (dx, dy) = (ratio * photo_aspect, 1.);
            (want_w * photo_aspect * dx + want_h * dy) / (dx * dx + dy * dy)
        }
    };
    let smallest = MIN_SIZE.max(MIN_SIZE / ratio) + 1e-5;
    let largest = room_h.min(room_w / ratio);
    // NaN (a degenerate photo or ratio) counts as no room too.
    if smallest
        .partial_cmp(&largest)
        .is_none_or(std::cmp::Ordering::is_gt)
    {
        return start;
    }
    let h = t.clamp(smallest, largest);
    let w = ratio * h;
    let span = |side: i8, from: f32, size: f32| match side {
        -1 => ((from - size).max(0.), from),
        1 => (from, (from + size).min(1.)),
        // About the middle, moved back inside where it meets the photo's edge.
        _ => {
            let low = (from - size / 2.).clamp(0., (1. - size).max(0.));
            (low, (low + size).min(1.))
        }
    };
    let (left, right) = span(handle.x, ax, w);
    let (top, bottom) = span(handle.y, ay, h);
    [left, top, right, bottom]
}

/// The crop `start` resized about its centre, as Alt-dragging `handle` by `d` does: the
/// handle's sides move by `d` and the opposite ones by as much the other way. The centre
/// never moves, so the crop stops where its nearest side meets the photo's edge, and
/// at its smallest size.
///
/// `ratio` is the locked aspect ([`constraint`]): the crop's
/// width over its height in 0–1 coordinates, `None` while unlocked. Locked, a side sets
/// its own dimension and the other follows; a corner takes the size nearest the pointer,
/// measured on the photo as shown, whose width over height is `photo_aspect`. A crop
/// whose centre leaves it no locked size that fits is left as it is, rather than moved or
/// changed in ratio.
fn resize_about_centre(
    start: [f32; 4],
    handle: Handle,
    d: [f32; 2],
    ratio: Option<f32>,
    photo_aspect: f32,
) -> [f32; 4] {
    let cx = (start[0] + start[2]) / 2.;
    let cy = (start[1] + start[3]) / 2.;
    let half_w = (start[2] - start[0]) / 2.;
    let half_h = (start[3] - start[1]) / 2.;
    // The half sizes the pointer asks for.
    let want_w = half_w + f32::from(handle.x) * d[0];
    let want_h = half_h + f32::from(handle.y) * d[1];
    let room_w = cx.min(1. - cx);
    let room_h = cy.min(1. - cy);
    let (w, h) = match ratio {
        None => {
            // A dimension the handle doesn't move, or one with no room to resize in,
            // stays as it is.
            let fit = |moves: bool, want: f32, room: f32, now: f32| {
                if !moves || room < MIN_HALF {
                    now
                } else {
                    want.clamp(MIN_HALF, room)
                }
            };
            (
                fit(handle.x != 0, want_w, room_w, half_w),
                fit(handle.y != 0, want_h, room_h, half_h),
            )
        }
        Some(ratio) => {
            // The half height; the half width is `ratio` times it.
            let t = match (handle.x, handle.y) {
                (_, 0) => want_w / ratio,
                (0, _) => want_h,
                _ => {
                    // The size along the locked diagonal nearest the pointer, in units of
                    // the photo's height so both directions count alike on screen.
                    let (ax, ay) = (ratio * photo_aspect, 1.);
                    (want_w * photo_aspect * ax + want_h * ay) / (ax * ax + ay * ay)
                }
            };
            let smallest = MIN_HALF.max(MIN_HALF / ratio);
            let largest = room_h.min(room_w / ratio);
            // NaN (a degenerate photo or ratio) counts as no room too.
            if smallest
                .partial_cmp(&largest)
                .is_none_or(std::cmp::Ordering::is_gt)
            {
                return start;
            }
            let t = t.clamp(smallest, largest);
            (ratio * t, t)
        }
    };
    let mut c = [
        (cx - w).max(0.),
        (cy - h).max(0.),
        (cx + w).min(1.),
        (cy + h).min(1.),
    ];
    // Sides a free crop doesn't resize keep their exact values, not ones rounded through
    // the centre.
    if ratio.is_none() {
        if w == half_w {
            (c[0], c[2]) = (start[0], start[2]);
        }
        if h == half_h {
            (c[1], c[3]) = (start[1], start[3]);
        }
    }
    c
}

/// The crop with its width and height swapped (X), as large as fits on the photo and
/// centred where it was. `photo` is the straightened photo's width and height, which
/// the crop's 0–1 coordinates span. Each side is at least [`Recipe::MIN_CROP_SIZE`]:
/// a sliver too long to turn whole keeps the minimum rather than its ratio.
pub fn swap_orientation(crop: [f32; 4], photo: [f32; 2]) -> [f32; 4] {
    let (cx, cy) = ((crop[0] + crop[2]) / 2., (crop[1] + crop[3]) / 2.);
    // Width and height in pixels, swapped, then shrunk to fit the photo.
    let (w, h) = (
        (crop[3] - crop[1]) * photo[1],
        (crop[2] - crop[0]) * photo[0],
    );
    let k = (photo[0] / w).min(photo[1] / h).min(1.);
    // Shrunk to the photo, a side can round a hair past it, where centring it would
    // have no room: it is the photo's.
    let (w, h) = ((w * k / photo[0]).min(1.), (h * k / photo[1]).min(1.));
    let cx = cx.clamp(w / 2., 1. - w / 2.);
    let cy = cy.clamp(h / 2., 1. - h / 2.);
    at_least_minimum([cx - w / 2., cy - h / 2., cx + w / 2., cy + h / 2.])
}

/// A drag outside the crop that turns the photo (Straighten), as in Lightroom, from
/// the press to the release. The angle follows the pointer around the photo's centre,
/// where Straighten turns it, and the crop follows the photo: the part of the photo at
/// its centre stays there and it keeps its size on the photo, shrinking about its
/// centre only where the turned photo has no room for it.
///
/// Each frame works from the press, so turning back to where it began gives back the
/// angle and crop it began with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CropTurn {
    /// The crop and Straighten angle, in degrees, when the drag began.
    crop: [f32; 4],
    angle: f32,
    /// Where Straighten turns the photo about, in the pointer's units.
    pivot: [f32; 2],
    /// The pointer's last direction from the pivot, in radians clockwise from level
    /// with y down, once it has been at least [`Self::STILL`] from the pivot, and how
    /// far it has turned since the press, held so the angle stays within Straighten's
    /// limits.
    last: Option<f32>,
    turned: f32,
}

impl CropTurn {
    /// The pointer nearer the pivot than this, in its units, turns nothing: its
    /// direction there is mostly noise.
    const STILL: f32 = 2.;

    /// A turn pressed at `press`, with the crop at `crop` and Straighten at `angle`
    /// degrees, the photo turning about `pivot`, in the pointer's units.
    pub fn new(crop: [f32; 4], angle: f32, pivot: [f32; 2], press: [f32; 2]) -> Self {
        let (dx, dy) = (press[0] - pivot[0], press[1] - pivot[1]);
        CropTurn {
            crop,
            angle,
            pivot,
            last: (dx.hypot(dy) >= Self::STILL).then(|| dy.atan2(dx)),
            turned: 0.,
        }
    }

    /// Where the photo turns about, in the pointer's units.
    pub fn pivot(&self) -> [f32; 2] {
        self.pivot
    }

    /// Follows the pointer to `p`, and returns the Straighten angle, in degrees within
    /// [`STRAIGHTEN_LIMIT`], and the crop on a photo `photo` across (the straightened
    /// photo's width and height, any unit) that it makes. Going round past the limit
    /// turns no further, and coming back turns back at once.
    pub fn follow(&mut self, p: [f32; 2], photo: [f32; 2]) -> (f32, [f32; 4]) {
        let (dx, dy) = (p[0] - self.pivot[0], p[1] - self.pivot[1]);
        if dx.hypot(dy) >= Self::STILL {
            let now = dy.atan2(dx);
            if let Some(last) = self.last {
                let step = (now - last + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
                    - std::f32::consts::PI;
                let limit = STRAIGHTEN_LIMIT.to_radians();
                let start = self.angle.to_radians();
                self.turned = (self.turned + step).clamp(-limit - start, limit - start);
            }
            self.last = Some(now);
        }
        let angle =
            (self.angle + self.turned.to_degrees()).clamp(-STRAIGHTEN_LIMIT, STRAIGHTEN_LIMIT);
        (angle, turned_crop(self.crop, self.angle, angle, photo))
    }
}

/// Where the point of the photo at `p` (0–1 of the straightened frame, `photo` across,
/// any unit) with Straighten at `from` degrees is with Straighten at `to` instead.
/// Straighten draws a point of the photo, in pixels from its centre, at
/// zoom · R(angle) · that from the frame's centre ([`straighten_zoom`]), R turning
/// clockwise with y down. A point near the frame's edge can land outside 0–1.
pub fn turned_point(p: [f32; 2], from: f32, to: f32, photo: [f32; 2]) -> [f32; 2] {
    let k = straighten_zoom(to, photo) / straighten_zoom(from, photo);
    let (s, c) = (to - from).to_radians().sin_cos();
    let (x, y) = ((p[0] - 0.5) * photo[0], (p[1] - 0.5) * photo[1]);
    [
        k * (c * x - s * y) / photo[0] + 0.5,
        k * (s * x + c * y) / photo[1] + 0.5,
    ]
}

/// `crop`, on a photo Straighten turned by `from` degrees, on the same part of the
/// photo turned by `to` degrees instead: its centre stays on the same point of the
/// photo and its size on the photo stays the same, so it grows or shrinks in 0–1
/// coordinates with Straighten's enlargement. Where that leaves no room, it shrinks
/// about its centre to fit the photo, keeping its ratio; only a crop held at its
/// smallest, or whose centre has left the photo, moves back onto it. A side held to
/// [`Recipe::MIN_CROP_SIZE`] grows the other alike, so the ratio stays where it can.
/// `photo` is the straightened photo's width and height, which the crop's 0–1
/// coordinates span. A crop reaching past the photo (`xmp/crop.rs`) is left as it is,
/// as Straighten's slider leaves it.
pub fn turned_crop(crop: [f32; 4], from: f32, to: f32, photo: [f32; 2]) -> [f32; 4] {
    if from == to || !crop.iter().all(|v| (0. ..=1.).contains(v)) {
        return crop;
    }
    let k = straighten_zoom(to, photo) / straighten_zoom(from, photo);
    let centre = [(crop[0] + crop[2]) / 2., (crop[1] + crop[3]) / 2.];
    let [cx, cy] = turned_point(centre, from, to, photo);
    // The same size on the photo, at least the smallest crop either way, both sides
    // grown alike so the ratio stays.
    let (w, h) = (k * (crop[2] - crop[0]), k * (crop[3] - crop[1]));
    let grow = (MIN_SIZE / w).max(MIN_SIZE / h).max(1.);
    let (w, h) = (w * grow, h * grow);
    // Shrunk evenly about its centre where the photo has no room for it, but never
    // below the smallest crop; only then does the centre move, back onto the photo.
    let (cx, cy) = (cx.clamp(0., 1.), cy.clamp(0., 1.));
    let room = (2. * cx.min(1. - cx) / w)
        .min(2. * cy.min(1. - cy) / h)
        .min(1.)
        .max((MIN_SIZE / w).max(MIN_SIZE / h));
    let (w, h) = ((w * room).min(1.), (h * room).min(1.));
    let cx = cx.clamp(w / 2., 1. - w / 2.);
    let cy = cy.clamp(h / 2., 1. - h / 2.);
    at_least_minimum([cx - w / 2., cy - h / 2., cx + w / 2., cy + h / 2.])
}

/// The aspect locked to the photo's own ratio, in the menu's values: Original. This is
/// the one the presets and this module give. [`constraint`] and [`swapped_aspect`]
/// read any negative aspect as Original; names and keys match only this one.
pub const ORIGINAL: f32 = -1.;
/// The aspect left unlocked, in the menu's values: Free.
pub const FREE: f32 = 0.;

/// The crop's aspect presets in the menu's order, as `(aspect, name, key)`: the
/// aspect in the menu's values, long side over short; the menu's name; and its
/// stable name for a front end's saved preferences, which stays the same across
/// versions.
pub const ASPECTS: [(f32, &str, &str); 9] = [
    (ORIGINAL, "Original", "original"),
    (FREE, "Free", "free"),
    (1., "1 x 1", "1x1"),
    (1.25, "4 x 5", "4x5"),
    (1.4, "5 x 7", "5x7"),
    (1.5, "2 x 3", "2x3"),
    (4. / 3., "3 x 4", "3x4"),
    (16. / 9., "16 x 9", "16x9"),
    (65. / 24., "65 x 24 (XPan)", "65x24"),
];

/// The aspect menu's name for `aspect`: a preset either way round (X swaps them),
/// Original or Free, or Custom.
pub fn aspect_name(aspect: f32) -> &'static str {
    let near = |a: f32, b: f32| (a - b).abs() < 1e-4;
    ASPECTS
        .iter()
        .find(|(a, ..)| near(*a, aspect) || (*a > 0. && near(1. / *a, aspect)))
        .map_or("Custom", |(_, name, _)| *name)
}
/// The saved preferences' name for `aspect`, when it is one of the presets exactly as
/// [`ASPECTS`] gives it. `None` for any other value, a preset the other way round (after
/// X) or a Custom ratio among them: the front end chooses what to save for those.
pub fn aspect_key(aspect: f32) -> Option<&'static str> {
    ASPECTS
        .iter()
        .find(|(a, ..)| *a == aspect)
        .map(|(.., key)| *key)
}
/// The preset saved preferences name `key`, as [`aspect_key`] names it; `None` for a
/// name this version does not know.
pub fn aspect_from_key(key: &str) -> Option<f32> {
    ASPECTS.iter().find(|(.., k)| *k == key).map(|(a, ..)| *a)
}

/// The aspect preset value after X: presets are long side over short in the photo's
/// own orientation, and their reciprocal stands for the other one. The photo's own
/// ratio (negative) becomes the ratio of the swapped photo; Free stays Free. `photo`
/// is the straightened photo's width and height.
pub fn swapped_aspect(aspect: f32, photo: [f32; 2]) -> f32 {
    if aspect > 0. {
        1. / aspect
    } else if aspect < 0. {
        // As `constraint` reads a preset: for a portrait photo it is short over long.
        let ratio = photo[0] / photo[1];
        if photo[1] > photo[0] {
            ratio
        } else {
            1. / ratio
        }
    } else {
        aspect
    }
}

/// The aspect the Crop tool's menu names for `crop`, in the menu's values: Original
/// at the photo's own ratio, a preset either way round (X swaps them), or else the
/// crop's exact ratio, shown as Custom. `photo` is the straightened photo's width and
/// height, which the crop's 0–1 coordinates span. Presets are long side over short
/// for a landscape photo and short over long for a portrait one, as [`constraint`]
/// reads them.
pub fn aspect_shown(crop: [f32; 4], photo: [f32; 2]) -> f32 {
    let photo = photo[0] / photo[1];
    let ratio = (crop[2] - crop[0]) / (crop[3] - crop[1]) * photo;
    let aspect = if photo < 1. { 1. / ratio } else { ratio };
    let near = |a: f32, b: f32| (a / b - 1.).abs() < 0.005;
    if near(ratio, photo) {
        return ORIGINAL;
    }
    ASPECTS
        .iter()
        .map(|(a, ..)| *a)
        .filter(|a| *a > 0.)
        .flat_map(|a| [a, 1. / a])
        .find(|a| near(aspect, *a))
        .unwrap_or(aspect)
}

/// The ratio a crop locked to `aspect`, in the menu's values, keeps: its width over
/// its height in 0–1 coordinates on the straightened photo, `photo` across. `None`
/// for [`FREE`]. Presets are long side over short for a landscape photo and short
/// over long for a portrait one; Original is the photo's own ratio.
pub fn constraint(aspect: f32, photo: [f32; 2]) -> Option<f32> {
    if aspect == FREE {
        return None;
    }
    let aspect = if aspect < 0. {
        photo[0] / photo[1]
    } else if photo[1] > photo[0] {
        1. / aspect
    } else {
        aspect
    };
    Some(aspect * photo[1] / photo[0])
}

/// The aspect the padlock chooses for a crop the menu names `shown`
/// ([`aspect_shown`]): that preset, either way round, or Original for a Custom
/// ratio, which saved preferences have no name for.
pub fn chosen_aspect(shown: f32) -> f32 {
    ASPECTS
        .iter()
        .map(|(a, ..)| *a)
        .find(|a| *a == shown || (*a > 0. && 1. / *a == shown))
        .unwrap_or(ORIGINAL)
}

/// Validates an explicit normalized crop rectangle `[left, top, right, bottom]`
/// within the straightened photo (`0..=1`), with each side at least
/// [`Recipe::MIN_CROP_SIZE`].
pub fn validate_rect(rect: [f32; 4]) -> Result<[f32; 4], &'static str> {
    if !rect.iter().all(|v| v.is_finite() && (0. ..=1.).contains(v)) {
        return Err("Crop coordinates must be finite numbers in 0..=1");
    }
    if rect[2] - rect[0] < MIN_SIZE || rect[3] - rect[1] < MIN_SIZE {
        return Err("Crop width and height must each be at least 0.01");
    }
    Ok(rect)
}

/// Fits the largest crop rectangle of literal width-over-height `aspect` inside
/// the full straightened photo `photo` (`[width, height]`), centered at
/// `center` (`[0.5, 0.5]` by default). When `center` is near an edge, the
/// full-size fitted rectangle is clamped inside `0..=1` rather than shrunk.
///
/// Unlike [`constraint`], `aspect` is always literal width over height in the
/// photo's current orientation, so `148:100` is landscape and `100:148` is
/// portrait regardless of whether the photo is landscape or portrait.
pub fn fit_aspect_in_frame(
    aspect: f64,
    photo: [f32; 2],
    center: Option<[f32; 2]>,
) -> Result<[f32; 4], &'static str> {
    if !aspect.is_finite() || aspect <= 0. {
        return Err("Aspect ratio must be a finite positive number");
    }
    if !photo.iter().all(|v| v.is_finite() && *v > 0.) {
        return Err("Photo dimensions must be finite and positive");
    }
    let [cx, cy] = match center {
        Some(c) => {
            if !c.iter().all(|v| v.is_finite() && (0. ..=1.).contains(v)) {
                return Err("Crop center coordinates must be finite numbers in 0..=1");
            }
            [f64::from(c[0]), f64::from(c[1])]
        }
        None => [0.5, 0.5],
    };
    let norm_ratio = aspect * f64::from(photo[1]) / f64::from(photo[0]);
    if !norm_ratio.is_finite() || norm_ratio <= 0. {
        return Err("Aspect ratio must be a finite positive number");
    }
    let (w, h) = if (norm_ratio - 1.).abs() < 1e-6 {
        (1., 1.)
    } else if norm_ratio > 1. {
        (1., 1. / norm_ratio)
    } else {
        (norm_ratio, 1.)
    };
    if w < f64::from(MIN_SIZE) || h < f64::from(MIN_SIZE) {
        return Err("Aspect ratio is too extreme for the minimum crop size");
    }
    let span = |center: f64, size: f64| -> (f32, f32) {
        if size >= 1. {
            return (0., 1.);
        }
        let half = size / 2.;
        let c = center.clamp(half, 1. - half);
        let mut lo = (c - half).max(0.) as f32;
        let mut hi = (c + half).min(1.) as f32;
        // Rounding both endpoints to `f32` can lose 1–2 ULPs when `size` sits right at
        // `MIN_SIZE` (e.g. `0.505_f32 - 0.495_f32 < 0.01_f32`); widen outward to keep it.
        while hi - lo < MIN_SIZE {
            let can_up = hi < 1.;
            let can_down = lo > 0.;
            if can_up && (!can_down || f64::from(hi) - c <= c - f64::from(lo)) {
                hi = hi.next_up();
            } else if can_down {
                lo = lo.next_down();
            } else {
                break;
            }
        }
        (lo, hi)
    };
    let (left, right) = span(cx, w);
    let (top, bottom) = span(cy, h);
    validate_rect([left, top, right, bottom])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The desktop's reach for a handle, in points.
    const REACH: f32 = 25.;

    fn centre(c: [f32; 4]) -> (f32, f32) {
        ((c[0] + c[2]) / 2., (c[1] + c[3]) / 2.)
    }

    fn assert_near(a: f32, b: f32, what: &str) {
        assert!((a - b).abs() < 1e-5, "{what}: {a} is not {b}");
    }

    /// Lightroom's whole frame at 5° comes back wider than the enlarged frame on both
    /// sides. Dragging a side brings that crop inside 0–1 instead of panicking, and moving
    /// it keeps its size.
    #[test]
    fn a_crop_past_both_sides_drags_back_inside() {
        let start = [-0.03, 0.1, 1.03, 0.9];
        let handles = [Some(Handle { x: -1, y: 0 }), Some(Handle { x: 1, y: 0 })];
        for d in [[-2., 0.], [0.2, 0.], [2., 0.]] {
            for handle in handles {
                let c = drag_sides(start, handle, d);
                assert!(
                    c.iter().all(|v| (0. ..=1.).contains(v)) && c[2] - c[0] >= 0.0099,
                    "{handle:?} {d:?}: {c:?}"
                );
            }
            assert_eq!(drag_sides(start, None, d), start, "{d:?}");
        }
        let moved = drag_sides([0.1, 0.1, 0.3, 0.3], None, [0.5, 0.]);
        assert!((moved[2] - moved[0] - 0.2).abs() < 1e-6, "{moved:?}");
    }

    #[test]
    fn every_handle_resizes_a_free_crop_about_its_centre() {
        let start = [0.2, 0.3, 0.6, 0.7];
        for h in Handle::ALL {
            // Outwards by 0.05 across and down, as the handle points; then inwards.
            for out in [1., -1.] {
                let d = [f32::from(h.x) * 0.05 * out, f32::from(h.y) * 0.05 * out];
                let c = resize_about_centre(start, h, d, None, 1.5);
                let (cx, cy) = centre(c);
                assert_near(cx, 0.4, "centre x");
                assert_near(cy, 0.5, "centre y");
                let grow = 0.1 * out;
                let w = if h.x != 0 { 0.4 + grow } else { 0.4 };
                let h_ = if h.y != 0 { 0.4 + grow } else { 0.4 };
                assert_near(c[2] - c[0], w, &format!("{h:?} {out} width"));
                assert_near(c[3] - c[1], h_, &format!("{h:?} {out} height"));
            }
        }
    }

    #[test]
    fn a_locked_crop_resizes_from_the_opposite_corner_or_side() {
        // A square crop on a square photo, the top-left corner pulled in mostly across:
        // the bottom-right corner stays, and the size is the one nearest the pointer.
        let start = [0.2, 0.2, 0.8, 0.8];
        let c = resize_locked(start, Handle { x: -1, y: -1 }, [0.2, 0.], 1., 1.);
        assert_near(c[2], 0.8, "right");
        assert_near(c[3], 0.8, "bottom");
        assert_near(c[2] - c[0], 0.5, "width");
        assert_near(c[3] - c[1], 0.5, "height");
        // The right side out: the left stays, the height grows about its middle.
        let c = resize_locked(start, Handle { x: 1, y: 0 }, [0.1, 0.], 1., 1.);
        assert_eq!(c[0], 0.2);
        assert_near(c[2], 0.9, "right");
        assert_near(c[1], 0.15, "top");
        assert_near(c[3], 0.85, "bottom");
        // Out past the photo: the dimension with the least room stops both.
        let c = resize_locked(start, Handle { x: 1, y: 1 }, [0.5, 0.5], 1., 1.);
        assert_eq!(c, [0.2, 0.2, 1., 1.]);
        // In past the opposite corner: the smallest crop there, still valid.
        let c = resize_locked(start, Handle { x: 1, y: 1 }, [-0.9, -0.9], 1., 1.);
        assert_eq!([c[0], c[1]], [0.2, 0.2]);
        assert!(c[2] - c[0] >= 0.01 && c[3] - c[1] >= 0.01, "{c:?}");
    }

    /// A locked crop against the photo's top widens from its left side: the height it
    /// needs grows down, where there is room, and its middle moves with it. Against the
    /// right edge, its bottom side grows the width to the left. Either way it grows until
    /// it fills the photo's height or width.
    #[test]
    fn a_locked_side_against_the_photos_edge_grows_into_the_room_left() {
        let ratio = 2. / 3.;
        // At its ratio, 0.8 high, against the top and right edges.
        let start = [1. - 0.8 * ratio, 0., 1., 0.8];
        let c = resize_locked(start, Handle { x: -1, y: 0 }, [-0.1, 0.], ratio, 1.);
        assert_near(c[0], 1. - 0.8 * ratio - 0.1, "left");
        assert_near(c[2], 1., "right");
        assert_near(c[1], 0., "top");
        assert_near(c[3], (0.8 * ratio + 0.1) / ratio, "bottom");
        let c = resize_locked(start, Handle { x: 0, y: 1 }, [0., 0.15], ratio, 1.);
        assert_near(c[1], 0., "top");
        assert_near(c[3], 0.95, "bottom");
        assert_near(c[2], 1., "right");
        assert_near(c[0], 1. - 0.95 * ratio, "left");
        let c = resize_locked(start, Handle { x: -1, y: 0 }, [-0.9, 0.], ratio, 1.);
        assert_near(c[3] - c[1], 1., "the whole height");
        assert_near(c[2] - c[0], ratio, "its width");
    }

    #[test]
    fn a_locked_crop_past_the_photo_resizes_back_inside() {
        let c = resize_locked(
            [-0.03, 0.1, 1.03, 0.9],
            Handle { x: -1, y: 0 },
            [0.1, 0.],
            1.,
            1.,
        );
        assert!(c.iter().all(|v| (0. ..=1.).contains(v)), "{c:?}");
        assert_near((c[2] - c[0]) / (c[3] - c[1]), 1., "ratio");
    }

    #[test]
    fn a_handle_moved_across_the_axis_of_another_changes_nothing_there() {
        // A side dragged along itself: the right side dragged up and down.
        let start = [0.2, 0.3, 0.6, 0.7];
        let c = resize_about_centre(start, Handle { x: 1, y: 0 }, [0., 0.2], None, 1.);
        assert_eq!(c, start);
    }

    #[test]
    fn a_locked_crop_keeps_its_ratio_and_centre_from_every_handle() {
        // A 4 × 5 crop on a 3:2 photo: 0.8 / 1.5 wide for every 1 high in 0–1 terms.
        let ratio = 0.8 / 1.5;
        let start = [0.5 - 0.1 * ratio, 0.4, 0.5 + 0.1 * ratio, 0.6];
        for h in Handle::ALL {
            for out in [1., -1.] {
                let d = [f32::from(h.x) * 0.03 * out, f32::from(h.y) * 0.03 * out];
                let c = resize_about_centre(start, h, d, Some(ratio), 1.5);
                let (cx, cy) = centre(c);
                assert_near(cx, 0.5, "centre x");
                assert_near(cy, 0.5, "centre y");
                assert_near(
                    (c[2] - c[0]) / (c[3] - c[1]),
                    ratio,
                    &format!("{h:?} {out} ratio"),
                );
                let grew = c[3] - c[1] > 0.2;
                assert_eq!(grew, out > 0., "{h:?} {out}: {c:?}");
            }
        }
        // A side sets its own dimension: the bottom down by 0.05 is 0.1 taller.
        let c = resize_about_centre(start, Handle { x: 0, y: 1 }, [0., 0.05], Some(ratio), 1.5);
        assert_near(c[3] - c[1], 0.3, "height from the bottom");
        let c = resize_about_centre(start, Handle { x: 1, y: 0 }, [0.05, 0.], Some(ratio), 1.5);
        assert_near(c[2] - c[0], 0.2 * ratio + 0.1, "width from the right");
    }

    #[test]
    fn a_locked_corner_takes_the_size_nearest_the_pointer_on_screen() {
        // A square crop on a square photo: the corner pulled right only grows the crop
        // by half as much each way, the nearest point on the diagonal.
        let start = [0.4, 0.4, 0.6, 0.6];
        let c = resize_about_centre(start, Handle { x: 1, y: 1 }, [0.1, 0.], Some(1.), 1.);
        assert_near(c[2] - c[0], 0.3, "width");
        assert_near(c[3] - c[1], 0.3, "height");
        // On a 2:1 photo, 0.1 of the width is twice as far on screen as 0.1 of the
        // height: the same square in 0–1 terms (2:1 on screen) grows more from a pull
        // across than from one down.
        let across = resize_about_centre(start, Handle { x: 1, y: 1 }, [0.1, 0.], Some(1.), 2.);
        let down = resize_about_centre(start, Handle { x: 1, y: 1 }, [0., 0.1], Some(1.), 2.);
        assert!(
            across[2] - across[0] > down[2] - down[0],
            "{across:?} {down:?}"
        );
    }

    #[test]
    fn a_crop_resized_about_its_centre_stops_at_the_photo_and_at_its_smallest() {
        let start = [0.1, 0.3, 0.5, 0.7];
        // Out past the left edge: the centre at 0.3 leaves 0.3 each way.
        let c = resize_about_centre(start, Handle { x: 1, y: 0 }, [0.5, 0.], None, 1.5);
        assert_near(c[0], 0., "left");
        assert_near(c[2], 0.6, "right");
        // In past the centre: the smallest crop, still about it, and valid.
        let c = resize_about_centre(start, Handle { x: -1, y: -1 }, [0.5, 0.5], None, 1.5);
        assert_near(centre(c).0, 0.3, "centre x");
        assert_near(centre(c).1, 0.5, "centre y");
        assert!(c[2] - c[0] >= 0.01 && c[3] - c[1] >= 0.01, "{c:?}");
        // Locked, the dimension with the least room stops both.
        let c = resize_about_centre(start, Handle { x: 1, y: 1 }, [0.5, 0.5], Some(1.), 1.);
        assert_near(c[2] - c[0], 0.6, "width");
        assert_near(c[3] - c[1], 0.6, "height");
        assert_near(c[0], 0., "left");
    }

    #[test]
    fn a_locked_crop_with_no_room_about_its_centre_is_left_as_it_is() {
        // A 0.01-wide sliver at the photo's very edge, locked to a wide ratio: any
        // height the ratio allows there is too narrow to be a crop.
        let start = [0., 0.3, 0.01, 0.7];
        let c = resize_about_centre(start, Handle { x: 0, y: 1 }, [0., 0.1], Some(10.), 1.);
        assert_eq!(c, start);
    }

    /// Near the photo's edge a turned crop shrinks about the point it stays on rather
    /// than sliding off it (Codex review: [0.7, 0.55, 0.9, 0.75] turned by 45° on a
    /// square photo was centred at 0.86 instead of 0.95 down).
    #[test]
    fn a_turned_crop_near_the_edge_shrinks_about_its_centre() {
        let c = turned_crop([0.7, 0.55, 0.9, 0.75], 0., 45., [1000., 1000.]);
        assert_near(centre(c).0, 0.65, "x");
        assert_near(centre(c).1, 0.95, "y");
        assert_near(c[3], 1., "against the bottom");
        assert_near(c[2] - c[0], c[3] - c[1], "still square");
    }

    /// A crop turned down to its smallest grows both ways, keeping its ratio (Codex
    /// review: a 0.01 × 0.5 crop turned from 45° to 0° kept only its width).
    #[test]
    fn a_turned_crop_at_its_smallest_keeps_its_ratio() {
        let start = [0., 0.25, 0.01, 0.75];
        let c = turned_crop(start, 45., 0., [1000., 1000.]);
        assert!(valid(c), "{c:?}");
        assert_near((c[2] - c[0]) / (c[3] - c[1]), 0.02, "ratio");
    }

    /// A new part of the drag carries on from the pointer as it was when the last crop
    /// was made, so the movement in the frame Alt or Shift changes is not lost (Codex
    /// review).
    #[test]
    fn a_modifier_changed_mid_drag_keeps_that_frames_movement() {
        let start = [0.2, 0.2, 0.6, 0.6];
        let size = [400., 400.];
        let mut drag = CropDrag::new(start, Handle::new(1, 0), false, false);
        drag.follow_modifiers(false, false, start, [40., 0.]);
        let c = drag.crop([40., 0.], size, None);
        assert_near(c[2], 0.7, "first frame");
        drag.follow_modifiers(true, false, c, [80., 0.]);
        let c = drag.crop([80., 0.], size, None);
        assert_near(
            c[2] - c[0],
            0.7,
            "the second frame's 0.1 each way, about the centre",
        );
        assert_near(c[2], 0.8, "right");
    }

    #[test]
    fn alt_pressed_or_released_starts_the_next_part_from_the_crop_as_it_is() {
        let mut drag = CropDrag::new(
            [0.2, 0.2, 0.6, 0.6],
            Some(Handle { x: 1, y: 0 }),
            false,
            false,
        );
        drag.follow_modifiers(false, false, [0.2, 0.2, 0.7, 0.6], [30., 0.]);
        assert_eq!(drag.start, [0.2, 0.2, 0.6, 0.6], "no change, no new part");
        drag.follow_modifiers(true, false, [0.2, 0.2, 0.7, 0.6], [30., 0.]);
        assert_eq!(
            drag,
            CropDrag {
                start: [0.2, 0.2, 0.7, 0.6],
                handle: Some(Handle { x: 1, y: 0 }),
                from: [30., 0.],
                about_centre: true,
                keep_ratio: false,
                moved: [30., 0.],
            }
        );
        // Moving the whole crop ignores Alt.
        let mut drag = CropDrag::new([0.2, 0.2, 0.6, 0.6], None, true, false);
        assert!(!drag.about_centre);
        drag.follow_modifiers(true, false, [0.3, 0.2, 0.7, 0.6], [30., 0.]);
        assert_eq!(drag.from, [0., 0.]);
    }

    #[test]
    fn a_crop_is_fitted_to_its_ratio_about_its_centre() {
        // Wider than 1:1: the width shrinks, the centre stays.
        let c = fit([0.1, 0.2, 0.9, 0.6], 1.).expect("changed");
        assert_near(c[2] - c[0], 0.4, "width");
        assert_near(c[3] - c[1], 0.4, "height");
        assert_near(centre(c).0, 0.5, "centre x");
        assert_near(centre(c).1, 0.4, "centre y");
        // Taller: the height shrinks.
        let c = fit([0.4, 0.1, 0.6, 0.9], 0.5).expect("changed");
        assert_near(c[3] - c[1], 0.4, "height");
        assert_near(centre(c).1, 0.5, "centre y");
        // Already at the ratio: left exactly as it is.
        assert_eq!(fit([0., 0., 1., 1.], 1.), None);
        // Never below the smallest crop.
        let c = fit([0.5, 0.5, 0.505, 0.9], 10.).expect("changed");
        assert!(c[2] - c[0] >= 0.0099 && c[3] - c[1] >= 0.0099, "{c:?}");
    }

    /// The drag's crop takes the pointer from where this part of the drag began, in
    /// fractions of the photo as drawn, and picks the rule by Alt and the lock.
    #[test]
    fn a_drag_picks_its_rule_by_alt_and_the_lock() {
        let start = [0.2, 0.3, 0.6, 0.7];
        let size = [400., 200.];
        let right = Some(Handle { x: 1, y: 0 });
        let moved = [40., 0.];
        let d = [0.1, 0.];
        // Free: the side moves.
        let drag = CropDrag::new(start, right, false, false);
        assert_eq!(drag.crop(moved, size, None), drag_sides(start, right, d));
        // Locked: from the opposite side.
        assert_eq!(
            drag.crop(moved, size, Some(1.)),
            resize_locked(start, Handle { x: 1, y: 0 }, d, 1., 2.)
        );
        // Alt: about the centre, locked or not.
        let drag = CropDrag::new(start, right, true, false);
        for ratio in [None, Some(1.)] {
            assert_eq!(
                drag.crop(moved, size, ratio),
                resize_about_centre(start, Handle { x: 1, y: 0 }, d, ratio, 2.)
            );
        }
        // A later part of the drag starts from where the pointer was at the frame
        // before, which made the crop it starts from.
        let mut drag = CropDrag::new(start, right, false, false);
        drag.follow_modifiers(false, false, start, [20., 0.]);
        let then = drag.crop([20., 0.], size, None);
        drag.follow_modifiers(true, false, then, [60., 0.]);
        assert_eq!(
            drag.crop([60., 0.], size, None),
            resize_about_centre(then, Handle { x: 1, y: 0 }, d, None, 2.)
        );
        let mut drag = CropDrag::new(start, right, false, false);
        drag.follow_modifiers(true, false, start, [40., 0.]);
        assert_eq!(
            drag.crop([40., 0.], size, None),
            resize_about_centre(start, Handle { x: 1, y: 0 }, d, None, 2.)
        );
        // The whole crop moved while locked is fitted to the ratio.
        let drag = CropDrag::new(start, None, false, false);
        let moved_crop = drag_sides(start, None, d);
        assert_eq!(
            drag.crop(moved, size, Some(0.5)),
            fit(moved_crop, 0.5).expect("changed")
        );
    }

    #[test]
    fn a_handle_is_named_by_its_sides() {
        for h in Handle::ALL {
            assert_eq!(Handle::new(h.x(), h.y()), Some(h));
        }
        assert_eq!(Handle::new(1, -1), Some(Handle { x: 1, y: -1 }));
        for (x, y) in [(0, 0), (2, 0), (-1, -2), (i8::MIN, 1)] {
            assert_eq!(Handle::new(x, y), None, "{x} {y}");
        }
    }

    /// Whether `Recipe::validate` takes `crop`.
    fn valid(crop: [f32; 4]) -> bool {
        Recipe {
            crop,
            ..Default::default()
        }
        .validate()
        .is_ok()
    }

    /// Each rule holds a side to the minimum and then places it, where rounding can
    /// leave it a hair under, or shrinks it below; the edit would then fail to save.
    #[test]
    fn crops_the_rules_make_pass_validation() {
        // The bottom dragged past the top.
        let drag = CropDrag::new([0.25, 0.4, 0.75, 0.6], Handle::new(0, 1), false, false);
        let c = drag.crop([0., -400.], [400., 400.], None);
        assert!(valid(c), "drag: {c:?}");
        // A sliver fitted to a square.
        let c = fit([0.1, 0.1, 0.105, 0.3], 1.).expect("changed");
        assert!(valid(c), "fit: {c:?}");
        // Swapped slivers: shrunk to fit, or as narrow as the minimum.
        for (crop, photo) in [
            ([0.25, 0.5, 0.75, 0.515], [6048., 4024.]),
            ([0., 0.495, 1., 0.506], [6000., 4000.]),
        ] {
            assert!(valid(crop), "{crop:?}");
            let c = swap_orientation(crop, photo);
            assert!(valid(c), "swap {crop:?} on {photo:?}: {c:?}");
            assert!(c.iter().all(|v| (0. ..=1.).contains(v)), "{c:?}");
        }
    }

    /// Over many valid crops, photos, drags and ratios, every crop the rules make is
    /// one the edit can save, and those the photo held stay on it.
    #[test]
    fn every_crop_the_rules_make_passes_validation() {
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut u = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 40) as f32 / (1u64 << 24) as f32
        };
        let on_photo = |c: [f32; 4]| c.iter().all(|v| (0. ..=1.).contains(v));
        let mut tried = 0;
        while tried < 200_000 {
            // Crops from slivers at the minimum to the whole photo.
            let size = |u: f32| if u < 0.3 { 0.01 + u * 0.01 } else { u };
            let (w, h) = (size(u()), size(u()));
            let (l, t) = ((1. - w) * u(), (1. - h) * u());
            let start = [l, t, l + w, t + h];
            if !valid(start) || !on_photo(start) {
                continue;
            }
            tried += 1;
            let photo = [100. + 9000. * u(), 100. + 9000. * u()];
            let ratio = match (u() * 3.) as u32 {
                0 => None,
                1 => Some(ASPECTS[2 + (u() * 7.) as usize % 7].0),
                _ => Some(0.1 + 9.9 * u()),
            };
            let handle = Handle::ALL.get((u() * 9.) as usize).copied();
            let drag = CropDrag::new(start, handle, u() < 0.5, u() < 0.5);
            let moved = [(u() - 0.5) * 3. * photo[0], (u() - 0.5) * 3. * photo[1]];
            let c = drag.crop(moved, photo, ratio);
            assert!(
                valid(c),
                "drag {start:?} {handle:?} {moved:?} {photo:?} {ratio:?}: {c:?}"
            );
            assert!(on_photo(c), "drag {start:?}: {c:?}");
            if let Some(ratio) = ratio
                && let Some(c) = fit(start, ratio)
            {
                assert!(valid(c), "fit {start:?} {ratio}: {c:?}");
                assert!(on_photo(c), "fit {start:?} {ratio}: {c:?}");
            }
            let c = swap_orientation(start, photo);
            assert!(valid(c), "swap {start:?} {photo:?}: {c:?}");
            assert!(on_photo(c), "swap {start:?} {photo:?}: {c:?}");
            let (from, to) = ((u() - 0.5) * 90., (u() - 0.5) * 90.);
            let c = turned_crop(start, from, to, photo);
            assert!(valid(c), "turn {start:?} {from} {to} {photo:?}: {c:?}");
            assert!(on_photo(c), "turn {start:?} {from} {to} {photo:?}: {c:?}");
        }
    }

    /// A crop read from a turned Lightroom crop can lie past 0–1, anywhere in
    /// `Recipe::CROP_RANGE`: whatever the rules make of one, the edit can save.
    #[test]
    fn crops_the_rules_make_from_past_the_photo_pass_validation() {
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut u = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 40) as f32 / (1u64 << 24) as f32
        };
        let (min, max) = (*Recipe::CROP_RANGE.start(), *Recipe::CROP_RANGE.end());
        let mut tried = 0;
        while tried < 100_000 {
            let mut side = || {
                let size = if u() < 0.3 {
                    0.01 + u() * 0.01
                } else {
                    u() * (max - min)
                };
                let lo = min + (max - min - size) * u();
                (lo, lo + size)
            };
            let ((l, r), (t, b)) = (side(), side());
            let start = [l, t, r, b];
            if !valid(start) || start.iter().all(|v| (0. ..=1.).contains(v)) {
                continue;
            }
            tried += 1;
            let photo = [100. + 9000. * u(), 100. + 9000. * u()];
            let ratio = match (u() * 3.) as u32 {
                0 => None,
                1 => Some(ASPECTS[2 + (u() * 7.) as usize % 7].0),
                _ => Some(0.1 + 9.9 * u()),
            };
            let handle = Handle::ALL.get((u() * 9.) as usize).copied();
            let drag = CropDrag::new(start, handle, u() < 0.5, u() < 0.5);
            let moved = [(u() - 0.5) * 3. * photo[0], (u() - 0.5) * 3. * photo[1]];
            let c = drag.crop(moved, photo, ratio);
            assert!(
                valid(c),
                "drag {start:?} {handle:?} {moved:?} {photo:?} {ratio:?}: {c:?}"
            );
            if let Some(ratio) = ratio
                && let Some(c) = fit(start, ratio)
            {
                assert!(valid(c), "fit {start:?} {ratio}: {c:?}");
            }
            let c = swap_orientation(start, photo);
            assert!(valid(c), "swap {start:?} {photo:?}: {c:?}");
        }
    }

    #[test]
    fn a_press_takes_a_handle_a_side_the_crop_or_the_photos_angle() {
        let crop = [100., 100., 300., 200.];
        let at = |x: f32, y: f32| Grip::pressed(crop, [x, y], REACH, 8.);
        // Within reach of a handle, inside or out.
        assert_eq!(at(95., 95.), Grip::Handle(Handle { x: -1, y: -1 }));
        assert_eq!(at(320., 150.), Grip::Handle(Handle { x: 1, y: 0 }));
        // Anywhere along a side, just inside or outside it.
        assert_eq!(at(150., 106.), Grip::Handle(Handle { x: 0, y: -1 }));
        assert_eq!(at(150., 94.), Grip::Handle(Handle { x: 0, y: -1 }));
        assert_eq!(at(294., 130.), Grip::Handle(Handle { x: 1, y: 0 }));
        // Inside, away from them: the whole crop. Outside: the angle, past a side's
        // reach or beyond its corners.
        assert_eq!(at(150., 130.), Grip::Move);
        assert_eq!(at(150., 80.), Grip::Turn);
        assert_eq!(at(340., 60.), Grip::Turn);
        assert_eq!(at(50., 150.), Grip::Turn);
        assert_eq!(at(320., 150.).handle(), Some(Handle { x: 1, y: 0 }));
        assert_eq!(Grip::Turn.handle(), None);
    }

    /// Shift on a free crop keeps the ratio it had when it was pressed, or when Shift
    /// went down; a locked crop keeps its own; moving the whole crop ignores it.
    #[test]
    fn shift_keeps_a_free_crops_ratio() {
        let start = [0.2, 0.2, 0.6, 0.4];
        let size = [400., 400.];
        let corner = Handle::new(1, 1);
        let ratio = |c: [f32; 4]| (c[2] - c[0]) / (c[3] - c[1]);
        let drag = CropDrag::new(start, corner, false, true);
        let c = drag.crop([40., 0.], size, None);
        assert_near(ratio(c), 2., "kept");
        assert_eq!([c[0], c[1]], [0.2, 0.2], "from the opposite corner");
        let c = drag.crop([40., 0.], size, Some(1.));
        assert_near(ratio(c), 1., "the lock's own");
        // Pressed mid-drag: the ratio then, without re-applying earlier movement.
        let mut drag = CropDrag::new(start, corner, false, false);
        drag.follow_modifiers(false, false, start, [0., 80.]);
        let then = drag.crop([0., 80.], size, None);
        assert_near(ratio(then), 1., "free so far");
        drag.follow_modifiers(false, true, then, [0., 80.]);
        let c = drag.crop([40., 80.], size, None);
        assert_near(ratio(c), 1., "kept from then");
        assert_near(
            c[2],
            0.65,
            "grew by half of the x move along the 1:1 diagonal",
        );
        assert_near(c[3], 0.65, "no vertical jump from the earlier frame");
        // With Alt too: about the centre.
        let drag = CropDrag::new(start, corner, true, true);
        let c = drag.crop([40., 0.], size, None);
        assert_near(ratio(c), 2., "kept about the centre");
        assert_near(centre(c).0, 0.4, "centre");
        let drag = CropDrag::new(start, None, false, true);
        assert!(!drag.keep_ratio);
    }

    /// On a square photo, turning by 90° moves a crop to the right of the centre below
    /// it; any turn keeps the crop's size on the photo, and turning back gives back
    /// the crop exactly.
    #[test]
    fn a_turned_crop_stays_on_the_same_part_of_the_photo() {
        let photo = [1000., 1000.];
        let crop = [0.6, 0.45, 0.7, 0.55];
        assert_eq!(turned_crop(crop, 3., 3., photo), crop);
        // Within the limits and about the same zoom at ±45°: a quarter turn by halves.
        let c = turned_crop(turned_crop(crop, 0., 45., photo), 45., 90., photo);
        assert_near(centre(c).0, 0.5, "x");
        assert_near(centre(c).1, 0.65, "below");
        // Its size on the photo: 0–1 sizes grow with Straighten's enlargement.
        let c = turned_crop(crop, 0., 10., photo);
        let k = straighten_zoom(10., photo);
        assert_near(c[2] - c[0], 0.1 * k, "width");
        assert_near(c[3] - c[1], 0.1 * k, "height");
        // The whole photo stays the whole photo.
        assert_eq!(
            turned_crop([0., 0., 1., 1.], 0., 10., photo),
            [0., 0., 1., 1.]
        );
        // A wide crop that no longer fits shrinks at its ratio about its centre, on
        // the photo.
        let wide = [0., 0.4, 1., 0.6];
        let c = turned_crop(wide, 0., 20., [3000., 2000.]);
        assert_near(c[2] - c[0], 1., "as wide as the photo");
        assert_near(centre(c).0, 0.5, "centre x");
        assert_near(centre(c).1, 0.5, "centre y");
        assert_near((c[2] - c[0]) / (c[3] - c[1]), 5., "ratio");
        // Past the photo: left alone.
        let past = [-0.03, 0.1, 1.03, 0.9];
        assert_eq!(turned_crop(past, 0., 5., photo), past);
    }

    /// The angle follows the pointer around the pivot, clockwise for a positive angle,
    /// stops at Straighten's limits and turns back at once from there.
    #[test]
    fn a_turn_follows_the_pointer_around_the_pivot() {
        let photo = [400., 400.];
        let crop = [0.25, 0.25, 0.75, 0.75];
        let mut turn = CropTurn::new(crop, 2., [200., 200.], [400., 200.]);
        // A quarter of the way clockwise round, a little at a time.
        let (a, _) = turn.follow([400., 220.], photo);
        assert_near(a, 2. + (20f32).atan2(200.).to_degrees(), "a little");
        let (a, _) = turn.follow([200., 400.], photo);
        assert_eq!(a, STRAIGHTEN_LIMIT, "held at the limit");
        // An eighth of a turn back from there: 45° less, not first back to the limit.
        let (a, _) = turn.follow([400., 400.], photo);
        assert_near(a, 0., "back at once");
        // The pointer on the pivot turns nothing.
        let (b, _) = turn.follow([200., 200.], photo);
        assert_eq!(a, b);
        // Turned a little and back where it began: the angle and crop it began with.
        let mut turn = CropTurn::new(crop, 2., [200., 200.], [400., 200.]);
        turn.follow([400., 260.], photo);
        let (a, c) = turn.follow([400., 200.], photo);
        assert_eq!(a, 2.);
        assert_eq!(c, crop);
    }

    /// Pressing on or within `STILL` of the pivot (possible when an off-centre crop
    /// leaves the photo's centre outside it) must not jump to an arbitrary angle when the
    /// pointer first moves away from the pivot.
    #[test]
    fn a_turn_pressed_near_the_pivot_does_not_jump() {
        let photo = [400., 400.];
        let crop = [0., 0., 0.4, 0.4];
        let mut turn = CropTurn::new(crop, 0., [200., 200.], [200., 200.]);
        let (a, c) = turn.follow([200., 180.], photo);
        assert_near(
            a,
            0.,
            "first move away from the pivot starts tracking there",
        );
        assert_eq!(c, crop);
        let (a, _) = turn.follow([220., 180.], photo);
        assert_near(a, 45., "clockwise from straight up to up-right");
        // Within STILL on one side of the pivot, then moved out the opposite side.
        let mut turn = CropTurn::new(crop, 0., [200., 200.], [199., 200.]);
        let (a, c) = turn.follow([220., 200.], photo);
        assert_near(a, 0., "sub-threshold press angle is ignored");
        assert_eq!(c, crop);
    }

    #[test]
    fn a_press_takes_the_nearest_handle_within_reach() {
        let crop = [100., 100., 300., 200.];
        assert_eq!(
            Handle::pressed(crop, [305., 150.], REACH),
            Some(Handle { x: 1, y: 0 })
        );
        assert_eq!(
            Handle::pressed(crop, [95., 205.], REACH),
            Some(Handle { x: -1, y: 1 })
        );
        assert_eq!(Handle::pressed(crop, [200., 150.], REACH), None);
    }

    #[test]
    fn swapping_keeps_the_aspect_and_stays_on_the_photo() {
        let photo = [6000., 4000.];
        let ratio = |c: [f32; 4]| (c[2] - c[0]) * photo[0] / ((c[3] - c[1]) * photo[1]);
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
        assert!(((small[2] - small[0]) * photo[0] - 0.1 * photo[1]).abs() < 1e-2);
    }

    /// A 6048 × 4024 photo, uncropped: the swapped crop is as tall as the photo, which
    /// rounding made a hair more than 1, and centring it panicked.
    #[test]
    fn swapping_a_crop_as_tall_as_the_photo_stays_on_it() {
        for photo in [[6048., 4024.], [4024., 6048.], [1000., 1231.]] {
            let swapped = swap_orientation([0., 0., 1., 1.], photo);
            assert!(
                swapped.iter().all(|v| (0. ..=1.).contains(v)),
                "{photo:?}: {swapped:?}"
            );
        }
    }

    #[test]
    fn swapped_presets_stand_for_the_other_orientation() {
        let landscape = [6000., 4000.];
        let portrait = [4000., 6000.];
        assert_eq!(swapped_aspect(1.25, landscape), 0.8);
        assert_eq!(swapped_aspect(0.8, landscape), 1.25);
        assert_eq!(swapped_aspect(0., landscape), 0.);
        // Original on a 3:2 photo: 2:3, read as a preset is for each orientation.
        assert!((swapped_aspect(-1., landscape) - 2. / 3.).abs() < 1e-6);
        assert!((swapped_aspect(-1., portrait) - 2. / 3.).abs() < 1e-6);
    }

    #[test]
    fn a_locked_aspect_keeps_its_ratio_in_crop_coordinates() {
        let landscape = [6000., 4000.];
        let portrait = [4000., 6000.];
        assert_eq!(constraint(0., landscape), None);
        // Original: the whole photo, 1 in 0–1 terms.
        assert_eq!(constraint(-1., landscape), Some(1.));
        // 4 x 5 is 5 wide to 4 high on a landscape photo, 4 wide to 5 high on a
        // portrait one.
        let r = constraint(1.25, landscape).expect("locked");
        assert!((r * landscape[0] / landscape[1] - 1.25).abs() < 1e-6, "{r}");
        let r = constraint(1.25, portrait).expect("locked");
        assert!((r * portrait[0] / portrait[1] - 0.8).abs() < 1e-6, "{r}");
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
    fn presets_read_back_from_their_keys_and_names() {
        for (aspect, name, key) in ASPECTS {
            assert_eq!(aspect_from_key(key), Some(aspect), "{key}");
            assert_eq!(aspect_key(aspect), Some(key), "{name}");
            assert_eq!(aspect_name(aspect), name, "{key}");
        }
        assert_eq!(aspect_key(ORIGINAL), Some("original"));
        assert_eq!(aspect_key(FREE), Some("free"));
        // A preset the other way round, a computed ratio or a Custom one has no key:
        // the front end decides what to save.
        for aspect in [0.8, 1. / 1.5, 1.25 + 1e-6, 1.1, -0.5] {
            assert_eq!(aspect_key(aspect), None, "{aspect}");
        }
        // Either way round, and Custom for a ratio the menu doesn't have.
        assert_eq!(aspect_name(0.8), "4 x 5");
        assert_eq!(aspect_name(1.1), "Custom");
        // A key this version does not know is none of them.
        assert_eq!(aspect_from_key("21x9"), None);
        assert_eq!(aspect_from_key(""), None);
    }

    #[test]
    fn the_menu_names_original_a_preset_or_the_crops_own_ratio() {
        let landscape = [6000., 4000.];
        assert_eq!(aspect_shown([0., 0., 1., 1.], landscape), -1.);
        // A square crop: 1 x 1.
        assert_eq!(aspect_shown([0.2, 0., 0.8666667, 1.], landscape), 1.);
        // 4 x 5 the other way round, on a landscape photo.
        let tall = aspect_shown([0., 0., 0.5333333, 1.], landscape);
        assert_eq!(tall, 0.8);
        // Anything else is its own ratio.
        let custom = aspect_shown([0., 0., 0.7, 1.], landscape);
        assert!((custom - 1.05).abs() < 1e-5, "{custom}");
    }

    #[test]
    fn validate_rect_enforces_bounds_and_minimum_size() {
        assert_eq!(
            validate_rect([0.1, 0.2, 0.8, 0.9]),
            Ok([0.1, 0.2, 0.8, 0.9])
        );
        assert_eq!(validate_rect([0., 0., 1., 1.]), Ok([0., 0., 1., 1.]));
        for bad in [
            [-0.1, 0., 1., 1.],
            [0., 0., 1.1, 1.],
            [0.5, 0., 0.5, 1.],
            [0.5, 0., 0.505, 1.],
            [0.6, 0.2, 0.4, 0.8],
            [f32::NAN, 0., 1., 1.],
            [0., 0., f32::INFINITY, 1.],
        ] {
            assert!(validate_rect(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn fit_aspect_in_frame_fits_centered_and_clamped_custom_centers() {
        let landscape = [6000., 4000.];
        // 148:100 on a 3:2 photo trims left and right symmetrically and keeps full height.
        let postcard = fit_aspect_in_frame(148. / 100., landscape, None).unwrap();
        assert_eq!(postcard[1], 0.);
        assert_eq!(postcard[3], 1.);
        assert_near(postcard[2] - postcard[0], 148. / 150., "postcard width");
        assert_near((postcard[0] + postcard[2]) / 2., 0.5, "postcard center x");
        let output_ratio = (postcard[2] - postcard[0]) * landscape[0]
            / ((postcard[3] - postcard[1]) * landscape[1]);
        assert_near(output_ratio, 1.48, "postcard output ratio");

        // Exact photo ratio returns the full frame untouched.
        assert_eq!(
            fit_aspect_in_frame(1.5, landscape, None).unwrap(),
            [0., 0., 1., 1.]
        );

        // Literal portrait ratio (100:148) on a landscape photo stays portrait.
        let tall = fit_aspect_in_frame(100. / 148., landscape, None).unwrap();
        assert_eq!(tall[1], 0.);
        assert_eq!(tall[3], 1.);
        let tall_ratio = (tall[2] - tall[0]) * landscape[0] / ((tall[3] - tall[1]) * landscape[1]);
        assert_near(tall_ratio, 100. / 148., "portrait on landscape");

        // Wider ratio (16:9) on a 3:2 photo trims top and bottom and honors a custom center.
        let wide = fit_aspect_in_frame(16. / 9., landscape, Some([0.5, 0.45])).unwrap();
        assert_eq!(wide[0], 0.);
        assert_eq!(wide[2], 1.);
        assert_near((wide[1] + wide[3]) / 2., 0.45, "wide center y");

        // Center near an edge clamps the full-size box inside the frame.
        let left_square = fit_aspect_in_frame(1., landscape, Some([0.1, 0.5])).unwrap();
        assert_eq!(left_square[0], 0.);
        assert_near(left_square[2], 2. / 3., "left-clamped square right");
        assert_eq!(left_square[1], 0.);
        assert_eq!(left_square[3], 1.);

        // Exact minimum-size boundary (aspect 150 on 3:2 -> height 0.01) survives f32
        // endpoint rounding at the default center, while genuinely undersized fits fail.
        let min_height = fit_aspect_in_frame(150., landscape, None).unwrap();
        assert_eq!(min_height[0], 0.);
        assert_eq!(min_height[2], 1.);
        assert!(min_height[3] - min_height[1] >= MIN_SIZE, "{min_height:?}");
        assert!(fit_aspect_in_frame(151., landscape, None).is_err());

        // Invalid inputs and extreme aspect ratios are rejected.
        assert!(fit_aspect_in_frame(0., landscape, None).is_err());
        assert!(fit_aspect_in_frame(-1.5, landscape, None).is_err());
        assert!(fit_aspect_in_frame(f64::NAN, landscape, None).is_err());
        assert!(fit_aspect_in_frame(1000., landscape, None).is_err());
        assert!(fit_aspect_in_frame(0.001, landscape, None).is_err());
        assert!(fit_aspect_in_frame(1.5, [0., 4000.], None).is_err());
        assert!(fit_aspect_in_frame(1.5, landscape, Some([-0.1, 0.5])).is_err());
        assert!(fit_aspect_in_frame(1.5, landscape, Some([0.5, f32::NAN])).is_err());
    }
}
