//! Masks with a light of their own ([`MaskWhiteBalance`]): the camera stage at each
//! mask's white balance, blended over a pixel by the masks that reach it.
//!
//! A mask's light replaces the photo's white balance rather than adding to it, so these
//! are not slots of a [`LocalDelta`](super::LocalDelta): two masks with the same light
//! give that light where they overlap, not twice the change. Everything the photo's
//! Temperature and Tint set in the camera stage is taken at the mask's instead (the
//! channel gains, the profile's matrix and how its two HueSatMaps blend), so a pixel a
//! mask covers in full leaves that stage the same whatever the photo's white balance is.
use super::MaskWeights;
use crate::camera_data::Metadata;
use crate::model::masks::MaskWhiteBalance;
use crate::model::recipe::Recipe;

/// The camera stage in one light.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Light {
    /// Camera RGB, before white balance, to the camera stage's linear RGB.
    pub(crate) camera: [[f32; 3]; 3],
    /// How the profile's two HueSatMaps blend.
    pub(crate) hue_weight: f32,
}
impl Light {
    /// Parameters per mask in the GPU's table: the mask's strength, then its light.
    pub(crate) const PARAMS: usize = 11;
    fn new(m: &Metadata, r: &Recipe, light: &MaskWhiteBalance) -> Self {
        // As the photo would develop at this white balance.
        let mut at = Recipe {
            masks: Vec::new(),
            ..r.clone()
        };
        at.temperature = light.temperature;
        at.tint = light.tint;
        at.update_wb(m);
        let matrix = crate::develop::pipeline::profile_matrix(m, &at);
        Self {
            camera: matrix.map(|row| std::array::from_fn(|c| row[c] * at.wb[c])),
            hue_weight: r
                .profile
                .as_ref()
                .map_or(0., |p| p.weight(light.temperature)),
        }
    }
}
/// The lights at one pixel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PixelLight {
    /// How much of the pixel the masks' lights take (0–1); the rest is the photo's.
    pub(crate) coverage: f32,
    /// The lights' sum, each times its share of the pixel; the shares add up to
    /// `coverage`.
    pub(crate) light: Light,
}
/// Each weighed mask's light, in the weights' order, with the mask's strength: its
/// Amount, at most 1, as no light lies beyond the one the mask names.
#[derive(Clone, Debug)]
pub(crate) struct MaskLights(Vec<Option<(f32, Light)>>);
impl MaskLights {
    /// `None` when no weighed mask has a light `m` can develop in.
    pub(crate) fn new(m: &Metadata, r: &Recipe, weights: &MaskWeights) -> Option<Self> {
        if m.is_rendered() || m.monochrome {
            return None;
        }
        let lights: Vec<_> = weights
            .group_indices
            .iter()
            .map(|i| {
                let mask = r.masks.get(*i)?;
                let light = mask.adjust.white_balance.as_ref()?;
                Some((mask.amount.clamp(0., 1.), Light::new(m, r, light)))
            })
            .collect();
        lights.iter().any(Option::is_some).then_some(Self(lights))
    }
    /// The lights at pixel `i`; `None` when none reaches it.
    ///
    /// Masks take their weight of the pixel each. Where they overlap past the whole of
    /// it they share it in proportion, so crossing gradients of one light keep that
    /// light across the seam.
    pub(crate) fn at(&self, weights: &MaskWeights, i: usize) -> Option<PixelLight> {
        let n = self.0.len();
        let w = &weights.data[i * n..(i + 1) * n];
        let mut total = 0.;
        let mut sum = Light::default();
        for (light, byte) in self.0.iter().zip(w) {
            let Some((strength, light)) = light else {
                continue;
            };
            let share = strength * *byte as f32 / 255.;
            total += share;
            for (to, from) in sum.camera.iter_mut().zip(&light.camera) {
                for (to, from) in to.iter_mut().zip(from) {
                    *to += share * from;
                }
            }
            sum.hue_weight += share * light.hue_weight;
        }
        if total <= 0. {
            return None;
        }
        let over = total.max(1.);
        Some(PixelLight {
            coverage: total.min(1.),
            light: Light {
                camera: sum.camera.map(|row| row.map(|v| v / over)),
                hue_weight: sum.hue_weight / over,
            },
        })
    }
    /// The GPU's table, [`Light::PARAMS`] per mask; strength 0 for one without a light.
    pub(crate) fn params(&self) -> Vec<f32> {
        self.0
            .iter()
            .flat_map(|light| {
                let (strength, light) = light.unwrap_or_default();
                let mut p = [0.; Light::PARAMS];
                p[0] = strength;
                p[1..10].copy_from_slice(light.camera.as_flattened());
                p[10] = light.hue_weight;
                p
            })
            .collect()
    }
}
