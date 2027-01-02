//! Protocol capabilities snapshot for [`crate::app::develop::ops::Param`].
use crate::app::develop::ops::Param;
use crate::model::masks::{LocalAdjust, MaskWhiteBalance};
use crate::model::params::ParameterId::*;

pub fn capabilities() -> Vec<super::reply::Parameter> {
    let kelvin = LocalAdjust {
        white_balance: Some(MaskWhiteBalance {
            temperature: 5500.,
            tint: 0.,
        }),
        ..Default::default()
    };
    Param::all()
        .into_iter()
        .map(|(name, param)| {
            let (min, max) = param.range(false);
            let (mask_min, mask_max) = param.range(true);
            let unit = match param {
                Param::Setting(Exposure) => "EV",
                Param::Setting(Temperature) => "kelvin",
                Param::Setting(Tint) => "tint",
                Param::Setting(Straighten) => "degrees",
                Param::Setting(SharpeningAmount) => "amount",
                Param::Setting(SharpeningRadius) => "pixels",
                _ => "percent",
            };
            let local = param.local_shown(&LocalAdjust::default()).is_some();
            super::reply::Parameter {
                name,
                unit,
                min,
                max,
                mask: local,
                mask_unit: if param == Param::Setting(Exposure) {
                    "EV"
                } else {
                    "percent"
                },
                mask_min,
                mask_max,
                kelvin_mask: param
                    .in_photo_units(&kelvin)
                    .then_some(super::reply::ParameterRange { unit, min, max }),
            }
        })
        .collect()
}
