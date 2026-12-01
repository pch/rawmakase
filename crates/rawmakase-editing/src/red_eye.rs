//! The Red Eye tool, apart from whatever draws it: the type the Type menu shows
//! and a new correction gets, the circle a click looks for a pupil within, with
//! its sizes, which `[`, `]` and the mouse wheel step ([`crate::steps`]), what
//! a click ([`click`]) and a drag ([`CorrectionDrag`]) on the photo do, a new
//! correction's search for its pupil ([`Search`]), and what the drawer's Type
//! and Add Catchlight do to the selected correction, with History's name for it
//! ([`finish_edit`]). The circle is the tool's, never stored. What a new
//! correction takes from the selected one, the largest pupil and the correction
//! limit are the model's ([`model::red_eye`](rawmakase_model::model::red_eye));
//! finding the pupil in the photo's pixels is the engine's.
//!
//! The circle's radius is a fraction of the photo's long edge.
use crate::history::Step;
use crate::steps::Steps;
use rawmakase_model::model::image_frame::LongEdge;
use rawmakase_model::model::red_eye::{
    CorrectionsFull, DEFAULT_CATCHLIGHT, EyeKind, EyeType, MAX_RADIUS, RedEyeOp, room_for_another,
};

/// The click circle's radius until the user sizes it, and the smallest it is
/// sized to. The largest is the model's [`MAX_RADIUS`], the largest a pupil
/// can be.
pub const DEFAULT_CIRCLE: f32 = 0.02;
pub const MIN_CIRCLE: f32 = 0.002;

/// `radius` kept within the circle's sizes, [`MIN_CIRCLE`] to [`MAX_RADIUS`].
pub fn clamp_circle(radius: f32) -> f32 {
    radius.clamp(MIN_CIRCLE, MAX_RADIUS)
}

/// The type the Type menu shows, which a new correction gets: the selected
/// correction's, or with none selected `chosen`, the type last chosen.
pub fn shown_type(chosen: EyeType, selected: Option<&RedEyeOp>) -> EyeType {
    selected.map_or(chosen, |op| EyeType::of(op.kind))
}

/// The click circle's `radius` stepped by `[`, `]` or the wheel, within the
/// circle's sizes.
pub fn step_circle(radius: f32, steps: Steps) -> f32 {
    clamp_circle(steps.scale(radius))
}

/// How far from a click to look for a pupil, for a circle of `radius`: no
/// farther than the largest pupil a correction can have.
pub(crate) fn search_radius(radius: f32) -> f32 {
    radius.min(MAX_RADIUS)
}

/// A new correction's search for its pupil, from a click or a drag placed
/// off every correction: what to look for and where. The engine finds the
/// pupil; [`Search::correction`] makes the correction over it.
#[derive(Clone, Debug)]
pub struct Search {
    kind: EyeKind,
    center: [f32; 2],
    radius: f32,
    /// The correction selected when the search began, whose settings the new
    /// one takes.
    selected: Option<RedEyeOp>,
}
impl Search {
    /// The search for a correction centred at image-space `center` with a
    /// click circle of `circle`, among the photo's corrections `ops`, with
    /// `selected` the selected one's index and `chosen` the Type menu's
    /// choice. Refused when the photo holds no more corrections.
    pub fn new(
        ops: &[RedEyeOp],
        selected: Option<usize>,
        chosen: EyeType,
        center: [f32; 2],
        circle: f32,
    ) -> Result<Self, CorrectionsFull> {
        room_for_another(ops)?;
        let selected = selected.and_then(|i| ops.get(i)).cloned();
        Ok(Self {
            kind: shown_type(chosen, selected.as_ref()).new_kind(),
            center,
            radius: search_radius(circle),
            selected,
        })
    }
    /// What the new correction corrects, and so what kind of pupil to find.
    pub fn kind(&self) -> EyeKind {
        self.kind
    }
    /// Where to look, image space.
    pub fn center(&self) -> [f32; 2] {
        self.center
    }
    /// How far from [`Self::center`] to look, as a fraction of the long edge.
    pub fn radius(&self) -> f32 {
        self.radius
    }
    /// The correction over the pupil found, with semi-axes `radius` and
    /// `correlation` about `center` as [`RedEyeOp`] keeps them, taking the
    /// selected correction's settings ([`RedEyeOp::new`]); refused when it
    /// isn't one a recipe can keep ([`RedEyeOp::validate`]).
    pub fn correction(
        self,
        center: [f32; 2],
        radius: [f32; 2],
        correlation: f32,
    ) -> Result<RedEyeOp, InvalidCorrection> {
        let op = RedEyeOp::new(
            self.kind,
            center,
            radius,
            correlation,
            self.selected.as_ref(),
        );
        op.validate().map_err(|_| InvalidCorrection)?;
        Ok(op)
    }
    /// Lightroom's warning when no pupil is found.
    pub fn not_found(&self) -> String {
        format!(
            "Unable to find {}. Be sure to use an area that includes the entire eye.",
            self.kind.name().to_lowercase()
        )
    }
}

/// Why a pupil found makes no correction: the ellipse over it is one a
/// recipe can't keep ([`RedEyeOp::validate`]), as too large a pupil is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidCorrection;

impl InvalidCorrection {
    /// The sentence to show the user: [`RedEyeOp::validate`]'s.
    pub fn message(self) -> String {
        "Invalid red eye correction".to_string()
    }
}

impl std::fmt::Display for InvalidCorrection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

impl std::error::Error for InvalidCorrection {}

/// The Type chosen in the drawer for `op`, the selected correction: it
/// becomes that type, a pet eye with Lightroom's catchlight, pulled in to
/// the pupil.
pub fn set_type(op: &mut RedEyeOp, eye: EyeType) {
    op.kind = eye.new_kind();
    op.fit_catchlight();
}

/// Add Catchlight switched for `op`, a pet eye: on at Lightroom's place, or
/// off. A red eye has none, and is left. [`finish_edit`] pulls the catchlight
/// in to the pupil.
pub fn switch_catchlight(op: &mut RedEyeOp, on: bool) {
    if let EyeKind::Pet { catchlight } = &mut op.kind {
        *catchlight = on.then_some(DEFAULT_CATCHLIGHT);
    }
}

/// Ends a frame of the drawer's edits to `op`, the selected correction,
/// which was `before` when the frame began: a catchlight past the pupil's
/// edge is pulled in to it, and a change gets History's step for it
/// ([`update_step`]). A front end calls it once a frame, after the drawer's
/// controls.
///
/// Pulling a catchlight in is not yet idempotent: on a correction nobody
/// touched, a catchlight already pulled in to a strongly tilted pupil can
/// move again by the last bit, and this returns a step for it, until the
/// model's fit settles.
pub fn finish_edit(op: &mut RedEyeOp, before: &RedEyeOp) -> Option<Step> {
    op.fit_catchlight();
    (op != before).then(|| update_step(op.kind))
}

/// History's step for a change to a correction of `kind` in the drawer:
/// "Update Red Eye Correction", or "Update Pet Eye Correction".
pub fn update_step(kind: EyeKind) -> Step {
    Step::new(
        crate::history::red_eye_step_name("Update", kind),
        String::new(),
    )
}

/// What a press or a click on the photo is on, as the front end's hit test
/// finds it: the selected pet eye's catchlight handle, which can lie outside
/// its ellipse and comes first, or a correction (an index into the photo's).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Catchlight,
    Correction(usize),
}

/// What a click does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Click {
    /// On the catchlight: nothing.
    Nothing,
    /// On a correction: it is selected.
    Select(usize),
    /// Off every correction: one is added for the pupil around the click.
    Add,
}

/// What a click on `target` does.
pub fn click(target: Option<Target>) -> Click {
    match target {
        Some(Target::Catchlight) => Click::Nothing,
        Some(Target::Correction(i)) => Click::Select(i),
        None => Click::Add,
    }
}

/// A drag on the photo in progress, which a front end keeps between pointer
/// events. It doesn't know which correction it moves: the front end applies
/// it to the selected one, and drops it when the selection changes some other
/// way.
#[derive(Clone, Debug)]
pub struct CorrectionDrag {
    kind: DragKind,
}
#[derive(Clone, Debug)]
enum DragKind {
    /// Begun off every correction: one is placed where it began, on release.
    Place([f32; 2]),
    /// Moving the selected correction, from the pointer's image-space position
    /// at the press and the correction then.
    Move { start: [f32; 2], original: RedEyeOp },
    /// Placing the selected pet eye's catchlight.
    Catchlight,
}
impl CorrectionDrag {
    /// The drag a press at image-space `at` on `target` starts, among the
    /// photo's corrections `ops`. A correction pressed is selected (the front
    /// end selects it, only when [`placing`](Self::placing) is `None`, since a
    /// target no longer among `ops` starts a placing drag) and moves with the
    /// drag; the catchlight follows the
    /// pointer; a press off every correction places one where it began, on
    /// release, at the circle's size and not the drag's, as in Lightroom. A
    /// target that is no correction of `ops` (a hit test from before they
    /// changed) counts as none.
    pub fn pressed(ops: &[RedEyeOp], target: Option<Target>, at: [f32; 2]) -> Self {
        let kind = match target {
            Some(Target::Catchlight) => DragKind::Catchlight,
            Some(Target::Correction(i)) => match ops.get(i) {
                Some(op) => DragKind::Move {
                    start: at,
                    original: op.clone(),
                },
                None => DragKind::Place(at),
            },
            None => DragKind::Place(at),
        };
        Self { kind }
    }
    /// Where a correction is to be placed on release, for a drag begun off
    /// every correction; the front end can draw the circle there meanwhile.
    pub fn placing(&self) -> Option<[f32; 2]> {
        match self.kind {
            DragKind::Place(at) => Some(at),
            _ => None,
        }
    }
    /// The pointer is now at image-space `at`, on a photo of long-edge units
    /// `units`: `selected`, the selected correction, is moved by the pointer's
    /// travel since the press, or its catchlight placed under the pointer,
    /// kept within the pupil. A drag that places a correction changes nothing
    /// until release ([`Self::placing`]), and leaves `selected` alone.
    pub fn update(&self, at: [f32; 2], units: LongEdge, selected: &mut RedEyeOp) {
        match &self.kind {
            DragKind::Place(_) => {}
            DragKind::Move { start, original } => {
                let mut op = original.clone();
                op.translate([at[0] - start[0], at[1] - start[1]]);
                *selected = op;
            }
            DragKind::Catchlight => selected.set_catchlight(at, units),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rawmakase_model::model::red_eye::MAX_OPS;

    #[test]
    fn the_type_shown_is_the_selected_correction_s() {
        let pet = RedEyeOp::new(EyeType::Pet.new_kind(), [0.5, 0.5], [0.01, 0.01], 0., None);
        assert_eq!(shown_type(EyeType::Red, Some(&pet)), EyeType::Pet);
        assert_eq!(shown_type(EyeType::Red, None), EyeType::Red);
        let red = RedEyeOp {
            kind: EyeKind::Red,
            ..pet
        };
        assert_eq!(shown_type(EyeType::Pet, Some(&red)), EyeType::Red);
    }

    #[test]
    fn the_circle_steps_within_its_sizes() {
        let larger = step_circle(DEFAULT_CIRCLE, Steps::Larger);
        assert_eq!(larger.to_bits(), (DEFAULT_CIRCLE * 1.15).to_bits());
        let smaller = step_circle(DEFAULT_CIRCLE, Steps::Smaller);
        assert_eq!(smaller.to_bits(), (DEFAULT_CIRCLE * (1. / 1.15)).to_bits());
        assert_eq!(step_circle(0.2, Steps::Notches(10.)), MAX_RADIUS);
        assert_eq!(step_circle(0.003, Steps::Notches(-10.)), MIN_CIRCLE);
        assert_eq!(clamp_circle(0.001), MIN_CIRCLE);
        assert_eq!(clamp_circle(0.3), MAX_RADIUS);
        assert_eq!(clamp_circle(DEFAULT_CIRCLE), DEFAULT_CIRCLE);
        assert_eq!(
            step_circle(DEFAULT_CIRCLE, Steps::Notches(f32::NAN)),
            DEFAULT_CIRCLE
        );
        assert_eq!(search_radius(0.4), MAX_RADIUS);
        assert_eq!(search_radius(0.06), 0.06);
    }

    #[test]
    fn a_press_moves_a_correction_its_catchlight_or_places_one() {
        let units = LongEdge::new(1.5);
        let pet = RedEyeOp::new(EyeType::Pet.new_kind(), [0.5, 0.5], [0.02, 0.02], 0., None);
        let ops = [pet.clone()];
        let at = [0.5, 0.5];
        let drag = CorrectionDrag::pressed(&ops, Some(Target::Correction(0)), at);
        assert_eq!(drag.placing(), None);
        let mut op = pet.clone();
        drag.update([0.52, 0.49], units, &mut op);
        assert_eq!(op.center, [0.5 + (0.52 - 0.5), 0.5 + (0.49 - 0.5)]);
        let drag = CorrectionDrag::pressed(&ops, Some(Target::Catchlight), at);
        let mut op = pet.clone();
        drag.update([0.505, 0.5], units, &mut op);
        let mut placed = pet.clone();
        placed.set_catchlight([0.505, 0.5], units);
        assert_eq!(op, placed);
        let drag = CorrectionDrag::pressed(&ops, None, at);
        assert_eq!(drag.placing(), Some(at));
        let mut op = pet.clone();
        drag.update([0.6, 0.6], units, &mut op);
        assert_eq!(op, pet, "placing changes nothing until release");
        assert_eq!(click(Some(Target::Catchlight)), Click::Nothing);
        assert_eq!(click(Some(Target::Correction(0))), Click::Select(0));
        assert_eq!(click(None), Click::Add);
    }

    #[test]
    fn a_new_correction_searches_with_the_selected_one_s_type_and_settings() {
        let pet = RedEyeOp {
            pupil_size: 0.8,
            ..RedEyeOp::new(EyeType::Pet.new_kind(), [0.2, 0.2], [0.02, 0.02], 0., None)
        };
        let ops = [pet];
        let search = Search::new(&ops, Some(0), EyeType::Red, [0.5, 0.5], 0.4).unwrap();
        assert_eq!(search.kind(), EyeType::Pet.new_kind());
        assert_eq!((search.center(), search.radius()), ([0.5, 0.5], MAX_RADIUS));
        assert_eq!(
            search.not_found(),
            "Unable to find pet eye. Be sure to use an area that includes the entire eye."
        );
        let op = search.correction([0.5, 0.5], [0.01, 0.01], 0.).unwrap();
        assert_eq!((op.pupil_size, op.kind), (0.8, EyeType::Pet.new_kind()));
        // With none selected, the Type menu's choice and the defaults.
        let search = Search::new(&ops, None, EyeType::Red, [0.5, 0.5], 0.02).unwrap();
        assert_eq!((search.kind(), search.radius()), (EyeKind::Red, 0.02));
        let too_large = RedEyeOp::new(EyeKind::Red, [0.5, 0.5], [0.3, 0.01], 0., None);
        assert_eq!(
            search.correction([0.5, 0.5], [0.3, 0.01], 0.),
            Err(InvalidCorrection)
        );
        assert_eq!(
            InvalidCorrection.to_string(),
            too_large.validate().unwrap_err().to_string()
        );
        let full = vec![ops[0].clone(); MAX_OPS];
        assert!(Search::new(&full, None, EyeType::Red, [0.5, 0.5], 0.02).is_err());
    }

    #[test]
    fn the_drawer_changes_the_type_and_catchlight_and_names_the_step() {
        let red = RedEyeOp::new(EyeKind::Red, [0.5, 0.5], [0.02, 0.02], 0.95, None);
        let mut op = red.clone();
        set_type(&mut op, EyeType::Pet);
        // Lightroom's catchlight lies past this tilted pupil's edge.
        let EyeKind::Pet {
            catchlight: Some(c),
        } = op.kind
        else {
            panic!("{op:?}");
        };
        assert_ne!(c, DEFAULT_CATCHLIGHT);
        op.validate().unwrap();
        let before = op.clone();
        switch_catchlight(&mut op, false);
        assert_eq!(op.kind, EyeKind::Pet { catchlight: None });
        let step = finish_edit(&mut op, &before).unwrap();
        assert_eq!(
            (step.name.as_str(), step.value.as_str()),
            ("Update Pet Eye Correction", "")
        );
        let unchanged = op.clone();
        assert!(finish_edit(&mut op, &unchanged).is_none());
        switch_catchlight(&mut op, true);
        finish_edit(&mut op, &unchanged).unwrap();
        op.validate().unwrap();
        let mut red = red;
        switch_catchlight(&mut red, true);
        assert_eq!(red.kind, EyeKind::Red);
        assert_eq!(update_step(EyeKind::Red).name, "Update Red Eye Correction");
    }

    /// A correction past the photo's (a hit test from before they changed)
    /// is no target: the press places one, and nothing panics.
    #[test]
    fn a_press_on_a_correction_no_longer_there_places_one() {
        let drag = CorrectionDrag::pressed(&[], Some(Target::Correction(0)), [0.5, 0.5]);
        assert_eq!(drag.placing(), Some([0.5, 0.5]));
    }
}
