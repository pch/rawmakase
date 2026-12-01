//! The Crop tool's guide overlays, as in Lightroom's Crop & Straighten
//! (docs/transform.md#crop-and-straighten): which overlay is chosen and which
//! way round, what O and Shift+O do to that choice, when the overlay shows, and
//! the lines it draws over a crop.
//!
//! Points are `[f32; 2]`, `[x, y]` with y down, in the frame of the size they
//! are drawn over: from its top-left corner, in its units. Whatever draws them
//! converts at its own edge. The other tools that move here follow the same
//! convention.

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
    /// Its name in the session file, which stays the same across versions.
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
    /// How many ways round Shift+O can turn it: the triangle's diagonal runs either way,
    /// and the spiral can close on any corner.
    pub fn orientations(self) -> u8 {
        match self {
            Guide::Triangle => 2,
            Guide::GoldenSpiral => 4,
            _ => 1,
        }
    }
}

/// When the guides show on the crop: Lightroom's Tools > Crop Guide Overlay.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GuideShow {
    Always,
    /// With the pointer over the photo, while the crop or the Straighten ruler is
    /// dragged, and for a moment after an overlay is picked.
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
    /// Its name in the session file, which stays the same across versions.
    pub fn key(self) -> &'static str {
        match self {
            GuideShow::Always => "always",
            GuideShow::Auto => "auto",
            GuideShow::Never => "never",
        }
    }
}

/// What draws attention to the crop's guides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attention {
    Away,
    /// The pointer is over the photo, as Lightroom's Auto Show needs.
    Hovered,
    /// The overlay was just picked, so the choice is seen even from the panel.
    JustChanged,
    /// The crop or the Straighten ruler is being dragged.
    Dragging,
}

/// The crop guide overlay chosen, a view preference saved in the session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CropGuides {
    pub guide: Guide,
    /// Which way round it is, below `guide.orientations()`.
    pub orientation: u8,
    pub show: GuideShow,
}
impl CropGuides {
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
        let [w, h] = size;
        let p = |x: f32, y: f32| [x, y];
        let across = |t: f32| vec![p(w * t, 0.), p(w * t, h)];
        let down = |t: f32| vec![p(0., h * t), p(w, h * t)];
        let mut lines = match self.guide {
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
        let mirror_x = self.orientation % 2 == 1;
        let mirror_y = self.orientation >= 2;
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
