//! Bounded edit history; a pointer gesture is a single transaction. Each step
//! is named, like Lightroom's History panel ("Exposure +0.50").
use model::recipe::Recipe;
use model::saved_history::{SavedHistory, SavedStep};
use rawmakase_model::model;
use std::collections::VecDeque;

const LIMIT: usize = 100;

/// A History panel entry: what changed, and its new value when there is one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Step {
    pub name: String,
    pub value: String,
    /// Identifies the state this step leaves, set when it is recorded.
    state: u64,
}
impl Step {
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
            state: 0,
        }
    }
}

/// A step as [`History::steps`] lists it, with the state it leaves; it reads
/// as the [`Step`] it lists.
#[derive(Clone, Copy, Debug)]
pub struct Row<'a> {
    step: &'a Step,
    at: Mark,
}
impl<'a> Row<'a> {
    /// The History state this step leaves, as [`crate::EditSession::jump`]
    /// and [`History::state`] take it.
    pub fn at(&self) -> Mark {
        self.at
    }
    /// The step listed, borrowed for as long as History is, where reading
    /// it through the row borrows it only as long as the row.
    pub fn step(&self) -> &'a Step {
        self.step
    }
}
impl std::ops::Deref for Row<'_> {
    type Target = Step;
    fn deref(&self) -> &Step {
        self.step
    }
}

/// A state in History: how many steps are applied, counted from the first
/// step ever recorded so it holds when old steps are dropped, and which
/// state that is, since after undoing and editing the same count can name
/// another branch. A listed step gives the state it leaves ([`Row::at`]),
/// and [`History::start`] the one before the first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Mark {
    applied: usize,
    state: u64,
}

/// A change to the recipe for a program's undo log ([`History::logged`]): a
/// recorded step or a click in the History panel, with the History positions
/// around it.
#[derive(Clone, Debug, PartialEq)]
pub struct Recorded {
    /// Its number from the log's clock, which orders it among the program's
    /// other commands.
    pub sequence: u64,
    pub before: Recipe,
    pub after: Recipe,
    pub at_before: Mark,
    pub at_after: Mark,
    /// A click in the History panel rather than an edit.
    pub click: bool,
}

pub struct History {
    /// Tells this photo's History apart from earlier ones, e.g. after the
    /// photo was opened again.
    id: u64,
    /// Steps dropped from the front to stay within the limit, and the state
    /// the oldest remaining one starts from.
    dropped: usize,
    origin: u64,
    /// The changes kept for a program's undo log, when it keeps one.
    log: Option<Log>,
    /// States before each step, oldest first, with the step that left them.
    undo: VecDeque<(Recipe, Step)>,
    /// States after each undone step, the next one last.
    redo: Vec<(Recipe, Step)>,
    gesture: Option<Recipe>,
    /// The name for the next recorded step; otherwise it is derived.
    label: Option<Step>,
}
impl Default for History {
    fn default() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self {
            id: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            dropped: 0,
            // Unique, as every state is, so a mark from another History never
            // names this one's start.
            origin: next_state(),
            log: None,
            undo: VecDeque::new(),
            redo: Vec::new(),
            gesture: None,
            label: None,
        }
    }
}
/// The changes History recorded and not yet taken, for a program that keeps
/// one undo log across its edits and its other commands (RAWmakase's desktop
/// merges them with its catalog's), each numbered by the program's `clock`
/// so the program can put them in order with its own.
struct Log {
    clock: fn() -> u64,
    recorded: Vec<Recorded>,
}

/// A new state identity for a step.
fn next_state() -> u64 {
    static STATES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    STATES.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}
impl History {
    /// History as saved with the photo's edit: undone steps are kept, so they can
    /// still be redone after the photo opens again, as in Lightroom.
    ///
    /// A drag still in progress is saved as the step it will become, without being
    /// recorded yet, so a save that fails leaves the drag going.
    pub fn saved(&self, current: &Recipe) -> SavedHistory {
        let gesture = self.gesture.as_ref().filter(|before| *before != current);
        let mut done: Vec<_> = self
            .undo
            .iter()
            .map(|(r, step)| (r, step.clone()))
            .collect();
        if let Some(before) = gesture {
            let step = self
                .label
                .clone()
                .unwrap_or_else(|| describe(before, current));
            done.push((before, step));
        }
        let mut steps: Vec<SavedStep> = done
            .iter()
            .enumerate()
            .map(|(i, (_, step))| SavedStep {
                name: step.name.clone(),
                value: step.value.clone(),
                recipe: done.get(i + 1).map_or(current, |(r, _)| r).clone(),
            })
            .collect();
        // Finishing the drag will drop the steps undone before it.
        if gesture.is_none() {
            steps.extend(self.redo.iter().rev().map(|(r, step)| SavedStep {
                name: step.name.clone(),
                value: step.value.clone(),
                recipe: r.clone(),
            }));
        }
        SavedHistory {
            origin: done.first().map_or(current, |(r, _)| *r).clone(),
            steps,
            applied: done.len(),
        }
    }
    /// History restored from `saved` for an edit now at `current`. When the edit was
    /// changed since (Undo after moving to another photo, or a sidecar import), that change
    /// becomes the latest step, as Lightroom adds one.
    pub fn restored(saved: SavedHistory, current: &Recipe) -> Self {
        Self::default().with_saved(saved, current)
    }
    /// History that keeps what it records for a program's undo log (see
    /// [`Self::take_recorded`]), each change numbered by `clock`.
    pub fn logged(clock: fn() -> u64) -> Self {
        Self {
            log: Some(Log {
                clock,
                recorded: Vec::new(),
            }),
            ..Self::default()
        }
    }
    /// This History, empty, given the steps of `saved` for an edit now at
    /// `current`, as [`Self::restored`] describes.
    pub(crate) fn with_saved(self, saved: SavedHistory, current: &Recipe) -> Self {
        let mut history = self;
        let SavedHistory {
            origin,
            steps,
            applied,
        } = saved;
        let applied = applied.min(steps.len());
        // Oldest steps beyond the limit are dropped, as when they were recorded.
        let skip = applied.saturating_sub(LIMIT);
        let mut before = if skip == 0 {
            origin
        } else {
            steps[skip - 1].recipe.clone()
        };
        let mut redo = Vec::new();
        for (i, saved) in steps.into_iter().enumerate().skip(skip) {
            let step = Step {
                name: saved.name,
                value: saved.value,
                state: next_state(),
            };
            if i < applied {
                history
                    .undo
                    .push_back((std::mem::replace(&mut before, saved.recipe), step));
            } else {
                redo.push((saved.recipe, step));
            }
        }
        history.dropped = skip;
        history.origin = next_state();
        history.redo = redo.into_iter().rev().collect();
        if before != *current {
            let mut shown = before;
            let step = describe(&shown, current);
            history.set(current, &mut shown, step);
        }
        history
    }
    pub fn id(&self) -> u64 {
        self.id
    }
    /// How many of the oldest steps were dropped to stay within the limit.
    #[cfg(test)]
    fn dropped(&self) -> usize {
        self.dropped
    }
    /// The state before the oldest step kept: the row a History listing
    /// shows below its steps.
    pub fn start(&self) -> Mark {
        Mark {
            applied: self.dropped,
            state: self.origin,
        }
    }
    /// The state applied now.
    pub fn mark(&self) -> Mark {
        Mark {
            applied: self.dropped + self.undo.len(),
            state: self.undo.back().map_or(self.origin, |(_, s)| s.state),
        }
    }
    /// The changes made since the last call, for the program's undo log;
    /// none when this History keeps no log ([`Self::logged`]).
    pub fn take_recorded(&mut self) -> Vec<Recorded> {
        self.log
            .as_mut()
            .map(|log| std::mem::take(&mut log.recorded))
            .unwrap_or_default()
    }
    /// Keeps `change`, numbered, for the program's undo log, if it keeps one.
    fn log(&mut self, change: impl FnOnce(u64) -> Recorded) {
        if let Some(log) = &mut self.log {
            let sequence = (log.clock)();
            log.recorded.push(change(sequence));
        }
    }
    /// A click on a History step: goes to state `to`, recorded as one
    /// change. False when `to` is no longer in History, or is where it is.
    pub fn jump(&mut self, to: Mark, current: &mut Recipe) -> bool {
        let Some(index) = self.index_of(to) else {
            return false;
        };
        let (before, at_before) = (current.clone(), self.mark());
        if !self.go_to(index, current) {
            return false;
        }
        let at_after = self.mark();
        self.log(|sequence| Recorded {
            sequence,
            before,
            after: current.clone(),
            at_before,
            at_after,
            click: true,
        });
        true
    }
    /// Undo or redo from the shared log: back to state `at` when it is still
    /// here; otherwise `target` is set as a new step named `step`.
    pub fn restore(&mut self, at: Mark, target: &Recipe, current: &mut Recipe, step: Step) {
        // History's own states are kept up to date (e.g. by Upright's
        // analysis), so they win over the copy in the log.
        // Moves only when that state is still in History, so a miss leaves
        // History as it was and records the fallback from the state shown.
        if let Some(index) = self.index_of(at) {
            self.go_to(index, current);
        } else {
            self.set(target, current, step);
        }
    }
    /// Where state `at` is among the states History has, done and undone,
    /// counted as [`Self::steps`] lists them (0 is the oldest state kept),
    /// if History still has it.
    fn index_of(&self, at: Mark) -> Option<usize> {
        let index = at.applied.checked_sub(self.dropped)?;
        let state = if index == 0 {
            self.origin
        } else {
            self.undo
                .iter()
                .map(|(_, s)| s)
                .chain(self.redo.iter().rev().map(|(_, s)| s))
                .nth(index - 1)?
                .state
        };
        (state == at.state).then_some(index)
    }
    /// Sets `target` as a new step named `step`, without handing it to the
    /// shared undo log.
    pub fn set(&mut self, target: &Recipe, current: &mut Recipe, step: Step) {
        let before = std::mem::replace(current, target.clone());
        self.label(step);
        self.push(before, current);
    }
    /// [`Self::set`], as a step even when `target` is the edit as it is: Lightroom
    /// lists every read of a file's settings, whether or not it changed them.
    pub fn set_always(&mut self, target: &Recipe, current: &mut Recipe, step: Step) {
        let before = std::mem::replace(current, target.clone());
        self.label(step);
        self.push_step(before, current, true);
    }
    /// Names the step being made, e.g. by the slider being dragged.
    pub fn label(&mut self, step: Step) {
        self.label = Some(step);
    }
    /// Every step, oldest first, each with the state it leaves, and how many
    /// of them are applied.
    pub fn steps(&self) -> (Vec<Row<'_>>, usize) {
        let steps = self
            .undo
            .iter()
            .map(|(_, s)| s)
            .chain(self.redo.iter().rev().map(|(_, s)| s))
            .enumerate()
            .map(|(i, step)| Row {
                step,
                at: Mark {
                    applied: self.dropped + i + 1,
                    state: step.state,
                },
            })
            .collect();
        (steps, self.undo.len())
    }
    /// The edit at History state `at`, done or undone, with `current` the
    /// state applied now; `None` when History no longer has it. For Copy
    /// History Step Settings to Before.
    pub fn state(&self, at: Mark, current: &Recipe) -> Option<Recipe> {
        let applied = self.index_of(at)?;
        let now = self.undo.len();
        match applied.cmp(&now) {
            std::cmp::Ordering::Less => Some(self.undo[applied].0.clone()),
            std::cmp::Ordering::Equal => Some(current.clone()),
            std::cmp::Ordering::Greater => self
                .redo
                .iter()
                .rev()
                .nth(applied - now - 1)
                .map(|(r, _)| r.clone()),
        }
    }
    /// Undoes or redoes until `applied` steps are applied, as clicking a
    /// History step in Lightroom does. Later steps stay until a new edit.
    fn go_to(&mut self, applied: usize, current: &mut Recipe) -> bool {
        let mut moved = false;
        while self.undo.len() > applied && self.undo(current) {
            moved = true;
        }
        while self.undo.len() < applied && self.redo(current) {
            moved = true;
        }
        moved
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn in_gesture(&self) -> bool {
        self.gesture.is_some()
    }
    /// Starts a gesture from `before` if none is open, or continues the open
    /// gesture, for an explicit incremental edit.
    pub fn edit_gesture(&mut self, before: Recipe) {
        self.gesture.get_or_insert(before);
    }
    /// Records a pointer gesture still in progress, up to `current`, so a step made
    /// outside the UI (an asynchronous result) lands after it; the rest of the drag
    /// becomes a step of its own.
    pub fn finish_gesture(&mut self, current: &Recipe) {
        if let Some(before) = self.gesture.take() {
            self.record(before, current);
        }
    }
    /// Abandons a pointer gesture still in progress: returns the settings it
    /// began from, for the caller to go back to, and drops the name given for
    /// its step. Nothing is recorded. `None` when no gesture is under way.
    pub fn cancel_gesture(&mut self) -> Option<Recipe> {
        let before = self.gesture.take()?;
        self.label = None;
        Some(before)
    }

    pub fn record(&mut self, before: Recipe, after: &Recipe) -> bool {
        let at_before = self.mark();
        let recorded = self.log.is_some().then(|| before.clone());
        if !self.push(before, after) {
            return false;
        }
        let at_after = self.mark();
        self.log(|sequence| Recorded {
            sequence,
            before: recorded.unwrap_or_default(),
            after: after.clone(),
            at_before,
            at_after,
            click: false,
        });
        true
    }
    /// Adds a step without keeping it for the undo log.
    fn push(&mut self, before: Recipe, after: &Recipe) -> bool {
        self.push_step(before, after, false)
    }
    /// [`Self::push`]; with `always`, a step even when nothing changed.
    fn push_step(&mut self, before: Recipe, after: &Recipe, always: bool) -> bool {
        let label = self.label.take();
        if before == *after && !always {
            return false;
        }
        let mut step = label.unwrap_or_else(|| describe(&before, after));
        step.state = next_state();
        if self.undo.len() == LIMIT
            && let Some((_, oldest)) = self.undo.pop_front()
        {
            self.dropped += 1;
            self.origin = oldest.state;
        }
        self.undo.push_back((before, step));
        self.redo.clear();
        true
    }
    pub fn undo(&mut self, current: &mut Recipe) -> bool {
        self.gesture = None;
        let Some((previous, step)) = self.undo.pop_back() else {
            return false;
        };
        self.redo.push((std::mem::replace(current, previous), step));
        true
    }
    pub fn redo(&mut self, current: &mut Recipe) -> bool {
        self.gesture = None;
        let Some((next, step)) = self.redo.pop() else {
            return false;
        };
        self.undo
            .push_back((std::mem::replace(current, next), step));
        true
    }
    /// The states before the one shown, nearest first, and the states
    /// undone after it, nearest first.
    pub(crate) fn neighbours_mut(
        &mut self,
    ) -> (
        impl Iterator<Item = &mut Recipe>,
        impl Iterator<Item = &mut Recipe>,
    ) {
        (
            self.undo.iter_mut().rev().map(|(r, _)| r),
            self.redo.iter_mut().rev().map(|(r, _)| r),
        )
    }
    /// Every recorded state, to update what is derived from the photo rather than
    /// edited, such as Upright's analysis.
    pub fn states_mut(&mut self) -> impl Iterator<Item = &mut Recipe> {
        self.undo
            .iter_mut()
            .chain(self.redo.iter_mut())
            .map(|(r, _)| r)
            .chain(self.gesture.as_mut())
    }
}

/// A name for an edit no control named: the panel it belongs to.
fn describe(before: &Recipe, after: &Recipe) -> Step {
    let (b, a) = (before, after);
    if a.preset_name != b.preset_name && !a.preset_name.is_empty() {
        return Step::new(
            "Preset",
            rawmakase_interop::presets::display_name(&a.preset_name),
        );
    }
    let profile = |r: &Recipe| r.profile.as_ref().map(|p| p.name.clone());
    if profile(a) != profile(b) {
        return Step::new("Profile", profile(a).unwrap_or_default());
    }
    if a.profile_amount != b.profile_amount {
        return Step::new("Profile Amount", format!("{:.0}", a.profile_amount * 100.));
    }
    if a.ai_upscale.enabled != b.ai_upscale.enabled
        && (a.ai_upscale.enabled || a.ai_denoise.enabled == b.ai_denoise.enabled)
    {
        return Step::new(
            "AI Upscale",
            if a.ai_upscale.enabled { "On" } else { "Off" },
        );
    }
    if a.ai_denoise.enabled != b.ai_denoise.enabled {
        return Step::new(
            "AI Denoise",
            if a.ai_denoise.enabled { "On" } else { "Off" },
        );
    }
    if a.ai_denoise.amount != b.ai_denoise.amount {
        return Step::new(
            "AI Denoise Amount",
            format!("{:.0}", a.ai_denoise.amount * 100.),
        );
    }
    // The Negative panel names its own steps; a conversion changed another way (a
    // paste, Sync) reads as its panel.
    if a.negative != b.negative {
        let value = match &a.negative {
            None => "Off",
            Some(_) if b.negative.is_none() => "On",
            Some(_) => "",
        };
        return Step::new("Negative", value);
    }
    // The Remove drawer names its own steps; Infrared Dust Removal changed another way
    // (a paste, Sync) reads as its section.
    if a.infrared_dust.enabled != b.infrared_dust.enabled {
        let value = if a.infrared_dust.enabled { "On" } else { "Off" };
        return Step::new("Infrared Dust Removal", value);
    }
    if a.infrared_dust != b.infrared_dust {
        return Step::new(
            "Infrared Dust Sensitivity",
            format!("{:.0}", a.infrared_dust.sensitivity),
        );
    }
    if a.film_dust != b.film_dust {
        if a.film_dust.asset != b.film_dust.asset {
            // `a` is what the step leaves: without a map, the map was taken away.
            let value = match a.film_dust.asset {
                Some(_) => "Detected",
                None => "Dust Map Removed",
            };
            return Step::new("AI Film Dust Removal", value);
        }
        if a.film_dust.enabled != b.film_dust.enabled {
            let value = if a.film_dust.enabled { "On" } else { "Off" };
            return Step::new("AI Film Dust Removal", value);
        }
        if a.film_dust.excluded != b.film_dust.excluded {
            let value = if a.film_dust.excluded.is_empty() {
                "Reset Exclusions"
            } else if a.film_dust.excluded.len() > b.film_dust.excluded.len() {
                "Exclude Region"
            } else {
                "Include Region"
            };
            return Step::new("AI Film Dust Removal", value);
        }
        return Step::new(
            "AI Film Dust Sensitivity",
            format!("{:.0}", a.film_dust.sensitivity),
        );
    }
    if a.effects.monochrome != b.effects.monochrome {
        let treatment = if a.effects.monochrome {
            "Black & White"
        } else {
            "Color"
        };
        return Step::new("Treatment", treatment);
    }
    let name = if (a.temperature, a.tint, a.wb) != (b.temperature, b.tint, b.wb) {
        "White Balance"
    } else if (
        a.crop,
        a.straighten,
        a.constrain_crop,
        a.rotation,
        a.flip_x,
        a.flip_y,
    ) != (
        b.crop,
        b.straighten,
        b.constrain_crop,
        b.rotation,
        b.flip_x,
        b.flip_y,
    ) {
        "Crop"
    } else if a.curve != b.curve
        || a.effects.channels != b.effects.channels
        || a.curve_saturation != b.curve_saturation
        || a.effects.parametric != b.effects.parametric
    {
        "Tone Curve"
    } else if a.point_colors != b.point_colors {
        "Point Color"
    } else if a.hsl != b.hsl || a.effects.gray_mix != b.effects.gray_mix {
        "HSL / Color"
    } else if a.grading != b.grading || a.effects.global_grade != b.effects.global_grade {
        "Color Grading"
    } else if (
        a.lens_builtin,
        a.lens_file_correction,
        a.lens_profile,
        a.lens_ca,
        a.lens_manual_distortion,
    ) != (
        b.lens_builtin,
        b.lens_file_correction,
        b.lens_profile,
        b.lens_ca,
        b.lens_manual_distortion,
    ) {
        "Lens Corrections"
    } else if a.transform != b.transform || a.upright != b.upright {
        "Transform"
    } else if a.retouch != b.retouch {
        return Step::new(retouch_step(b, a), "");
    } else if a.red_eye != b.red_eye {
        return Step::new(red_eye_step(b, a), "");
    } else if a.masks != b.masks {
        return mask_step(b, a);
    } else if a.panels != b.panels {
        return panel_switch_step(b, a);
    } else {
        "Edit"
    };
    Step::new(name, "")
}

/// Lightroom names a panel switch "Enable Tone Curve", "Yes" or "No".
fn panel_switch_step(before: &Recipe, after: &Recipe) -> Step {
    use model::panels::{Panel, PanelState};
    let Some(panel) = Panel::ALL
        .into_iter()
        .find(|p| after.panels.state(*p) != before.panels.state(*p))
    else {
        return Step::new("Edit", "");
    };
    let name = match panel {
        Panel::ToneCurve => "Tone Curve",
        Panel::ColorMixer => "Color Adjustments",
        Panel::BlackWhiteMix => "Grayscale Mix",
        Panel::ColorGrading => "Color Grading",
        Panel::Detail => "Detail",
        Panel::LensCorrections => "Lens Corrections",
        Panel::Transform => "Transform",
        Panel::Effects => "Effects",
        Panel::Calibration => "Calibration",
        Panel::SpotRemoval => "Spot Removal",
        Panel::RedEye => "Red Eye",
        Panel::Masks => "Masks",
        Panel::ExtensionFilters => "Filters",
    };
    let value = match after.panels.state(panel) {
        PanelState::On => "Yes",
        PanelState::Off => "No",
    };
    Step::new(format!("Enable {name}"), value)
}
/// The step a drag of a Point Color range's handles makes: "Point Color Hue
/// Range", showing the range's points × 100, as "0 / 33 / 67 / 100".
pub fn point_color_range_step(range: model::point_color::Range, points: [f32; 4]) -> Step {
    let shown: Vec<String> = points.iter().map(|p| format!("{:.0}", p * 100.)).collect();
    Step::new(format!("Point Color {}", range.label()), shown.join(" / "))
}
/// Lightroom names red eye edits by what happened and the type: "Add Red Eye
/// Correction", "Update Pet Eye Correction", "Delete Red Eye Correction".
fn red_eye_step(before: &Recipe, after: &Recipe) -> String {
    let (b, a) = (&before.red_eye, &after.red_eye);
    // The first correction that differs, from the list that has it.
    let changed = (0..a.len().max(b.len())).find(|i| a.get(*i) != b.get(*i));
    let kind =
        |list: &[model::red_eye::RedEyeOp]| changed.and_then(|i| list.get(i)).map(|op| op.kind);
    let (verb, kind) = match a.len().cmp(&b.len()) {
        std::cmp::Ordering::Greater => ("Add", a.last().map(|op| op.kind)),
        std::cmp::Ordering::Less => ("Delete", kind(b)),
        std::cmp::Ordering::Equal => ("Update", kind(a)),
    };
    red_eye_step_name(verb, kind.unwrap_or_default())
}
/// Lightroom's name for a red eye edit: `verb` ("Add", "Update", "Delete")
/// and the correction's type, as "Update Pet Eye Correction".
pub(crate) fn red_eye_step_name(verb: &str, kind: model::red_eye::EyeKind) -> String {
    format!("{verb} {} Correction", kind.name())
}
/// Lightroom names spot edits by mode: "Spot Removal", "Clone", "Delete Spot".
fn retouch_step(before: &Recipe, after: &Recipe) -> &'static str {
    use model::retouch::RetouchMode;
    if after.retouch.len() < before.retouch.len() {
        return "Delete Spot";
    }
    let changed = after
        .retouch
        .iter()
        .zip(
            before
                .retouch
                .iter()
                .map(Some)
                .chain(std::iter::repeat(None)),
        )
        .find(|(a, b)| Some(*a) != *b)
        .map(|(a, _)| a.mode);
    match changed {
        Some(RetouchMode::Clone) => "Clone",
        _ => "Spot Removal",
    }
}
/// "Brush Mask" for a new mask, "Mask 2: Exposure" for a changed slider, otherwise
/// what happened to which mask.
fn mask_step(before: &Recipe, after: &Recipe) -> Step {
    let (b, a) = (&before.masks, &after.masks);
    if a.len() > b.len() {
        // The added mask is the first that differs, at the end for a new mask
        // and after its original for a Duplicate.
        let kind = a
            .iter()
            .zip(b.iter().map(Some).chain(std::iter::repeat(None)))
            .find(|(m, old)| Some(*m) != *old)
            .and_then(|(m, _)| m.components.first())
            .map_or("New", |c| c.shape.kind());
        return Step::new(format!("{kind} Mask"), "");
    }
    if a.len() < b.len() {
        return Step::new("Delete Mask", "");
    }
    let Some(i) = (0..a.len()).find(|i| a[*i] != b[*i]) else {
        return Step::new("Masking", "");
    };
    let (m, old) = (&a[i], &b[i]);
    let name = model::masks::display_name(a, i);
    if m.components.len() != old.components.len() {
        let what = if m.components.len() > old.components.len() {
            m.components.last().map_or("Add", |c| c.shape.kind())
        } else {
            "Remove Component"
        };
        return Step::new(format!("{name}: {what}"), "");
    }
    if m.components != old.components {
        let kind = m
            .components
            .iter()
            .zip(&old.components)
            .find(|(x, y)| x != y)
            .map_or("Mask", |(c, _)| c.shape.kind());
        return Step::new(format!("{name}: {kind}"), "");
    }
    if m.hidden == old.hidden
        && m.invert == old.invert
        && m.amount == old.amount
        && m.filters == old.filters
        && m.adjust == old.adjust
        && m.point_colors == old.point_colors
        && m.curves != old.curves
    {
        let what =
            if m.curves.master == old.curves.master && m.curves.channels == old.curves.channels {
                "Refine Saturation"
            } else {
                "Curve"
            };
        return Step::new(format!("{name}: {what}"), "");
    }
    if m.point_colors != old.point_colors
        && *m
            == (model::masks::MaskGroup {
                point_colors: m.point_colors.clone(),
                ..old.clone()
            })
    {
        return Step::new(format!("{name}: Point Color"), "");
    }
    Step::new(name, "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_read_again_unchanged_are_a_step_of_their_own() {
        let mut current = Recipe {
            exposure: 0.5,
            ..Recipe::default()
        };
        let mut history = History::restored(
            SavedHistory {
                origin: Recipe::default(),
                steps: vec![SavedStep {
                    name: "Exposure".into(),
                    value: "+0.50".into(),
                    recipe: current.clone(),
                }],
                applied: 1,
            },
            &current,
        );
        let read = current.clone();
        history.set_always(&read, &mut current, Step::new("From Metadata", ""));
        let saved = history.saved(&current);
        let names: Vec<_> = saved.steps.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Exposure", "From Metadata"]);
        assert_eq!(saved.applied, 2);
        assert_eq!(saved.steps[1].recipe, read);
        // Undone, it leaves the edit as it was.
        assert!(history.undo(&mut current));
        assert_eq!(current, read);
        assert_eq!(history.steps().1, 1);
    }

    #[test]
    fn mask_curve_and_refine_saturation_steps_are_named() {
        use model::masks::{MaskComponent, MaskGroup, MaskShape};
        let mut before = Recipe::default();
        before.masks.push(MaskGroup {
            name: "Sky".into(),
            components: vec![MaskComponent::new(MaskShape::Linear {
                from: [0., 0.],
                to: [0., 1.],
            })],
            ..Default::default()
        });

        let mut curved = before.clone();
        curved.masks[0].curves.master.points = vec![[0., 0.], [0.5, 0.7], [1., 1.]];
        assert_eq!(describe(&before, &curved).name, "Sky: Curve");

        let mut refined = curved.clone();
        refined.masks[0].curves.refine_saturation = 0.5;
        assert_eq!(describe(&curved, &refined).name, "Sky: Refine Saturation");

        // Changing adjust alongside curves falls back to the mask's own name.
        let mut both = before.clone();
        both.masks[0].curves.master.points = vec![[0., 0.], [0.5, 0.7], [1., 1.]];
        both.masks[0].adjust.exposure = 0.5;
        assert_eq!(describe(&before, &both).name, "Sky");

        let mut swatch = before.clone();
        swatch.masks[0].point_colors =
            vec![model::point_color::PointColor::sampled([1.5, 0.6, 0.3])];
        assert_eq!(describe(&before, &swatch).name, "Sky: Point Color");
        swatch.masks[0].curves = curved.masks[0].curves.clone();
        assert_eq!(describe(&before, &swatch).name, "Sky");
    }

    #[test]
    fn a_point_color_range_step_shows_its_points_in_percent() {
        use model::point_color::{PointColor, Range};
        let p = PointColor::sampled([1., 0.5, 0.3]);
        let step = point_color_range_step(Range::Hue, p.range_points(Range::Hue));
        assert_eq!(step.name, "Point Color Hue Range");
        assert_eq!(step.value, "0 / 33 / 67 / 100");
        let step = point_color_range_step(Range::Saturation, [0., 0.125, 0.5, 1.]);
        assert_eq!(
            (step.name.as_str(), step.value.as_str()),
            ("Point Color Sat Range", "0 / 12 / 50 / 100")
        );
        let step = point_color_range_step(Range::Luminance, [0.1, 0.2, 0.3, 0.4]);
        assert_eq!(step.name, "Point Color Lum Range");
    }
    #[test]
    fn a_panel_switch_is_one_step_named_as_lightroom_names_it() {
        use model::panels::{Panel, PanelState};
        let mut history = History::default();
        let mut recipe = Recipe::default();
        let before = recipe.clone();
        recipe.panels.set(Panel::ToneCurve, PanelState::Off);
        history.record(before, &recipe);
        assert_eq!(history.undo.len(), 1);
        let step = &history.undo[0].1;
        assert_eq!(
            (step.name.as_str(), step.value.as_str()),
            ("Enable Tone Curve", "No")
        );
        let off = recipe.clone();
        recipe.panels.set(Panel::ColorMixer, PanelState::Off);
        assert_eq!(
            describe(&off, &recipe),
            Step::new("Enable Color Adjustments", "No")
        );
        assert_eq!(
            describe(&recipe, &off),
            Step::new("Enable Color Adjustments", "Yes")
        );
    }
    /// Infrared Dust Removal changed without a name of its own (a paste, Sync) is
    /// named for its section: its switch, else its sensitivity.
    #[test]
    fn a_dust_map_taken_away_is_not_named_detected() {
        use model::film_dust::{FilmDust, FilmDustAsset};
        let without = Recipe::default();
        let with = Recipe {
            film_dust: FilmDust {
                enabled: true,
                asset: Some(FilmDustAsset {
                    id: format!("sha256:{}", "0".repeat(64)),
                    width: 6000,
                    height: 4000,
                    manifest_sha256: "0".repeat(64),
                    within_contract: true,
                    unknown: Default::default(),
                }),
                ..Default::default()
            },
            ..Recipe::default()
        };
        assert_eq!(
            describe(&without, &with),
            Step::new("AI Film Dust Removal", "Detected")
        );
        assert_eq!(
            describe(&with, &without),
            Step::new("AI Film Dust Removal", "Dust Map Removed")
        );
    }

    #[test]
    fn infrared_dust_removal_unnamed_is_named_for_its_section() {
        use model::infrared_dust::InfraredDust;
        let off = Recipe::default();
        let on = Recipe {
            infrared_dust: InfraredDust::new(true, 50.),
            ..Recipe::default()
        };
        let higher = Recipe {
            infrared_dust: InfraredDust::new(true, 80.),
            ..Recipe::default()
        };
        assert_eq!(
            describe(&off, &on),
            Step::new("Infrared Dust Removal", "On")
        );
        assert_eq!(
            describe(&on, &off),
            Step::new("Infrared Dust Removal", "Off")
        );
        assert_eq!(
            describe(&on, &higher),
            Step::new("Infrared Dust Sensitivity", "80")
        );
    }
    #[test]
    fn drag_is_one_undo_step_and_undo_redo_round_trip() {
        let mut history = History::default();
        let mut recipe = Recipe::default();
        let original = recipe.clone();
        for value in [0.25, 0.5, 1.] {
            let before = recipe.clone();
            recipe.exposure = value;
            history.edit_gesture(before);
        }
        history.finish_gesture(&recipe);
        assert_eq!(history.undo.len(), 1);
        assert!(history.undo(&mut recipe));
        assert_eq!(recipe, original);
        assert!(!history.can_undo());
        assert!(history.can_redo());
        history.redo(&mut recipe);
        assert_eq!(recipe.exposure, 1.);
    }
    #[test]
    fn new_edit_discards_redo_and_history_is_bounded() {
        let mut history = History::default();
        let mut recipe = Recipe::default();
        for step in 1..=150 {
            let before = recipe.clone();
            recipe.exposure = step as f32 / 100.;
            history.record(before, &recipe);
        }
        assert_eq!(history.undo.len(), LIMIT);
        history.undo(&mut recipe);
        let before = recipe.clone();
        recipe.exposure = -1.;
        history.record(before, &recipe);
        assert!(!history.can_redo());
        for _ in 0..LIMIT {
            assert!(history.undo(&mut recipe));
        }
        assert!(!history.undo(&mut recipe));
        assert!((recipe.exposure - 0.5).abs() < f32::EPSILON);
    }
    #[test]
    fn an_unchanged_gesture_leaves_no_history() {
        let mut history = History::default();
        let recipe = Recipe::default();
        history.edit_gesture(recipe.clone());
        history.finish_gesture(&recipe);
        assert!(!history.can_undo());
    }
    #[test]
    fn red_and_pet_eye_edits_have_lightroom_names() {
        use model::red_eye::{EyeKind, RedEyeOp};
        let eye = |kind| RedEyeOp {
            kind,
            center: [0.5, 0.5],
            radius: [0.01; 2],
            correlation: 0.,
            pupil_size: 0.5,
            darken: 0.5,
        };
        let before = Recipe::default();
        let mut red = before.clone();
        red.red_eye.push(eye(EyeKind::Red));
        let mut pet = red.clone();
        pet.red_eye.push(eye(EyeKind::Pet { catchlight: None }));
        assert_eq!(describe(&before, &red).name, "Add Red Eye Correction");
        assert_eq!(describe(&red, &pet).name, "Add Pet Eye Correction");
        assert_eq!(describe(&pet, &red).name, "Delete Pet Eye Correction");
        let mut moved = pet.clone();
        moved.red_eye[1].kind = EyeKind::Pet {
            catchlight: Some([0.2, 0.]),
        };
        assert_eq!(describe(&pet, &moved).name, "Update Pet Eye Correction");
    }
    #[test]
    fn retouch_and_mask_edits_have_lightroom_names() {
        let before = Recipe::default();
        let mut after = before.clone();
        after.retouch.push(model::retouch::RetouchOp {
            mode: model::retouch::RetouchMode::Heal,
            shape: model::retouch::RetouchShape::Spot {
                center: [0.5, 0.5],
                radius: 0.01,
            },
            feather: 0.5,
            opacity: 1.,
            offset: [0.02, 0.],
            patch: None,
        });
        assert_eq!(describe(&before, &after).name, "Spot Removal");
        assert_eq!(describe(&after, &before).name, "Delete Spot");
        let mut masked = before.clone();
        masked.masks.push(model::masks::MaskGroup {
            components: vec![model::masks::MaskComponent::new(
                model::masks::MaskShape::Brush {
                    strokes: Vec::new(),
                },
            )],
            ..Default::default()
        });
        masked.masks.push(masked.masks[0].clone());
        let mut exposed = masked.clone();
        exposed.masks[1].adjust.exposure = 1.;
        assert_eq!(describe(&before, &masked).name, "Brush Mask");
        assert_eq!(describe(&masked, &exposed).name, "Brush 2");
        // A copy put before the last mask is named for what it copies.
        let mut gradient = masked.clone();
        gradient.masks[1].components = vec![model::masks::MaskComponent::new(
            model::masks::MaskShape::Linear {
                from: [0., 0.],
                to: [0., 0.5],
            },
        )];
        let mut duplicated = gradient.clone();
        model::masks::duplicate(&mut duplicated.masks, 0).unwrap();
        assert_eq!(describe(&gradient, &duplicated).name, "Brush Mask");
    }
    #[test]
    fn saved_history_restores_steps_position_and_redo() {
        let mut history = History::default();
        let mut recipe = Recipe::default();
        let original = recipe.clone();
        for (name, value) in [("Exposure", 0.5), ("Exposure", 1.), ("Exposure", 1.5)] {
            history.label(Step::new(name, format!("{value:+.2}")));
            let before = recipe.clone();
            recipe.exposure = value;
            history.record(before, &recipe);
        }
        history.undo(&mut recipe);
        let saved = history.saved(&recipe);
        assert_eq!(saved.applied, 2);
        assert_eq!(saved.steps.len(), 3);
        let mut restored = History::restored(saved, &recipe);
        let names: Vec<_> = restored.steps().0.iter().map(|s| s.value.clone()).collect();
        assert_eq!(names, ["+0.50", "+1.00", "+1.50"]);
        assert_eq!(restored.steps().1, 2);
        assert!(restored.redo(&mut recipe));
        assert_eq!(recipe.exposure, 1.5);
        assert!(restored.go_to(0, &mut recipe));
        assert_eq!(recipe, original);
        // Editing an earlier state starts a new branch, as before.
        restored.go_to(1, &mut recipe);
        let before = recipe.clone();
        recipe.contrast = 0.2;
        restored.record(before, &recipe);
        assert_eq!(restored.steps().0.len(), 2);
        assert!(!restored.can_redo());
    }
    #[test]
    fn an_edit_changed_elsewhere_becomes_the_latest_step() {
        let mut history = History::default();
        let mut recipe = Recipe::default();
        let before = recipe.clone();
        recipe.exposure = 0.5;
        history.record(before, &recipe);
        let saved = history.saved(&recipe);
        // Changed by Undo while another photo was open.
        let pasted = Recipe {
            exposure: 0.5,
            temperature: 4000.,
            ..Default::default()
        };
        let mut restored = History::restored(saved, &pasted);
        let (steps, applied) = restored.steps();
        assert_eq!(applied, 2);
        assert_eq!(steps[1].name, "White Balance");
        let mut current = pasted;
        assert!(restored.undo(&mut current));
        assert_eq!(current, recipe);
    }
    #[test]
    fn each_state_reads_back_done_or_undone_without_moving() {
        let mut history = History::default();
        let mut recipe = Recipe::default();
        let mut states = vec![recipe.clone()];
        for value in [0.5, 1., 1.5] {
            let before = recipe.clone();
            recipe.exposure = value;
            history.record(before, &recipe);
            states.push(recipe.clone());
        }
        history.undo(&mut recipe);
        let shown = recipe.clone();
        let (steps, _) = history.steps();
        let marks: Vec<Mark> = std::iter::once(history.start())
            .chain(steps.iter().map(|s| s.at()))
            .collect();
        for (at, state) in marks.iter().zip(&states) {
            assert_eq!(history.state(*at, &recipe).as_ref(), Some(state));
        }
        assert_eq!(history.state(Mark::default(), &recipe), None);
        // Reading a state changes neither the edit nor where History is.
        assert_eq!(recipe, shown);
        assert_eq!(history.steps().1, 2);
        // A state History no longer has, from an undone step a new one
        // replaced, reads as none, not as the state now at its count.
        let undone = marks[3];
        let before = recipe.clone();
        recipe.exposure = 3.;
        history.record(before, &recipe);
        assert_eq!(history.state(undone, &recipe), None);
    }
    /// A listed step keeps naming its state as the oldest are dropped at the
    /// limit, for reading it and for going to it.
    #[test]
    fn a_step_names_its_state_after_the_oldest_are_dropped() {
        let mut history = History::default();
        let mut recipe = Recipe::default();
        for i in 1..=LIMIT {
            let before = recipe.clone();
            recipe.exposure = i as f32;
            history.record(before, &recipe);
        }
        let tenth = history.steps().0[9].at();
        let first = history.steps().0[0].at();
        let start = history.start();
        let before = recipe.clone();
        recipe.contrast = 1.;
        history.record(before, &recipe);
        assert_eq!(history.dropped(), 1);
        assert_eq!(history.state(tenth, &recipe).unwrap().exposure, 10.);
        assert_eq!(history.steps().0[8].at(), tenth);
        // The oldest step's state is where History now starts.
        assert_eq!(history.start(), first);
        assert_eq!(history.state(first, &recipe).unwrap().exposure, 1.);
        // The state before the dropped step is gone.
        assert_eq!(history.state(start, &recipe), None);
        assert!(!history.jump(start, &mut recipe));
        assert!(history.jump(tenth, &mut recipe));
        assert_eq!(recipe.exposure, 10.);
    }
    /// The rows of a History opened again name its states: done and undone,
    /// with its oldest steps skipped at the limit, and with a change made
    /// elsewhere since it was saved.
    #[test]
    fn a_reopened_historys_rows_name_their_states() {
        let saved = |steps: usize, applied: usize| SavedHistory {
            origin: Recipe::default(),
            steps: (1..=steps)
                .map(|n| SavedStep {
                    name: "Exposure".into(),
                    value: n.to_string(),
                    recipe: Recipe {
                        exposure: n as f32,
                        ..Recipe::default()
                    },
                })
                .collect(),
            applied,
        };
        let changed = Recipe {
            contrast: 10.,
            ..Recipe::default()
        };
        for (steps, applied) in [(3, 2), (130, 130), (130, 120)] {
            let current = Recipe {
                exposure: applied as f32,
                ..Recipe::default()
            };
            for elsewhere in [false, true] {
                let mut recipe = if elsewhere {
                    changed.clone()
                } else {
                    current.clone()
                };
                let mut history = History::restored(saved(steps, applied), &recipe);
                let (rows, _) = history.steps();
                let rows: Vec<(Mark, Recipe)> = rows
                    .iter()
                    .map(|row| (row.at(), history.state(row.at(), &recipe).unwrap()))
                    .collect();
                assert!(!rows.is_empty());
                for (at, state) in rows.iter().rev().chain(rows.iter()) {
                    history.jump(*at, &mut recipe);
                    assert_eq!(history.mark(), *at, "{steps} {applied} {elsewhere}");
                    assert_eq!(recipe, *state);
                }
                let start = history.start();
                assert!(history.jump(start, &mut recipe));
                assert_eq!(history.mark(), start);
            }
        }
    }
    #[test]
    fn steps_are_named_and_go_to_moves_between_them() {
        let mut history = History::default();
        let mut recipe = Recipe::default();
        let original = recipe.clone();
        history.label(Step::new("Exposure", "+0.50"));
        let before = recipe.clone();
        recipe.exposure = 0.5;
        history.record(before, &recipe);
        let before = recipe.clone();
        recipe.temperature += 100.;
        history.record(before, &recipe);
        let (steps, applied) = history.steps();
        let names: Vec<_> = steps.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Exposure", "White Balance"]);
        assert_eq!(applied, 2);
        assert!(history.go_to(0, &mut recipe));
        assert_eq!(recipe, original);
        assert_eq!(history.steps().1, 0);
        assert!(history.go_to(1, &mut recipe));
        assert_eq!(recipe.exposure, 0.5);
        assert_eq!(recipe.temperature, original.temperature);
        assert_eq!(history.steps().0.len(), 2);
    }
}
