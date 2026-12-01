//! The Crop tool's guide overlays, as in Lightroom's Crop & Straighten
//! (docs/transform.md#crop-and-straighten): which overlay is chosen and which
//! way round, what O and Shift+O do to that choice, when the overlay shows, and
//! the lines it draws over a crop.
//!
//! The lines' points are measured from the top-left corner of the size they are
//! drawn over, in that size's units. While the Straighten ruler is drawn, the
//! overlay is a grid the right way round, whatever is chosen:
//! `Guide::Grid.lines(0, size)`.
//!
//! Nothing here reads a clock: how long ago something happened is measured by
//! the caller and passed in.
use std::time::Duration;

/// Lightroom's crop guide overlays, in the order O cycles them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Guide {
    Grid,
    #[default]
    Thirds,
    Diagonal,
    Triangle,
    GoldenRatio,
    GoldenSpiral,
}
impl Guide {
    pub const ALL: [Guide; 6] = [
        Guide::Grid,
        Guide::Thirds,
        Guide::Diagonal,
        Guide::Triangle,
        Guide::GoldenRatio,
        Guide::GoldenSpiral,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Guide::Grid => "Grid",
            Guide::Thirds => "Thirds",
            Guide::Diagonal => "Diagonal",
            Guide::Triangle => "Triangle",
            Guide::GoldenRatio => "Golden Ratio",
            Guide::GoldenSpiral => "Golden Spiral",
        }
    }
    /// Its stable name for a front end's saved preferences, such as the desktop's
    /// session file: it stays the same across versions.
    pub fn key(self) -> &'static str {
        match self {
            Guide::Grid => "grid",
            Guide::Thirds => "thirds",
            Guide::Diagonal => "diagonal",
            Guide::Triangle => "triangle",
            Guide::GoldenRatio => "golden-ratio",
            Guide::GoldenSpiral => "golden-spiral",
        }
    }
    /// The overlay saved preferences name by its [`key`](Self::key).
    pub fn from_key(key: &str) -> Option<Guide> {
        Guide::ALL.into_iter().find(|g| g.key() == key)
    }
    /// How many ways round Shift+O can turn it: the triangle's diagonal runs either way,
    /// and the spiral can close on any corner.
    pub fn orientations(self) -> u8 {
        match self {
            Guide::Triangle => 2,
            Guide::GoldenSpiral => 4,
            _ => 1,
        }
    }
    /// Its lines over a crop `size` across, from its top-left corner, turned
    /// `orientation` ways round: each a polyline. An orientation it doesn't have
    /// is its last. The size must be above zero both ways: the triangle's lines
    /// over an empty crop are not numbers.
    pub fn lines(self, orientation: u8, size: [f32; 2]) -> Vec<Vec<[f32; 2]>> {
        let orientation = orientation.min(self.orientations() - 1);
        let [w, h] = size;
        let p = |x: f32, y: f32| [x, y];
        let across = |t: f32| vec![p(w * t, 0.), p(w * t, h)];
        let down = |t: f32| vec![p(0., h * t), p(w, h * t)];
        let mut lines = match self {
            Guide::Grid => {
                // Squares about a twelfth of the long edge.
                let step = w.max(h) / 12.;
                let mut lines = Vec::new();
                let mut x = step;
                while x < w - 0.5 {
                    lines.push(vec![p(x, 0.), p(x, h)]);
                    x += step;
                }
                let mut y = step;
                while y < h - 0.5 {
                    lines.push(vec![p(0., y), p(w, y)]);
                    y += step;
                }
                lines
            }
            Guide::Thirds => vec![
                across(1. / 3.),
                across(2. / 3.),
                down(1. / 3.),
                down(2. / 3.),
            ],
            Guide::GoldenRatio => {
                let t = 1. / std::f32::consts::GOLDEN_RATIO;
                vec![across(1. - t), across(t), down(1. - t), down(t)]
            }
            Guide::Diagonal => {
                // At 45° from each corner, as far as the opposite long edge.
                let d = w.min(h);
                vec![
                    vec![p(0., 0.), p(d, d)],
                    vec![p(w, 0.), p(w - d, d)],
                    vec![p(0., h), p(d, h - d)],
                    vec![p(w, h), p(w - d, h - d)],
                ]
            }
            Guide::Triangle => {
                // The diagonal, and from the other two corners the lines that meet it
                // at right angles.
                let foot = |c: [f32; 2]| {
                    let t = (c[0] * w + c[1] * h) / (w * w + h * h);
                    p(t * w, t * h)
                };
                vec![
                    vec![p(0., 0.), p(w, h)],
                    vec![p(w, 0.), foot(p(w, 0.))],
                    vec![p(0., h), foot(p(0., h))],
                ]
            }
            Guide::GoldenSpiral => golden_spiral(size),
        };
        // Odd orientations mirror across; the spiral's 2 and 3 also mirror down.
        let mirror_x = orientation % 2 == 1;
        let mirror_y = orientation >= 2;
        for line in &mut lines {
            for q in line.iter_mut() {
                if mirror_x {
                    q[0] = w - q[0];
                }
                if mirror_y {
                    q[1] = h - q[1];
                }
            }
        }
        lines
    }
}

/// When the guides show on the crop: Lightroom's Tools > Crop Guide Overlay.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GuideShow {
    Always,
    /// With the pointer over the photo, while the crop or the Straighten ruler is
    /// dragged, and for a moment after the overlay, its orientation or when it
    /// shows changes.
    #[default]
    Auto,
    Never,
}
impl GuideShow {
    pub const ALL: [GuideShow; 3] = [GuideShow::Always, GuideShow::Auto, GuideShow::Never];
    pub fn name(self) -> &'static str {
        match self {
            GuideShow::Always => "Always",
            GuideShow::Auto => "Auto",
            GuideShow::Never => "Never",
        }
    }
    /// Its stable name for a front end's saved preferences, such as the desktop's
    /// session file: it stays the same across versions.
    pub fn key(self) -> &'static str {
        match self {
            GuideShow::Always => "always",
            GuideShow::Auto => "auto",
            GuideShow::Never => "never",
        }
    }
    /// The choice saved preferences name by its [`key`](Self::key).
    pub fn from_key(key: &str) -> Option<GuideShow> {
        GuideShow::ALL.into_iter().find(|v| v.key() == key)
    }
}

/// What draws attention to the crop's guides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attention {
    Away,
    /// The pointer is over the photo, as Lightroom's Auto Show needs.
    Hovered,
    /// The overlay, its orientation or when it shows just changed, so the change
    /// is seen even from the panel.
    JustChanged,
    /// The crop or the Straighten ruler is being dragged.
    Dragging,
}
impl Attention {
    /// How long the guides show after the overlay, its orientation or when it
    /// shows changes, while nothing else draws attention to them.
    pub const SHOWN_AFTER_CHANGE: Duration = Duration::from_millis(1500);
    /// The attention on the guides when the crop or the Straighten ruler is
    /// `dragging`, the pointer is or isn't `over_photo`, and the overlay, its
    /// orientation or when it shows last changed `since_change` ago (`None` if it
    /// hasn't since the front end started). A command that leaves all three as
    /// they were, such as Shift+O on an overlay with one orientation, is not a
    /// change.
    pub fn of(dragging: bool, over_photo: bool, since_change: Option<Duration>) -> Attention {
        if dragging {
            Attention::Dragging
        } else if over_photo {
            Attention::Hovered
        } else if since_change.and_then(Self::hides_in).is_some() {
            Attention::JustChanged
        } else {
            Attention::Away
        }
    }
    /// How long until a change made `since_change` ago stops drawing attention to
    /// the guides, while it still does: when to draw them again to hide them.
    pub fn hides_in(since_change: Duration) -> Option<Duration> {
        Self::SHOWN_AFTER_CHANGE
            .checked_sub(since_change)
            .filter(|left| !left.is_zero())
    }
}

/// The crop guide overlay chosen: a view preference, which a front end keeps
/// with its other saved preferences.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CropGuides {
    guide: Guide,
    /// Which way round it is, below `guide.orientations()`.
    orientation: u8,
    show: GuideShow,
}
impl CropGuides {
    /// `guide` turned `orientation` ways round, shown as `show` says. An
    /// orientation the overlay doesn't have, as a saved one may be, is its last.
    pub fn new(guide: Guide, orientation: u32, show: GuideShow) -> Self {
        Self {
            guide,
            orientation: orientation.min(u32::from(guide.orientations() - 1)) as u8,
            show,
        }
    }
    pub fn guide(&self) -> Guide {
        self.guide
    }
    /// Which way round the overlay is, below [`Guide::orientations`].
    pub fn orientation(&self) -> u8 {
        self.orientation
    }
    pub fn show(&self) -> GuideShow {
        self.show
    }
    pub fn set_show(&mut self, show: GuideShow) {
        self.show = show;
    }
    /// `guide`, picked from a menu, the right way round, even when it is the one
    /// already shown.
    pub fn pick(&mut self, guide: Guide) {
        self.guide = guide;
        self.orientation = 0;
    }
    /// O: the next overlay, the right way round.
    pub fn cycle(&mut self) {
        let at = Guide::ALL
            .iter()
            .position(|g| *g == self.guide)
            .unwrap_or(0);
        self.pick(Guide::ALL[(at + 1) % Guide::ALL.len()]);
    }
    /// Shift+O: the overlay's next orientation.
    pub fn turn(&mut self) {
        self.orientation = (self.orientation + 1) % self.guide.orientations();
    }
    pub fn visible(&self, attention: Attention) -> bool {
        match self.show {
            GuideShow::Always => true,
            GuideShow::Auto => attention != Attention::Away,
            GuideShow::Never => false,
        }
    }
    /// The overlay's lines over a crop `size` across, from its top-left corner:
    /// each a polyline.
    pub fn lines(&self, size: [f32; 2]) -> Vec<Vec<[f32; 2]>> {
        self.guide.lines(self.orientation, size)
    }
}

/// The golden spiral over a crop `size` across: squares cut from golden rectangles,
/// each with a quarter circle, closing on the lower right, stretched to the crop as
/// Lightroom's is.
fn golden_spiral(size: [f32; 2]) -> Vec<Vec<[f32; 2]>> {
    let phi = std::f32::consts::GOLDEN_RATIO;
    let (sx, sy) = (size[0] / phi, size[1]);
    let at = |x: f32, y: f32| [x * sx, y * sy];
    let mut lines = Vec::new();
    // The rectangle left to cut: left, top, width, height in a φ × 1 frame.
    let (mut x, mut y, mut w, mut h) = (0f32, 0f32, phi, 1f32);
    for i in 0..10 {
        // Square side, its quarter circle's centre and the circle's start and end angles
        // (y down), and the divider left behind.
        let (s, centre, from, divider, rest) = match i % 4 {
            0 => (
                h,
                (x + h, y + h),
                180f32,
                [(x + h, y), (x + h, y + h)],
                (x + h, y, w - h, h),
            ),
            1 => (
                w,
                (x, y + w),
                270.,
                [(x, y + w), (x + w, y + w)],
                (x, y + w, w, h - w),
            ),
            2 => (
                h,
                (x + w - h, y),
                0.,
                [(x + w - h, y), (x + w - h, y + h)],
                (x, y, w - h, h),
            ),
            _ => (
                w,
                (x + w, y + h - w),
                90.,
                [(x, y + h - w), (x + w, y + h - w)],
                (x, y, w, h - w),
            ),
        };
        let arc = (0..=12)
            .map(|k| {
                let a = (from + 90. * k as f32 / 12.).to_radians();
                at(centre.0 + s * a.cos(), centre.1 + s * a.sin())
            })
            .collect();
        lines.push(arc);
        lines.push(vec![
            at(divider[0].0, divider[0].1),
            at(divider[1].0, divider[1].1),
        ]);
        (x, y, w, h) = rest;
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn o_cycles_the_overlays_in_lightrooms_order_and_shift_o_turns_them() {
        let mut g = CropGuides::default();
        assert_eq!(g.guide, Guide::Thirds);
        let mut seen = vec![g.guide];
        for _ in 0..6 {
            g.cycle();
            seen.push(g.guide);
        }
        use Guide::*;
        assert_eq!(
            seen,
            [
                Thirds,
                Diagonal,
                Triangle,
                GoldenRatio,
                GoldenSpiral,
                Grid,
                Thirds
            ]
        );
        // Shift+O goes round the overlay's orientations; O starts the next one upright.
        g.guide = GoldenSpiral;
        let turns: Vec<u8> = (0..5)
            .map(|_| {
                g.turn();
                g.orientation
            })
            .collect();
        assert_eq!(turns, [1, 2, 3, 0, 1]);
        g.cycle();
        assert_eq!((g.guide, g.orientation), (Grid, 0));
        g.turn();
        assert_eq!(g.orientation, 0, "the grid has one orientation");
        g.guide = Triangle;
        g.turn();
        g.turn();
        assert_eq!(g.orientation, 0, "the triangle has two");
        // Picked from a menu, an overlay starts upright too, even the one shown.
        g.turn();
        g.pick(Triangle);
        assert_eq!((g.guide, g.orientation), (Triangle, 0));
        g.guide = GoldenSpiral;
        g.turn();
        g.pick(Diagonal);
        assert_eq!((g.guide, g.orientation), (Diagonal, 0));
    }

    #[test]
    fn orientations_mirror_the_overlay_and_stay_on_the_crop() {
        let size = [300., 200.];
        for guide in Guide::ALL {
            let mut shapes = Vec::new();
            for orientation in 0..guide.orientations() {
                let g = CropGuides {
                    guide,
                    orientation,
                    ..Default::default()
                };
                let lines = g.lines(size);
                assert!(!lines.is_empty(), "{guide:?}");
                for q in lines.iter().flatten() {
                    assert!(
                        (-1e-3..=300.001).contains(&q[0]) && (-1e-3..=200.001).contains(&q[1]),
                        "{guide:?} {orientation}: {q:?}"
                    );
                }
                shapes.push(format!("{lines:?}"));
            }
            shapes.dedup();
            assert_eq!(shapes.len(), guide.orientations() as usize, "{guide:?}");
            // An orientation it doesn't have draws its last.
            let last = guide.orientations() - 1;
            assert_eq!(guide.lines(u8::MAX, size), guide.lines(last, size));
        }
        // The spiral closes on its pole, where the crop's diagonal meets the line at
        // right angles to it from the first square's corner: (5 + √5) / 10 across and
        // down.
        let spiral = CropGuides {
            guide: Guide::GoldenSpiral,
            ..Default::default()
        }
        .lines(size);
        let end = *spiral[spiral.len() - 2].last().unwrap();
        let pole = (5. + 5f32.sqrt()) / 10.;
        assert!(
            (end[0] / 300. - pole).abs() < 0.01 && (end[1] / 200. - pole).abs() < 0.01,
            "{end:?}"
        );
    }

    /// Saved preferences hold these names, so they never change.
    #[test]
    fn the_saved_names_stay_as_they_are() {
        use Guide::*;
        let guides = [
            (Grid, "grid"),
            (Thirds, "thirds"),
            (Diagonal, "diagonal"),
            (Triangle, "triangle"),
            (GoldenRatio, "golden-ratio"),
            (GoldenSpiral, "golden-spiral"),
        ];
        assert_eq!(guides.len(), Guide::ALL.len());
        for (guide, key) in guides {
            assert_eq!(guide.key(), key);
        }
        let shows = [
            (GuideShow::Always, "always"),
            (GuideShow::Auto, "auto"),
            (GuideShow::Never, "never"),
        ];
        assert_eq!(shows.len(), GuideShow::ALL.len());
        for (show, key) in shows {
            assert_eq!(show.key(), key);
        }
    }

    #[test]
    fn saved_names_read_back_and_unknown_ones_read_as_the_defaults() {
        for guide in Guide::ALL {
            assert_eq!(Guide::from_key(guide.key()), Some(guide));
        }
        for show in GuideShow::ALL {
            assert_eq!(GuideShow::from_key(show.key()), Some(show));
        }
        // Names it doesn't know are no choice; a caller falls back to the defaults.
        assert_eq!(Guide::from_key("aspect-ratios"), None);
        assert_eq!(GuideShow::from_key("Always"), None);
        assert_eq!(Guide::from_key("spiral").unwrap_or_default(), Guide::Thirds);
        assert_eq!(
            GuideShow::from_key("sometimes").unwrap_or_default(),
            GuideShow::Auto
        );
        assert_eq!(
            CropGuides::new(Guide::default(), 0, GuideShow::default()),
            CropGuides::default()
        );
    }

    #[test]
    fn a_new_overlay_keeps_an_orientation_it_has_and_clamps_one_it_lacks() {
        use Guide::*;
        let new = |guide, orientation| CropGuides::new(guide, orientation, GuideShow::Never);
        assert_eq!(
            new(GoldenSpiral, 3),
            CropGuides {
                guide: GoldenSpiral,
                orientation: 3,
                show: GuideShow::Never,
            }
        );
        assert_eq!(new(Triangle, 7).orientation, 1);
        assert_eq!(new(GoldenSpiral, u32::MAX).orientation, 3);
        assert_eq!(new(Grid, 2).orientation, 0);
        // The default overlay, as an unknown saved name reads, has one orientation.
        assert_eq!(new(Guide::default(), 3).orientation, 0);
        // Clamped, it turns without running past its orientations.
        let mut g = new(GoldenSpiral, 255);
        g.turn();
        assert_eq!(g.orientation, 0);
    }

    #[test]
    fn dragging_then_the_pointer_then_a_recent_pick_draw_attention() {
        let shown = Attention::SHOWN_AFTER_CHANGE;
        let just = Some(Duration::ZERO);
        assert_eq!(Attention::of(true, true, just), Attention::Dragging);
        assert_eq!(Attention::of(false, true, just), Attention::Hovered);
        assert_eq!(Attention::of(false, false, just), Attention::JustChanged);
        assert_eq!(
            Attention::of(false, false, Some(shown - Duration::from_millis(1))),
            Attention::JustChanged
        );
        assert_eq!(Attention::of(false, false, Some(shown)), Attention::Away);
        assert_eq!(Attention::of(false, false, None), Attention::Away);
        assert_eq!(shown, Duration::from_millis(1500));
        // A change hides the guides again as the window ends.
        assert_eq!(Attention::hides_in(Duration::ZERO), Some(shown));
        assert_eq!(
            Attention::hides_in(Duration::from_millis(1000)),
            Some(Duration::from_millis(500))
        );
        assert_eq!(Attention::hides_in(shown), None);
        assert_eq!(Attention::hides_in(Duration::from_secs(60)), None);
    }

    #[test]
    fn guides_show_always_with_the_pointer_on_the_photo_or_never() {
        let mut g = CropGuides::default();
        // Auto: away from the photo they hide; over it, dragging, or just after a new
        // overlay is picked, they show, so picking one in the panel shows it.
        assert!(!g.visible(Attention::Away));
        for shown in [
            Attention::Hovered,
            Attention::Dragging,
            Attention::JustChanged,
        ] {
            assert!(g.visible(shown), "{shown:?}");
        }
        g.show = GuideShow::Always;
        assert!(g.visible(Attention::Away));
        g.show = GuideShow::Never;
        assert!(!g.visible(Attention::Dragging));
    }
}
