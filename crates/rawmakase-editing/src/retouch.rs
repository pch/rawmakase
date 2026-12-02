//! The Remove tool (Heal and Clone), apart from whatever draws it: the brush
//! new spots are made with, what `[`, `]` and the mouse wheel do to it and to
//! the selected spot ([`crate::steps`]), what a press on the photo starts
//! ([`press`]) and what its drag does to a spot or its source ([`SpotDrag`]),
//! what the drawer shows and sets ([`Brush::shown`], [`Brush::set`]), the dabs
//! a drag paints ([`Stroke`]), the spot a click or a stroke adds
//! ([`spot_to_add`]) and the sources `/` looks past ([`TriedSources`]). The
//! spots' limits and defaults, and where a spot copies from when no source is
//! found, are the model's
//! ([`model::retouch`](rawmakase_model::model::retouch)). What a press is on is
//! the front end's to find, in its own units; finding a source in the photo's
//! pixels is the engine's.
//!
//! Positions are image-space `[f32; 2]` points, `[x, y]` with y down, 0–1
//! across the oriented photo; sizes are fractions of its long edge.
use crate::steps::{Adjust, Steps};
use rawmakase_model::model::image_frame::LongEdge;
use rawmakase_model::model::retouch::{
    self, DEFAULT_FEATHER, DEFAULT_OPACITY, DEFAULT_SIZE, MAX_POINTS, RetouchMode, RetouchOp,
    RetouchShape,
};

/// The brush new spots are made with: Lightroom's Mode, Size, Feather and
/// Opacity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Brush {
    pub mode: RetouchMode,
    /// A fraction of the long edge, normally within [`retouch::MIN_SIZE`]
    /// and [`retouch::MAX_SIZE`], where [`Brush::step`] keeps it. A front
    /// end that copies a selected spot's size in can give it any a spot may
    /// have.
    pub size: f32,
    /// 0–1 of the size.
    pub feather: f32,
    /// 0–1.
    pub opacity: f32,
}
impl Default for Brush {
    fn default() -> Self {
        Self {
            mode: RetouchMode::Heal,
            size: DEFAULT_SIZE,
            feather: DEFAULT_FEATHER,
            opacity: DEFAULT_OPACITY,
        }
    }
}
impl Brush {
    /// A spot of this brush centred at `center`, copying from `offset` away
    /// (source minus destination, image space).
    pub fn spot(&self, center: [f32; 2], offset: [f32; 2]) -> RetouchOp {
        RetouchOp {
            mode: self.mode,
            shape: RetouchShape::Spot {
                center,
                radius: self.size,
            },
            feather: self.feather,
            opacity: self.opacity,
            offset,
            patch: None,
        }
    }
    /// A brushed area of this brush along `stroke`'s dabs, copying from
    /// `offset` away.
    pub fn brushed(&self, stroke: Stroke, offset: [f32; 2]) -> RetouchOp {
        RetouchOp {
            mode: self.mode,
            shape: RetouchShape::Brush {
                points: stroke.dabs.into(),
                radius: self.size,
            },
            feather: self.feather,
            opacity: self.opacity,
            offset,
            patch: None,
        }
    }
    /// What `[`, `]` or the wheel does: steps this brush's Size or Feather,
    /// and `selected`'s, the selected spot's, when there is one. A spot whose
    /// size is fixed ([`size_fixed`]) keeps it; its Feather steps.
    pub fn step(&mut self, adjust: Adjust, steps: Steps, selected: Option<&mut RetouchOp>) {
        match adjust {
            Adjust::Size => {
                self.size = retouch::clamp_size(steps.scale(self.size));
                if let Some(op) = selected.filter(|op| !size_fixed(op)) {
                    op.set_radius(retouch::clamp_size(steps.scale(op.radius())));
                }
            }
            Adjust::Feather => {
                self.feather = steps.feather(self.feather);
                if let Some(op) = selected {
                    op.feather = steps.feather(op.feather);
                }
            }
        }
    }
}

impl Brush {
    /// The Mode the drawer shows: the selected spot's, or with none selected
    /// this brush's, the next spot's.
    pub fn shown_mode(&self, selected: Option<&RetouchOp>) -> RetouchMode {
        match selected {
            Some(op) => op.mode,
            None => self.mode,
        }
    }
    /// The Mode chosen in the drawer: new spots' mode, and `selected`'s, the
    /// selected spot's, which Heal and Clone trade places on. Generate is no
    /// mode the drawer gives, and a Generate spot never becomes Heal or
    /// Clone, so choosing it changes nothing.
    pub fn choose_mode(&mut self, mode: RetouchMode, selected: Option<&mut RetouchOp>) {
        if mode == RetouchMode::Generate {
            return;
        }
        self.mode = mode;
        if let Some(op) = selected
            && !op.is_generated()
        {
            op.mode = mode;
        }
    }
    /// The Size, Feather and Opacity the drawer shows: the selected spot's,
    /// or with none selected this brush's, the next spot's.
    pub fn shown(&self, selected: Option<&RetouchOp>) -> Settings {
        match selected {
            Some(op) => Settings {
                size: op.radius(),
                feather: op.feather,
                opacity: op.opacity,
            },
            None => Settings {
                size: self.size,
                feather: self.feather,
                opacity: self.opacity,
            },
        }
    }
    /// The drawer set `settings`. `selected`, the selected spot, takes them,
    /// but keeps a fixed size ([`size_fixed`]). This brush follows them when
    /// `follow` is set, so the next spot is made alike (a front end only
    /// previewing a value leaves it), except for a fixed spot's size, which
    /// isn't the brush's.
    pub fn set(&mut self, settings: Settings, selected: Option<&mut RetouchOp>, follow: bool) {
        let fixed = selected.as_deref().is_some_and(size_fixed);
        if follow {
            (self.feather, self.opacity) = (settings.feather, settings.opacity);
            if !fixed {
                self.size = settings.size;
            }
        }
        if let Some(op) = selected {
            if !fixed {
                op.set_radius(settings.size);
            }
            (op.feather, op.opacity) = (settings.feather, settings.opacity);
        }
    }
}

/// The Size, Feather and Opacity of a spot or of the brush, as the drawer
/// shows and sets them: Size a fraction of the long edge, the others 0–1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub size: f32,
    pub feather: f32,
    pub opacity: f32,
}

/// Whether `op`'s size is fixed: a Generate spot keeps the size its patch was
/// made for. Its Feather and Opacity still change.
pub fn size_fixed(op: &RetouchOp) -> bool {
    op.is_generated()
}

/// How far apart a stroke's dabs are, as a fraction of the brush's size.
const SPACING: f32 = 0.25;

/// A brushed area being painted: its dabs in image space, in the order the
/// drag laid them, each at least a quarter of the brush's size from the one
/// before, and at most [`MAX_POINTS`].
#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    dabs: Vec<[f32; 2]>,
}
impl Stroke {
    /// A stroke whose first dab is where the drag started.
    pub fn new(at: [f32; 2]) -> Self {
        Self { dabs: vec![at] }
    }
    /// The drag moved to `at`: a dab goes there when it lies at least a
    /// quarter of `size` (a fraction of the long edge) from the last,
    /// measured in the photo's long-edge units `units`
    /// ([`ImageFrame::long_edges`](rawmakase_model::model::image_frame::ImageFrame::long_edges)),
    /// and the stroke has room for it.
    pub fn drag_to(&mut self, at: [f32; 2], size: f32, units: LongEdge) {
        let spacing = size * SPACING;
        let last = self.dabs[self.dabs.len() - 1];
        let [dx, dy] = units.to([at[0] - last[0], at[1] - last[1]]);
        if dx.hypot(dy) >= spacing && self.dabs.len() < MAX_POINTS {
            self.dabs.push(at);
        }
    }
    /// The dabs so far: never empty.
    pub fn dabs(&self) -> &[[f32; 2]] {
        &self.dabs
    }
    pub fn into_dabs(self) -> Vec<[f32; 2]> {
        self.dabs
    }
}

/// What a press on the photo is on, as the front end's hit test finds it: a
/// spot, by its pin or its shape, or the selected spot's source. Indices are
/// into the photo's spots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Spot(usize),
    Source(usize),
}

/// What a press on the photo starts.
#[derive(Clone, Debug)]
pub enum Press {
    /// Painting a brushed area from the press.
    Paint(Stroke),
    /// A new spot at the press, copying from where it is (an offset of
    /// `[0, 0]`), whose source then follows the pointer with this drag.
    Place(SpotDrag),
    /// Spot `.0` is selected, and moves with the drag when there is one. A
    /// Generate spot is fixed where its patch was made, and its source is its
    /// patch: a press on it or on its source selects it, never moves it.
    Select(usize, Option<SpotDrag>),
    /// The selected spot's source moves with this drag.
    Source(SpotDrag),
}

/// What a press at image-space `at` on `target` starts, among the photo's
/// spots `ops`. With `place_source`, the command key held where the tool
/// allows it (Spot Removal, not AI Retouch), a press places a spot and drags
/// its source by hand, whatever it is on. A target that is no spot of `ops`
/// (a hit test from before they changed) counts as none.
pub fn press(ops: &[RetouchOp], target: Option<Target>, at: [f32; 2], place_source: bool) -> Press {
    let drag = |kind| SpotDrag { kind };
    let target = target.and_then(|target| {
        let (Target::Spot(i) | Target::Source(i)) = target;
        ops.get(i).map(|op| (target, op))
    });
    match target {
        _ if place_source => Press::Place(drag(SpotDragKind::Manual)),
        Some((Target::Spot(i) | Target::Source(i), op)) if op.is_generated() => {
            Press::Select(i, None)
        }
        Some((Target::Spot(i), op)) => Press::Select(
            i,
            Some(drag(SpotDragKind::Move {
                start: at,
                original: op.clone(),
            })),
        ),
        Some((Target::Source(_), op)) => Press::Source(drag(SpotDragKind::Source {
            start: at,
            original: op.clone(),
        })),
        None => Press::Paint(Stroke::new(at)),
    }
}

/// A drag of the selected spot or its source in progress, which a front end
/// keeps between pointer events; from [`press`]. It doesn't know which spot
/// it moves: the front end applies it to the selected one, and drops it when
/// the selection changes some other way, as the desktop does when an AI spot
/// arrives and is selected mid-drag.
#[derive(Clone, Debug)]
pub struct SpotDrag {
    kind: SpotDragKind,
}
#[derive(Clone, Debug)]
enum SpotDragKind {
    /// Moving the spot, from the pointer's image-space position at the press
    /// and the spot then.
    Move {
        start: [f32; 2],
        original: RetouchOp,
    },
    /// Moving its source alone.
    Source {
        start: [f32; 2],
        original: RetouchOp,
    },
    /// Its source under the pointer (a spot placed with the command key).
    Manual,
}
impl SpotDrag {
    /// The selected spot for the pointer now at image-space `at`, given
    /// `current`, the spot as it is now: moved by the pointer's travel since
    /// the press, its source alone moved by it, or its source put under the
    /// pointer.
    pub fn update(&self, at: [f32; 2], current: &RetouchOp) -> RetouchOp {
        match &self.kind {
            SpotDragKind::Move { start, original } => {
                let mut op = original.clone();
                op.translate([at[0] - start[0], at[1] - start[1]]);
                op
            }
            SpotDragKind::Source { start, original } => {
                let mut op = original.clone();
                op.offset[0] += at[0] - start[0];
                op.offset[1] += at[1] - start[1];
                op
            }
            SpotDragKind::Manual => {
                let pin = current.pin();
                RetouchOp {
                    offset: [at[0] - pin[0], at[1] - pin[1]],
                    ..current.clone()
                }
            }
        }
    }
}

/// The spot to add to `ops`, the photo's spots, for `op`, or the refusal when
/// the photo holds no more. An offset of NaN asks for a source: `find_source`
/// is asked for one (the engine's search, given `op`), and where it finds none
/// the spot copies from its [`fallback`](RetouchOp::fallback_offset). The
/// front end adds the spot and selects it.
pub fn spot_to_add(
    ops: &[RetouchOp],
    mut op: RetouchOp,
    find_source: impl FnOnce(&RetouchOp) -> Option<[f32; 2]>,
) -> Result<RetouchOp, retouch::SpotsFull> {
    retouch::room_for_another(ops)?;
    if op.offset[0].is_nan() {
        op.offset = find_source(&op).unwrap_or_else(|| op.fallback_offset());
    }
    Ok(op)
}

/// The sources `/` has already offered for the selected spot, so it moves on
/// to new ones. A front end clears them when the selection changes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TriedSources {
    offsets: Vec<[f32; 2]>,
}
impl TriedSources {
    /// What `/` looks past for `op`, the selected spot: every source offered
    /// for it so far, its own now among them. None for a Generate spot, whose
    /// source is its patch.
    pub fn next(&mut self, op: &RetouchOp) -> Option<&[[f32; 2]]> {
        if op.is_generated() {
            return None;
        }
        if !self.offsets.contains(&op.offset) {
            self.offsets.push(op.offset);
        }
        Some(&self.offsets)
    }
    pub fn clear(&mut self) {
        self.offsets.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rawmakase_model::model::retouch::{MAX_SIZE, MIN_SIZE};

    fn spot(mode: RetouchMode, radius: f32) -> RetouchOp {
        RetouchOp {
            mode,
            shape: RetouchShape::Spot {
                center: [0.5, 0.5],
                radius,
            },
            feather: 0.5,
            opacity: 1.,
            offset: [0.1, 0.],
            patch: None,
        }
    }

    #[test]
    fn a_new_spot_takes_the_brush() {
        let brush = Brush {
            mode: RetouchMode::Clone,
            size: 0.03,
            feather: 0.2,
            opacity: 0.7,
        };
        let op = brush.spot([0.25, 0.5], [0.1, 0.]);
        assert_eq!(
            op,
            RetouchOp {
                mode: RetouchMode::Clone,
                shape: RetouchShape::Spot {
                    center: [0.25, 0.5],
                    radius: 0.03,
                },
                feather: 0.2,
                opacity: 0.7,
                offset: [0.1, 0.],
                patch: None,
            }
        );
        let area = brush.brushed(Stroke::new([0.2, 0.1]), [0., 0.2]);
        assert_eq!(area.radius(), 0.03);
        assert_eq!(area.pin(), [0.2, 0.1]);
        assert_eq!((area.feather, area.opacity), (0.2, 0.7));
        assert_eq!(
            Brush::default(),
            Brush {
                mode: RetouchMode::Heal,
                size: 0.012,
                feather: 0.5,
                opacity: 1.,
            }
        );
    }

    #[test]
    fn steps_size_the_brush_and_the_selected_spot_within_the_sizes() {
        let mut brush = Brush::default();
        let mut op = spot(RetouchMode::Heal, 0.02);
        brush.step(Adjust::Size, Steps::Larger, Some(&mut op));
        assert_eq!(brush.size, 0.012 * 1.15);
        assert_eq!(op.radius(), 0.02 * 1.15);
        brush.step(Adjust::Size, Steps::Notches(-40.), Some(&mut op));
        assert_eq!((brush.size, op.radius()), (0.001, 0.001));
        brush.step(Adjust::Size, Steps::Notches(40.), None);
        assert_eq!(brush.size, 0.25);
        brush.step(Adjust::Feather, Steps::Smaller, Some(&mut op));
        assert_eq!((brush.feather, op.feather), (0.5 - 0.1, 0.5 - 0.1));
        brush.step(Adjust::Feather, Steps::Notches(20.), Some(&mut op));
        assert_eq!((brush.feather, op.feather), (1., 1.));
        // A Generate spot keeps its size, and its Feather steps.
        let mut generated = spot(RetouchMode::Generate, 0.02);
        brush.step(Adjust::Size, Steps::Smaller, Some(&mut generated));
        assert_eq!(generated.radius(), 0.02);
        brush.step(Adjust::Feather, Steps::Smaller, Some(&mut generated));
        assert_eq!(generated.feather, 0.5 - 0.1);
    }

    #[test]
    fn notches_that_are_not_a_number_leave_the_brush_and_spot_valid() {
        let mut brush = Brush::default();
        let mut op = spot(RetouchMode::Heal, 0.02);
        for adjust in [Adjust::Size, Adjust::Feather] {
            brush.step(adjust, Steps::Notches(f32::NAN), Some(&mut op));
        }
        assert_eq!(brush, Brush::default());
        assert_eq!((op.radius(), op.feather), (0.02, 0.5));
        op.validate().unwrap();
        // Infinite notches step to the limits, as they always have.
        brush.step(Adjust::Size, Steps::Notches(f32::INFINITY), Some(&mut op));
        assert_eq!((brush.size, op.radius()), (MAX_SIZE, MAX_SIZE));
        brush.step(
            Adjust::Size,
            Steps::Notches(f32::NEG_INFINITY),
            Some(&mut op),
        );
        assert_eq!((brush.size, op.radius()), (MIN_SIZE, MIN_SIZE));
    }

    #[test]
    fn a_stroke_lays_dabs_a_quarter_of_the_size_apart_in_long_edge_units() {
        // A 3:2 photo: a long edge is 1 across and 1.5 down.
        let mut stroke = Stroke::new([0.5, 0.5]);
        stroke.drag_to([0.5 + 0.024, 0.5], 0.1, LongEdge::new(1.5));
        assert_eq!(stroke.dabs().len(), 1, "short of a quarter of 0.1");
        stroke.drag_to([0.5 + 0.026, 0.5], 0.1, LongEdge::new(1.5));
        assert_eq!(stroke.dabs().len(), 2);
        // 0.036 down is 0.024 long edges, short of 0.025; 0.038 is past it.
        stroke.drag_to([0.526, 0.5 + 0.036], 0.1, LongEdge::new(1.5));
        assert_eq!(stroke.dabs().len(), 2);
        stroke.drag_to([0.526, 0.5 + 0.038], 0.1, LongEdge::new(1.5));
        assert_eq!(stroke.dabs().len(), 3);
        // Upright, a long edge is 1 down and 1.5 across.
        let mut upright = Stroke::new([0.5, 0.5]);
        upright.drag_to([0.5 + 0.026, 0.5], 0.1, LongEdge::new(2. / 3.));
        assert_eq!(upright.dabs().len(), 1);
        upright.drag_to([0.5 + 0.0376, 0.5], 0.1, LongEdge::new(2. / 3.));
        assert_eq!(upright.into_dabs(), [[0.5, 0.5], [0.5 + 0.0376, 0.5]]);
    }

    /// The step from the last dab is measured with [`LongEdge::to`], the
    /// frame's own conversion, not a copy of it: on a 3:2 photo, `0.0100004`
    /// down is `0.006666939` long edges, which dividing by the aspect, as the
    /// copy did, made one bit shorter.
    #[test]
    fn a_stroke_measures_its_spacing_in_long_edge_units() {
        let units = LongEdge::new(1.5);
        let at = [0.5, 0.5100004];
        let size = 0.026667755f32;
        let [dx, dy] = units.to([0., at[1] - 0.5]);
        assert_eq!(dx.hypot(dy), size * 0.25);
        let mut stroke = Stroke::new([0.5, 0.5]);
        stroke.drag_to(at, size, units);
        assert_eq!(stroke.dabs(), [[0.5, 0.5], at]);
    }

    #[test]
    fn a_stroke_stops_at_the_longest_path_kept() {
        let mut stroke = Stroke::new([0., 0.]);
        for i in 1..MAX_POINTS + 10 {
            stroke.drag_to([i as f32 * 0.001, 0.], 0.001, LongEdge::new(1.));
        }
        assert_eq!(stroke.dabs().len(), MAX_POINTS);
    }

    #[test]
    fn a_press_moves_a_spot_its_source_or_places_one() {
        let heal = spot(RetouchMode::Heal, 0.02);
        let generated = spot(RetouchMode::Generate, 0.02);
        let ops = [heal.clone(), generated];
        let at = [0.5, 0.5];
        let Press::Select(0, Some(drag)) = press(&ops, Some(Target::Spot(0)), at, false) else {
            panic!("a spot moves");
        };
        let moved = drag.update([0.6, 0.45], &heal);
        assert_eq!(moved.pin(), [0.5 + (0.6 - 0.5), 0.5 + (0.45 - 0.5)]);
        assert_eq!(moved.offset, [0.1 - (0.6 - 0.5), -(0.45 - 0.5)]);
        // A Generate spot is selected and never moved.
        assert!(matches!(
            press(&ops, Some(Target::Spot(1)), at, false),
            Press::Select(1, None)
        ));
        let Press::Source(drag) = press(&ops, Some(Target::Source(0)), at, false) else {
            panic!("its source moves");
        };
        let moved = drag.update([0.55, 0.5], &heal);
        assert_eq!(
            (moved.pin(), moved.offset),
            (heal.pin(), [0.1 + (0.55 - 0.5), 0.])
        );
        // The command key places a spot whatever is under the press, and its
        // source follows the pointer.
        let Press::Place(drag) = press(&ops, Some(Target::Spot(1)), at, true) else {
            panic!("a spot is placed");
        };
        let placed = Brush::default().spot(at, [0., 0.]);
        assert_eq!(
            drag.update([0.7, 0.4], &placed).offset,
            [0.7 - 0.5, 0.4 - 0.5]
        );
        assert!(matches!(press(&ops, None, at, false), Press::Paint(_)));
    }

    #[test]
    fn a_new_spot_finds_a_source_or_falls_back_within_the_limit() {
        let brush = Brush::default();
        let asked = brush.spot([0.5, 0.5], [f32::NAN; 2]);
        let found = spot_to_add(&[], asked.clone(), |op| {
            assert_eq!(op.pin(), [0.5, 0.5]);
            Some([0.1, 0.2])
        });
        assert_eq!(found.unwrap().offset, [0.1, 0.2]);
        let fallen = spot_to_add(&[], asked.clone(), |_| None).unwrap();
        assert_eq!(fallen.offset, asked.fallback_offset());
        // A source given is kept, and none is looked for.
        let placed = brush.spot([0.5, 0.5], [0., 0.]);
        let kept = spot_to_add(&[], placed, |_| panic!("no search")).unwrap();
        assert_eq!(kept.offset, [0., 0.]);
        let full = vec![kept; retouch::MAX_OPS];
        assert_eq!(
            spot_to_add(&full, asked, |_| panic!("no search")),
            Err(retouch::SpotsFull)
        );
    }

    #[test]
    fn slash_looks_past_every_source_offered() {
        let mut tried = TriedSources::default();
        let mut op = spot(RetouchMode::Heal, 0.02);
        assert_eq!(tried.next(&op), Some(&[[0.1, 0.]][..]));
        op.offset = [0., 0.1];
        assert_eq!(tried.next(&op), Some(&[[0.1, 0.], [0., 0.1]][..]));
        op.offset = [0.1, 0.];
        assert_eq!(tried.next(&op).map(<[_]>::len), Some(2));
        assert_eq!(tried.next(&spot(RetouchMode::Generate, 0.02)), None);
        tried.clear();
        assert_eq!(tried, TriedSources::default());
    }

    #[test]
    fn the_drawer_shows_and_sets_the_selected_spot_and_the_brush_follows() {
        let mut brush = Brush::default();
        let mut op = spot(RetouchMode::Clone, 0.02);
        assert_eq!(brush.shown_mode(Some(&op)), RetouchMode::Clone);
        assert_eq!(brush.shown_mode(None), RetouchMode::Heal);
        assert_eq!(
            brush.shown(Some(&op)),
            Settings {
                size: 0.02,
                feather: 0.5,
                opacity: 1.
            }
        );
        let set = Settings {
            size: 0.03,
            feather: 0.2,
            opacity: 0.6,
        };
        brush.set(set, Some(&mut op), true);
        assert_eq!(brush.shown(Some(&op)), set);
        assert_eq!(brush.shown(None), set);
        // A value only previewed leaves the brush.
        let previewed = Settings { size: 0.04, ..set };
        brush.set(previewed, Some(&mut op), false);
        assert_eq!((op.radius(), brush.size), (0.04, 0.03));
        // A Generate spot keeps its size, and the brush keeps its own.
        let mut generated = spot(RetouchMode::Generate, 0.02);
        brush.set(previewed, Some(&mut generated), true);
        assert_eq!((generated.radius(), generated.feather), (0.02, 0.2));
        assert_eq!(brush.size, 0.03);
        // Heal and Clone trade places; Generate is no choice.
        brush.choose_mode(RetouchMode::Heal, Some(&mut op));
        assert_eq!(
            (brush.mode, op.mode),
            (RetouchMode::Heal, RetouchMode::Heal)
        );
        brush.choose_mode(RetouchMode::Clone, Some(&mut generated));
        assert_eq!(
            (brush.mode, generated.mode),
            (RetouchMode::Clone, RetouchMode::Generate)
        );
        brush.choose_mode(RetouchMode::Generate, Some(&mut op));
        assert_eq!(
            (brush.mode, op.mode),
            (RetouchMode::Clone, RetouchMode::Heal)
        );
    }

    /// A Generate spot's source is its patch: a press on where its source
    /// handle would be selects it, as a press on the spot does, and never
    /// starts a drag that rewrites its offset.
    #[test]
    fn a_press_on_a_generate_spot_s_source_selects_it() {
        let ops = [spot(RetouchMode::Generate, 0.02)];
        assert!(matches!(
            press(&ops, Some(Target::Source(0)), [0.5, 0.5], false),
            Press::Select(0, None)
        ));
    }

    /// A target past the spots (a hit test from before they changed) is no
    /// target: the press paints, and nothing panics.
    #[test]
    fn a_press_on_a_spot_no_longer_there_paints() {
        let ops = [spot(RetouchMode::Heal, 0.02)];
        for target in [Target::Spot(1), Target::Source(1)] {
            assert!(matches!(
                press(&ops, Some(target), [0.5, 0.5], false),
                Press::Paint(_)
            ));
        }
    }
}
