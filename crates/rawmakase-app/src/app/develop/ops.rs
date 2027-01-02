//! Window-free Develop parameter operations shared by Basic slider keys,
//! Slider Keys, and automation/control commands.
//!
//! Free functions over `&mut Recipe` (`apply_param`, `apply_param_batch`,
//! `apply_key_steps`, `apply_curve`) centralize parameter addressing ([`Param`]),
//! side-effect application (`rawmakase_model::edit::change_setting`), and
//! History [`Step`] naming for keyboard and command paths; pointer-driven
//! inspector panels currently call `model::edit::change_setting` directly on
//! local drafts committed through `Editor::commit_pointer_draft`.
use crate::camera_data::Metadata;
use crate::color::curve::ToneCurve;
use crate::edit_session::history::Step;
use crate::model::edit::change_setting;
use crate::model::masks::LocalAdjust;
use crate::model::params::ParameterId::{self, *};
use crate::model::params::{KeyStep, LocalParameterId, format_value, nudged};
use crate::model::recipe::Recipe;
use rawmakase_protocol::CurveChannel;

/// The Color Mixer / B&W Mix color bands, in `Recipe::hsl` and `gray_mix` order.
pub const BANDS: [&str; 8] = [
    "Red", "Orange", "Yellow", "Green", "Aqua", "Blue", "Purple", "Magenta",
];

/// The Color Mixer's channels, in `Recipe::hsl` order.
const MIXER_CHANNELS: [&str; 3] = ["Hue", "Saturation", "Luminance"];

/// Error returned when a [`Param`] operation cannot be applied to a [`Recipe`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamError {
    InvalidValue,
    UnknownMask,
    UnsupportedMaskParameter,
}

impl ParamError {
    pub fn code(self) -> &'static str {
        match self {
            Self::InvalidValue => "invalid_value",
            Self::UnknownMask => "unknown_mask",
            Self::UnsupportedMaskParameter => "unsupported_parameter",
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            Self::InvalidValue => "Value must be finite",
            Self::UnknownMask => "The mask does not exist",
            Self::UnsupportedMaskParameter => "This parameter is not available on masks",
        }
    }
}

/// Result of stepping a global or mask slider via keyboard shortcuts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyStepOutcome {
    pub changed: bool,
    pub label: String,
    pub text: String,
}

impl KeyStepOutcome {
    pub fn step(&self) -> Option<Step> {
        self.changed
            .then(|| Step::new(self.label.clone(), self.text.clone()))
    }
}

/// Maps a global [`ParameterId`] to its corresponding [`LocalParameterId`] on a
/// mask adjustment, if that slider exists on masks.
pub fn local_parameter_id(id: ParameterId) -> Option<LocalParameterId> {
    Some(match id {
        Temperature => LocalParameterId::Temperature,
        Tint => LocalParameterId::Tint,
        Exposure => LocalParameterId::Exposure,
        Contrast => LocalParameterId::Contrast,
        Highlights => LocalParameterId::Highlights,
        Shadows => LocalParameterId::Shadows,
        Whites => LocalParameterId::Whites,
        Blacks => LocalParameterId::Blacks,
        Texture => LocalParameterId::Texture,
        Clarity => LocalParameterId::Clarity,
        Dehaze => LocalParameterId::Dehaze,
        Saturation => LocalParameterId::Saturation,
        GrainAmount => LocalParameterId::Grain,
        _ => return None,
    })
}

/// A slider a dial, command, or keyboard shortcut can address.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Param {
    /// A setting with a descriptor (see `model::params`).
    Setting(ParameterId),
    /// A Color Mixer color band (0 Red .. 7 Magenta), on the channel the
    /// panel's Hue / Sat / Lum selector shows.
    Band(usize),
    /// One channel (0 Hue, 1 Saturation, 2 Luminance) of a Color Mixer band,
    /// whichever channel the panel shows.
    Hsl(usize, usize),
    /// A band's gray mix, which Black & White uses in place of the mixer.
    Gray(usize),
}

impl Param {
    /// The sliders with a name of their own, as `midi.json` and the control
    /// socket spell them: the model's names ([`ParameterId::name`]).
    pub const NAMED: [(&'static str, Self); 24] = [
        Self::named(Exposure),
        Self::named(Contrast),
        Self::named(Highlights),
        Self::named(Shadows),
        Self::named(Whites),
        Self::named(Blacks),
        Self::named(Texture),
        Self::named(Clarity),
        Self::named(Dehaze),
        Self::named(Vibrance),
        Self::named(Saturation),
        Self::named(Temperature),
        Self::named(Tint),
        Self::named(Straighten),
        Self::named(SharpeningAmount),
        Self::named(SharpeningRadius),
        Self::named(SharpeningDetail),
        Self::named(SharpeningMasking),
        Self::named(LuminanceNoise),
        Self::named(LuminanceDetail),
        Self::named(LuminanceContrast),
        Self::named(ColorNoise),
        Self::named(ColorNoiseDetail),
        Self::named(ColorNoiseSmoothness),
    ];

    const fn named(id: ParameterId) -> (&'static str, Self) {
        (id.name(), Self::Setting(id))
    }

    /// `exposure`, `band3` (the channel the panel shows), `band3.sat` or
    /// `band3.gray`; bands count from 1 (Red). `temp` and `angle` are aliases.
    pub fn parse(name: &str) -> Option<Self> {
        let name = name.to_ascii_lowercase();
        match name.as_str() {
            "temp" => return Some(Self::Setting(Temperature)),
            "angle" => return Some(Self::Setting(Straighten)),
            _ => {}
        }
        if let Some((_, param)) = Self::NAMED.iter().find(|(n, _)| *n == name) {
            return Some(*param);
        }
        let (band, channel) = match name.strip_prefix("band")?.split_once('.') {
            Some((band, channel)) => (band, Some(channel)),
            None => (name.strip_prefix("band")?, None),
        };
        let i = match band.parse::<usize>() {
            Ok(n) if (1..=8).contains(&n) => n - 1,
            _ => return None,
        };
        Some(match channel {
            None => Self::Band(i),
            Some("hue") => Self::Hsl(i, 0),
            Some("sat" | "saturation") => Self::Hsl(i, 1),
            Some("lum" | "luminance") => Self::Hsl(i, 2),
            Some("gray" | "grey") => Self::Gray(i),
            Some(_) => return None,
        })
    }

    /// The name `parse` reads back: `exposure`, `band3`, `band3.sat`.
    pub fn spec(self) -> String {
        if let Some((name, _)) = Self::NAMED.iter().find(|(_, p)| *p == self) {
            return (*name).into();
        }
        match self {
            Self::Band(i) => format!("band{}", i + 1),
            Self::Hsl(i, c) => format!("band{}.{}", i + 1, ["hue", "sat", "lum"][c]),
            Self::Gray(i) => format!("band{}.gray", i + 1),
            _ => unreachable!("every other slider has a name"),
        }
    }

    /// The name the slider and its History step carry.
    pub fn label(self, channel: usize) -> String {
        match self {
            Self::Band(i) => format!("{} {}", BANDS[i], MIXER_CHANNELS[channel]),
            Self::Hsl(i, c) => format!("{} {}", BANDS[i], MIXER_CHANNELS[c]),
            Self::Gray(i) => format!("{} Gray", BANDS[i]),
            Self::Setting(SharpeningAmount) => "Sharpening Amount".into(),
            Self::Setting(SharpeningRadius) => "Sharpening Radius".into(),
            Self::Setting(SharpeningDetail) => "Sharpening Detail".into(),
            Self::Setting(SharpeningMasking) => "Sharpening Masking".into(),
            Self::Setting(LuminanceNoise) => "Luminance Noise Reduction".into(),
            Self::Setting(LuminanceDetail) => "Luminance Detail".into(),
            Self::Setting(LuminanceContrast) => "Luminance Contrast".into(),
            Self::Setting(ColorNoise) => "Color Noise Reduction".into(),
            Self::Setting(ColorNoiseDetail) => "Color Noise Detail".into(),
            Self::Setting(ColorNoiseSmoothness) => "Color Noise Smoothness".into(),
            Self::Setting(id) => id.descriptor().label.to_string(),
        }
    }

    pub fn value(self, r: &mut Recipe, channel: usize) -> &mut f32 {
        match self {
            // Black & White swaps the mixer for one gray mix per band.
            Self::Band(i) if r.effects.monochrome => &mut r.effects.gray_mix[i],
            Self::Band(i) => &mut r.hsl[i][channel],
            Self::Hsl(i, c) => &mut r.hsl[i][c],
            Self::Gray(i) => &mut r.effects.gray_mix[i],
            Self::Setting(id) => id.value_mut(r),
        }
    }

    /// The slider's number as it shows: EV, kelvin, tint units, degrees,
    /// pixels, 0..150 for sharpening amount, else percent.
    pub fn shown(self, r: &mut Recipe, channel: usize) -> f64 {
        let value = *self.value(r, channel);
        match self {
            Self::Setting(id) => id.shown(value),
            _ => (f64::from(value) * 100. * 1000.).round() / 1000.,
        }
    }

    /// Sets the slider to `shown`, a number as `shown` returns it, and returns
    /// the text for the History step.
    pub fn set(self, r: &mut Recipe, shown: f32, channel: usize) -> String {
        let v = self.value(r, channel);
        match self {
            // An exact number is an explicit request: anything a recipe may hold.
            Self::Setting(id) => {
                *v = id.from_shown(shown);
                id.text(*v)
            }
            _ => {
                *v = (shown / 100.).clamp(-1., 1.);
                format_value(f64::from(*v * 100.), 0, true)
            }
        }
    }

    /// Moves the slider by `ticks` (clockwise positive) and returns the value as
    /// the slider shows it, for the History step.
    pub fn turn(self, r: &mut Recipe, ticks: i32, channel: usize) -> String {
        let v = self.value(r, channel);
        match self {
            Self::Setting(id) => {
                *v = id.turned(*v, ticks);
                id.text(*v)
            }
            _ => {
                *v = nudged(*v, 0.01 * ticks as f32, -1. ..=1.);
                format_value(f64::from(*v * 100.), 0, true)
            }
        }
    }

    pub fn all() -> Vec<(String, Self)> {
        Self::NAMED
            .iter()
            .map(|(n, p)| ((*n).into(), *p))
            .chain((0..8).flat_map(|i| {
                (0..4).map(move |c| {
                    let p = if c == 3 {
                        Self::Gray(i)
                    } else {
                        Self::Hsl(i, c)
                    };
                    (p.spec(), p)
                })
            }))
            .collect()
    }

    /// The range a control covers, in the units it shows.
    pub fn range(self, mask: bool) -> (f32, f32) {
        match self {
            Self::Setting(Exposure) if mask => (-4., 4.),
            // On a mask, Temp and Tint are relative shifts of −100..100.
            Self::Setting(Temperature | Tint) if mask => (-100., 100.),
            Self::Setting(id) => {
                let d = id.descriptor();
                let scale = d.display.scale;
                (d.interactive.start() * scale, d.interactive.end() * scale)
            }
            _ => (-100., 100.),
        }
    }

    /// Preserve both endpoints and the neutral centre of bipolar controls.
    pub fn control_value(self, value: u8, mask: bool) -> f32 {
        let (min, max) = self.range(mask);
        let value = f32::from(value.min(127));
        if min < 0. && max > 0. {
            if value <= 64. {
                min * (64. - value) / 64.
            } else {
                max * (value - 64.) / 63.
            }
        } else {
            min + (max - min) * value / 127.
        }
    }

    fn local_value(self, a: &mut LocalAdjust) -> Option<&mut f32> {
        Some(match self {
            Self::Setting(Exposure) => &mut a.exposure,
            Self::Setting(Temperature) => &mut a.temperature,
            Self::Setting(Tint) => &mut a.tint,
            Self::Setting(Contrast) => &mut a.contrast,
            Self::Setting(Highlights) => &mut a.highlights,
            Self::Setting(Shadows) => &mut a.shadows,
            Self::Setting(Whites) => &mut a.whites,
            Self::Setting(Blacks) => &mut a.blacks,
            Self::Setting(Texture) => &mut a.texture,
            Self::Setting(Clarity) => &mut a.clarity,
            Self::Setting(Dehaze) => &mut a.dehaze,
            Self::Setting(Saturation) => &mut a.saturation,
            _ => return None,
        })
    }

    /// This slider on the light of a mask that has its own: Temp in kelvin and Tint in
    /// tint units, as the photo's. `None` for the other sliders, and on a mask whose
    /// Temp and Tint are relative.
    fn light_value(self, a: &mut LocalAdjust) -> Option<(ParameterId, &mut f32)> {
        let light = a.white_balance.as_mut()?;
        match self {
            Self::Setting(id @ Temperature) => Some((id, &mut light.temperature)),
            Self::Setting(id @ Tint) => Some((id, &mut light.tint)),
            _ => None,
        }
    }

    /// Whether the slider takes the photo's units on this mask rather than a mask's:
    /// Temp and Tint on one with a light of its own.
    pub fn in_photo_units(self, a: &LocalAdjust) -> bool {
        self.light_value(&mut a.clone()).is_some()
    }

    /// The slider's number on a mask as it shows: kelvin and tint units where
    /// [`Self::in_photo_units`], else EV or percent.
    pub fn local_shown(self, a: &LocalAdjust) -> Option<f32> {
        let mut copy = *a;
        if let Some((id, v)) = self.light_value(&mut copy) {
            return Some(id.shown(*v) as f32);
        }
        self.local_value(&mut copy).map(|v| {
            *v * if self == Self::Setting(Exposure) {
                1.
            } else {
                100.
            }
        })
    }

    pub fn local_set(
        self,
        a: &mut LocalAdjust,
        shown: Option<f32>,
        ticks: i32,
    ) -> Result<String, ParamError> {
        if let Some((id, v)) = self.light_value(a) {
            *v = shown.map_or_else(|| id.turned(*v, ticks), |n| id.from_shown(n));
            return Ok(id.text(*v));
        }
        let v = self
            .local_value(a)
            .ok_or(ParamError::UnsupportedMaskParameter)?;
        let exposure = self == Self::Setting(Exposure);
        let scale = if exposure { 1. } else { 100. };
        let limit = if exposure { 4. } else { 1. };
        *v = shown
            .map_or(
                *v + ticks as f32 * if exposure { 0.02 } else { 0.01 },
                |n| n / scale,
            )
            .clamp(-limit, limit);
        Ok(format_value(
            f64::from(*v * scale),
            if exposure { 2 } else { 0 },
            true,
        ))
    }

    /// Resolves `self` for `photo` when targeting the global recipe (`mask` is
    /// `None`): rendered files use relative Temp/Tint.
    pub fn for_photo(self, photo: Option<&Metadata>, mask: Option<usize>) -> Self {
        match self {
            Self::Setting(id) if mask.is_none() => Self::Setting(id.for_photo(photo)),
            other => other,
        }
    }
}

/// Applies a typed parameter set (`value = Some`) or relative turn (`value = None`)
/// to `recipe` (or `recipe.masks[mask]`), returning `Some(Step)` if the recipe
/// changed.
pub fn apply_param(
    recipe: &mut Recipe,
    param: Param,
    value: Option<f32>,
    ticks: i32,
    mask: Option<usize>,
    channel: usize,
    photo: Option<&Metadata>,
) -> Result<Option<Step>, ParamError> {
    if value.is_some_and(|v| !v.is_finite()) {
        return Err(ParamError::InvalidValue);
    }
    let param = param.for_photo(photo, mask);
    let channel = channel.min(2);
    let before = recipe.clone();
    let (label, shown) = if let Some(index) = mask {
        if index >= recipe.masks.len() {
            return Err(ParamError::UnknownMask);
        }
        let name = crate::model::masks::display_name(&recipe.masks, index);
        let m = &mut recipe.masks[index];
        let shown = param.local_set(&mut m.adjust, value, ticks)?;
        let label = format!("{name} {}", param.label(channel));
        (label, shown)
    } else {
        let change = |r: &mut Recipe| match value {
            Some(v) => param.set(r, v, channel),
            None => param.turn(r, ticks, channel),
        };
        let shown = match param {
            Param::Setting(id) => change_setting(recipe, id, photo, change),
            _ => change(recipe),
        };
        (param.label(channel), shown)
    };
    Ok((*recipe != before).then(|| Step::new(label, shown)))
}

/// Applies a batch of parameter values to `recipe` (or `recipe.masks[mask]`)
/// atomically, checking every value and mask scope before mutating `recipe`.
/// Each changed parameter re-enables its switched-off panel just as sequential
/// edits do. Returns `Some(Step)` named `name` (prefixed with the mask's
/// display name when `mask` is `Some`) when the recipe changed.
pub fn apply_param_batch(
    recipe: &mut Recipe,
    settings: &[(Param, f32)],
    mask: Option<usize>,
    channel: usize,
    name: &str,
    photo: Option<&Metadata>,
) -> Result<Option<Step>, ParamError> {
    if settings.is_empty() {
        return Ok(None);
    }
    for &(_, value) in settings {
        if !value.is_finite() {
            return Err(ParamError::InvalidValue);
        }
    }
    let channel = channel.min(2);
    let mut draft = recipe.clone();
    let label = if let Some(index) = mask {
        if index >= draft.masks.len() {
            return Err(ParamError::UnknownMask);
        }
        let mask_name = crate::model::masks::display_name(&draft.masks, index);
        let adjust = &mut draft.masks[index].adjust;
        for &(param, value) in settings {
            param.local_set(adjust, Some(value), 0)?;
        }
        if !draft.panels.all_on() {
            crate::model::edit::turn_on_edited_panel(recipe, &mut draft);
        }
        format!("{mask_name} {name}")
    } else {
        for &(param, value) in settings {
            let step_before = (!draft.panels.all_on()).then(|| draft.clone());
            let param = param.for_photo(photo, None);
            let change = |r: &mut Recipe| param.set(r, value, channel);
            match param {
                Param::Setting(id) => {
                    change_setting(&mut draft, id, photo, change);
                }
                _ => {
                    change(&mut draft);
                }
            }
            if let Some(step_before) = step_before {
                crate::model::edit::turn_on_edited_panel(&step_before, &mut draft);
            }
        }
        name.to_string()
    };
    if draft == *recipe {
        return Ok(None);
    }
    *recipe = draft;
    Ok(Some(Step::new(label, String::new())))
}

/// Applies one or more slider deltas (in signed multiples of `KeyStep`) to a
/// global setting or mask adjustment, returning `None` if the mask or local
/// parameter does not exist.
pub fn apply_key_steps(
    recipe: &mut Recipe,
    id: ParameterId,
    mask: Option<usize>,
    steps: &[(KeyStep, f32)],
    photo: Option<&Metadata>,
) -> Option<KeyStepOutcome> {
    if let Some(index) = mask {
        let local = local_parameter_id(id)?;
        let name = (index < recipe.masks.len())
            .then(|| crate::model::masks::display_name(&recipe.masks, index))?;
        let m = &mut recipe.masks[index];
        let label = format!("{name} {}", id.descriptor().label);
        let before = m.adjust;
        let mut adjust = m.adjust;
        for &(size, amount) in steps {
            if let Some((id, value)) = Param::Setting(id).light_value(&mut adjust) {
                *value = id.key_stepped_by(*value, size, amount);
                continue;
            }
            let value = local.value_mut(&mut adjust);
            *value = local.key_stepped_by(*value, size, amount);
        }
        let text = Param::Setting(id).local_set(&mut adjust, None, 0).ok()?;
        let changed = adjust != before;
        if changed {
            m.adjust = adjust;
        }
        Some(KeyStepOutcome {
            changed,
            label,
            text,
        })
    } else {
        let id = id.for_photo(photo);
        let before = *id.value_mut(recipe);
        change_setting(recipe, id, photo, |r| {
            let value = id.value_mut(r);
            for &(size, amount) in steps {
                *value = id.key_stepped_by(*value, size, amount);
            }
        });
        let value = *id.value_mut(recipe);
        let label = id.descriptor().label.to_owned();
        let text = id.text(value);
        Some(KeyStepOutcome {
            changed: value != before,
            label,
            text,
        })
    }
}

/// Sets a tone curve channel on `recipe`, returning `Some(Step)` if it changed.
pub fn apply_curve(recipe: &mut Recipe, channel: CurveChannel, curve: ToneCurve) -> Option<Step> {
    let slot = match channel {
        CurveChannel::Rgb => &mut recipe.curve,
        CurveChannel::Red => &mut recipe.effects.channels[0],
        CurveChannel::Green => &mut recipe.effects.channels[1],
        CurveChannel::Blue => &mut recipe.effects.channels[2],
    };
    if *slot == curve {
        return None;
    }
    *slot = curve;
    Some(Step::new("Point Curve", format!("{channel:?}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};

    /// On a mask with a light of its own, Temp and Tint are its kelvin and tint units,
    /// however they are set; the other sliders stay a mask's.
    #[test]
    fn temp_and_tint_move_a_masks_own_light() {
        let light = |temperature, tint| crate::model::masks::MaskWhiteBalance { temperature, tint };
        let mut recipe = Recipe {
            masks: vec![MaskGroup::default()],
            ..Recipe::default()
        };
        recipe.masks[0].set_light(light(3200., 8.));
        let temp = Param::Setting(Temperature);
        let mut apply = |param, value, ticks| {
            apply_param(&mut recipe, param, value, ticks, Some(0), 0, None)
                .unwrap()
                .unwrap()
        };
        assert_eq!(apply(temp, Some(4100.), 0).value, Temperature.text(4100.));
        apply(Param::Setting(Tint), Some(-12.), 0);
        apply(Param::Setting(Exposure), Some(1.), 0);
        let adjust = recipe.masks[0].adjust;
        assert_eq!(adjust.white_balance, Some(light(4100., -12.)));
        assert_eq!([adjust.temperature, adjust.tint], [0.; 2]);
        assert_eq!(adjust.exposure, 1.);
        assert_eq!(temp.local_shown(&adjust), Some(4100.));
        assert!(temp.in_photo_units(&adjust));
        assert!(!Param::Setting(Exposure).in_photo_units(&adjust));
        assert!(!temp.in_photo_units(&LocalAdjust::default()));

        // A dial and Slider Keys step it as they step the photo's.
        apply_param(&mut recipe, temp, None, 1, Some(0), 0, None).unwrap();
        let turned = Temperature.turned(4100., 1);
        assert_eq!(
            temp.local_shown(&recipe.masks[0].adjust),
            Some(Temperature.shown(turned) as f32)
        );
        let steps = [(KeyStep::Normal, 1.)];
        let out = apply_key_steps(&mut recipe, Temperature, Some(0), &steps, None).unwrap();
        let stepped = Temperature.key_stepped_by(turned, KeyStep::Normal, 1.);
        assert!(out.changed);
        assert_eq!(out.text, Temperature.text(stepped));
        assert_eq!(
            recipe.masks[0].adjust.white_balance.unwrap().temperature,
            stepped
        );
        recipe.masks[0].adjust.validate().unwrap();
    }

    #[test]
    fn apply_param_sets_global_and_mask_values_with_expected_steps() {
        let mut recipe = Recipe::default();
        let step = apply_param(
            &mut recipe,
            Param::Setting(Exposure),
            Some(1.25),
            0,
            None,
            0,
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(recipe.exposure, 1.25);
        assert_eq!(step.name, "Exposure");
        assert_eq!(step.value, "+1.25");

        // Re-applying identical value produces no step.
        assert_eq!(
            apply_param(
                &mut recipe,
                Param::Setting(Exposure),
                Some(1.25),
                0,
                None,
                0,
                None
            )
            .unwrap(),
            None
        );

        // Non-finite value is rejected.
        assert_eq!(
            apply_param(
                &mut recipe,
                Param::Setting(Exposure),
                Some(f32::NAN),
                0,
                None,
                0,
                None
            ),
            Err(ParamError::InvalidValue)
        );

        // Unknown mask returns UnknownMask; unsupported parameter on valid mask returns UnsupportedMaskParameter.
        assert_eq!(
            apply_param(
                &mut recipe,
                Param::Setting(Exposure),
                Some(0.5),
                0,
                Some(0),
                0,
                None
            ),
            Err(ParamError::UnknownMask)
        );
        recipe.masks.push(MaskGroup {
            components: vec![MaskComponent::new(MaskShape::Linear {
                from: [0.0, 0.0],
                to: [1.0, 1.0],
            })],
            ..Default::default()
        });
        assert_eq!(
            apply_param(
                &mut recipe,
                Param::Setting(Vibrance),
                Some(10.0),
                0,
                Some(0),
                0,
                None
            ),
            Err(ParamError::UnsupportedMaskParameter)
        );
        let mask_step = apply_param(
            &mut recipe,
            Param::Setting(Exposure),
            Some(0.5),
            0,
            Some(0),
            0,
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(recipe.masks[0].adjust.exposure, 0.5);
        assert_eq!(mask_step.name, "Linear Gradient Exposure");
        assert_eq!(mask_step.value, "+0.50");
    }

    #[test]
    fn apply_key_steps_and_curve_match_expected_steps() {
        let mut recipe = Recipe::default();
        let outcome =
            apply_key_steps(&mut recipe, Exposure, None, &[(KeyStep::Normal, 1.)], None).unwrap();
        assert!(outcome.changed);
        assert!(recipe.exposure > 0.0);
        assert_eq!(outcome.label, "Exposure");

        let curve = ToneCurve {
            points: vec![[0.0, 0.0], [0.5, 0.6], [1.0, 1.0]],
            ..Default::default()
        };
        let step = apply_curve(&mut recipe, CurveChannel::Red, curve.clone()).unwrap();
        assert_eq!(step.name, "Point Curve");
        assert_eq!(step.value, "Red");
        assert_eq!(apply_curve(&mut recipe, CurveChannel::Red, curve), None);
    }

    #[test]
    fn apply_param_batch_sets_global_and_mask_batches_atomically() {
        let mut recipe = Recipe::default();
        // Single-entry batch keeps the caller's step name (used by extension proposals).
        let single = apply_param_batch(
            &mut recipe,
            &[(Param::Setting(Exposure), 0.5)],
            None,
            0,
            "Brighten",
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(single.name, "Brighten");
        assert_eq!(single.value, "");

        // Multiple global parameters apply together as one step.
        let batch = [
            (Param::Setting(Exposure), 0.85),
            (Param::Setting(Contrast), 5.0),
            (Param::Setting(Highlights), -65.0),
            (Param::Setting(Shadows), 38.0),
        ];
        let step = apply_param_batch(&mut recipe, &batch, None, 0, "Set Parameters", None)
            .unwrap()
            .unwrap();
        assert_eq!(step.name, "Set Parameters");
        assert_eq!(step.value, "");
        assert!((recipe.exposure - 0.85).abs() < 1e-6);
        assert!((recipe.contrast - 0.05).abs() < 1e-6);
        assert!((recipe.highlights + 0.65).abs() < 1e-6);
        assert!((recipe.shadows - 0.38).abs() < 1e-6);

        // Re-applying identical values produces no step.
        assert_eq!(
            apply_param_batch(&mut recipe, &batch, None, 0, "Set Parameters", None).unwrap(),
            None
        );

        // Any non-finite value fails without mutating the recipe.
        let snapshot = recipe.clone();
        assert_eq!(
            apply_param_batch(
                &mut recipe,
                &[
                    (Param::Setting(Exposure), 2.0),
                    (Param::Setting(Contrast), f32::NAN),
                ],
                None,
                0,
                "Set Parameters",
                None,
            ),
            Err(ParamError::InvalidValue)
        );
        assert_eq!(recipe, snapshot);

        // Mask batching: unknown mask and unsupported parameter fail atomically.
        assert_eq!(
            apply_param_batch(
                &mut recipe,
                &[
                    (Param::Setting(Exposure), 0.5),
                    (Param::Setting(Contrast), 10.0),
                ],
                Some(0),
                0,
                "Set Parameters",
                None,
            ),
            Err(ParamError::UnknownMask)
        );
        recipe.masks.push(MaskGroup {
            components: vec![MaskComponent::new(MaskShape::Linear {
                from: [0.0, 0.0],
                to: [1.0, 1.0],
            })],
            ..Default::default()
        });
        let before_mask = recipe.clone();
        assert_eq!(
            apply_param_batch(
                &mut recipe,
                &[
                    (Param::Setting(Exposure), 1.0),
                    (Param::Setting(Vibrance), 25.0),
                ],
                Some(0),
                0,
                "Set Parameters",
                None,
            ),
            Err(ParamError::UnsupportedMaskParameter)
        );
        assert_eq!(recipe, before_mask);

        let mask_step = apply_param_batch(
            &mut recipe,
            &[
                (Param::Setting(Exposure), 0.5),
                (Param::Setting(Temperature), 35.0),
            ],
            Some(0),
            0,
            "Set Parameters",
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(mask_step.name, "Linear Gradient Set Parameters");
        assert!((recipe.masks[0].adjust.exposure - 0.5).abs() < 1e-6);
        assert!((recipe.masks[0].adjust.temperature - 0.35).abs() < 1e-6);
    }

    #[test]
    fn apply_param_batch_enables_each_switched_off_panel_it_changes() {
        use crate::model::panels::{Panel, PanelState};

        let mut recipe = Recipe::default();
        recipe.panels.set(Panel::Detail, PanelState::Off);
        recipe.panels.set(Panel::ColorMixer, PanelState::Off);

        // Unchanged Detail setting alongside an Exposure edit leaves Detail Off.
        let unchanged_sharpening = Param::Setting(SharpeningAmount).shown(&mut recipe, 0) as f32;
        apply_param_batch(
            &mut recipe,
            &[
                (Param::Setting(Exposure), 0.5),
                (Param::Setting(SharpeningAmount), unchanged_sharpening),
            ],
            None,
            0,
            "Set Parameters",
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(recipe.panels.state(Panel::Detail), PanelState::Off);
        assert_eq!(recipe.panels.state(Panel::ColorMixer), PanelState::Off);

        // Mixed batch changing Basic + Detail + ColorMixer turns on both switched-off panels.
        apply_param_batch(
            &mut recipe,
            &[
                (Param::Setting(Exposure), 0.75),
                (Param::Setting(SharpeningAmount), 60.0),
                (Param::Hsl(0, 1), 20.0),
            ],
            None,
            0,
            "Set Parameters",
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(recipe.panels.state(Panel::Detail), PanelState::On);
        assert_eq!(recipe.panels.state(Panel::ColorMixer), PanelState::On);
        assert!((recipe.exposure - 0.75).abs() < 1e-6);
        assert!((recipe.sharpening - 0.4).abs() < 1e-6);
        assert!((recipe.hsl[0][1] - 0.2).abs() < 1e-6);

        // Mask batch turns on a switched-off Masks panel when a mask changes.
        recipe.masks.push(MaskGroup {
            components: vec![MaskComponent::new(MaskShape::Linear {
                from: [0.0, 0.0],
                to: [1.0, 1.0],
            })],
            ..Default::default()
        });
        recipe.panels.set(Panel::Masks, PanelState::Off);
        apply_param_batch(
            &mut recipe,
            &[
                (Param::Setting(Exposure), 0.4),
                (Param::Setting(Contrast), 10.0),
            ],
            Some(0),
            0,
            "Set Parameters",
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(recipe.panels.state(Panel::Masks), PanelState::On);
    }
}
