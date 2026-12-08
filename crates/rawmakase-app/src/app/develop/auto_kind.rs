//! Window-free Auto request kinds and Auto-selectable Basic sliders.
use crate::develop::AutoTone;
use crate::edit_session::history::Step;
use crate::model::params::{ParameterId, format_value};
use crate::model::recipe::Recipe;

/// A slider Auto sets, which a Shift-double-click sets to Auto's value alone
/// ([`AutoKind::Slider`]). Lightroom Classic does this for Whites and Blacks, and
/// current Lightroom for Exposure, Contrast, Highlights and Shadows too; Vibrance
/// and Saturation, which Auto also sets, answer it here as well.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AutoSlider(ParameterId);

impl AutoSlider {
    /// The sliders [`AutoTone`] sets.
    const ALL: [ParameterId; 8] = [
        ParameterId::Exposure,
        ParameterId::Contrast,
        ParameterId::Highlights,
        ParameterId::Shadows,
        ParameterId::Whites,
        ParameterId::Blacks,
        ParameterId::Vibrance,
        ParameterId::Saturation,
    ];
    /// Setting `id`, when Auto sets it.
    pub fn new(id: ParameterId) -> Option<Self> {
        Self::ALL.contains(&id).then_some(Self(id))
    }
    /// What History and Undo call it: "Auto Whites".
    pub fn name(self) -> String {
        format!("Auto {}", self.0.descriptor().label)
    }
    /// Its History step for Auto's estimate `auto`: its name, and the value as the
    /// slider shows it.
    pub fn step(self, auto: &Recipe) -> Step {
        let d = self.0.descriptor();
        let value = f64::from(self.value(auto) * d.display.scale);
        Step::new(self.name(), format_value(value, d.display.decimals, true))
    }
    pub fn value(self, r: &Recipe) -> f32 {
        let t = AutoTone::of(r);
        match self.0 {
            ParameterId::Exposure => t.exposure,
            ParameterId::Contrast => t.contrast,
            ParameterId::Highlights => t.highlights,
            ParameterId::Shadows => t.shadows,
            ParameterId::Whites => t.whites,
            ParameterId::Blacks => t.blacks,
            ParameterId::Vibrance => t.vibrance,
            ParameterId::Saturation => t.saturation,
            other => unreachable!("Auto does not set {other:?}"),
        }
    }
    /// Auto's estimate `auto` of this slider set on `to`, and nothing else.
    pub fn apply(self, auto: &Recipe, to: &mut Recipe) {
        *self.0.value_mut(to) = self.value(auto);
    }
}

/// What an Auto request sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoKind {
    /// The six Tone sliders, as Lightroom's Auto button; white balance is kept.
    Settings,
    /// White balance alone, the WB menu's Auto.
    WhiteBalance,
    /// A scanned negative's levels, the Negative panel's Auto: the conversion's
    /// density bounds measured from the frame.
    Negative,
    /// One of the sliders [`Self::Settings`] sets, alone: Lightroom's
    /// Shift-double-click on a Basic slider. Measured as Auto Settings is.
    Slider(AutoSlider),
}

/// Applies Auto White Balance's settings from `auto` to `to`.
pub fn apply_white_balance(auto: &Recipe, to: &mut Recipe) {
    to.wb = auto.wb;
    to.temperature = auto.temperature;
    to.tint = auto.tint;
    // A JPEG, PNG or TIFF's white balance is relative Temp and Tint.
    to.incremental_temperature = auto.incremental_temperature;
    to.incremental_tint = auto.incremental_tint;
    to.auto_white_balance = auto.auto_white_balance;
}

/// The Negative panel's Auto estimate `auto` set on `to`: only the conversion's
/// levels, so its film stays as it is, and its base, which Auto measured them on, in
/// the decode Auto measured in
/// ([`rawmakase_model::model::negative::NegativeConversion::with_levels_of`]).
pub fn apply_negative_levels(auto: &Recipe, to: &mut Recipe) {
    if let (Some(n), Some(a)) = (to.negative.as_mut(), auto.negative.as_ref()) {
        *n = n.with_levels_of(a);
    }
}
