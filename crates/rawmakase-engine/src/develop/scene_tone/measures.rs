//! What the scene tone stage measures of a photo (docs/scene-tone-stage.md, the
//! measurement-input table).

/// A photo's measures, taken once from its reduced copy at the scene stage's input with
/// the user's Exposure at 0, so they are the same for every preview size, region and
/// export. All are log2 scene values; Exposure moves them all by its stops.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PhotoMeasures {
    /// The sensor's white for a neutral: the level at which its last channel clips.
    pub(crate) sensor_white: f32,
    /// The brightest channel's maximum on a copy reduced to `MAX_EDGE`: bright areas
    /// count, specks do not.
    pub(crate) max: f32,
    /// The darkest luminance on the reduced copy.
    pub(crate) min: f32,
    /// Its luminance's 0.1th percentile: a darkest level a few dark pixels do not move,
    /// which Camera Raw's default black follows.
    pub(crate) dark: f32,
    /// Its luminance's 99th percentile.
    pub(crate) p99: f32,
    /// Its luminance's 99th percentile excluding flat regions (tested at as-shot white
    /// balance, reduced to `MAX_EDGE`): a stop below the level SDR positive Whites
    /// stretches toward.
    pub(crate) whites_p99: f32,
    /// Non-flat 99th percentile for HDR positive Whites (including built-in lens
    /// vignetting and distortion crop, with Camera Raw's flatness floor so sparse bright
    /// subjects on noisy dark backgrounds stay anchored), leaving SDR's
    /// [`Self::whites_p99`] bit-identical.
    pub(crate) hdr_whites_p99: f32,
    /// 1st percentile across all cells on the HDR Whites grid (for narrow-DR lift).
    pub(crate) hdr_whites_p01: f32,
    /// Its luminance's 1st percentile across all reduced cells, including flat regions
    /// (so flat dark backgrounds do not trigger a false narrow-range lift): when the
    /// scene's dynamic range `whites_p99 - whites_p01` is below 5 stops, Camera Raw
    /// raises the SDR positive-Whites stretch target by `0.2 * (5 - dr)` stops.
    pub(crate) whites_p01: f32,
    /// Whether the source is a rendered file (JPEG, PNG, TIFF), which keeps the legacy
    /// rendered-file Whites, Blacks and Contrast pivot rules calibrated against Lightroom.
    pub(crate) rendered: bool,
    /// Camera Raw 18.7's Contrast pivot (encoded sRGB level) measured on the raw scene
    /// input (before the scene tone stage, profile tone curve and Dehaze). For rendered
    /// files, `contrast_pivot` uses the legacy Lightroom-calibrated rendered rule instead.
    pub(crate) contrast_pivot: f32,
}
/// As-shot white-balance quantities measured on the measurement copy that stay
/// unchanged when only Temp or Tint moves on a photo with a camera profile.
#[derive(Debug)]
pub(crate) struct AsShotMeasures {
    pub(crate) max: f32,
    pub(crate) white: f32,
    pub(crate) rendered: bool,
    /// Per `bw × bh` box cell, whether the as-shot cell is flat (excluded from
    /// `whites_p99`). Empty when `!(!grid_lum.is_empty() && !rendered && white > 1e-6)`.
    pub(crate) flat: Vec<bool>,
    pub(crate) bw: usize,
    pub(crate) bh: usize,
    /// The copy's linear scene RGB at as-shot white balance and Exposure 0.
    pub(crate) camera: std::sync::Arc<Vec<[f32; 3]>>,
}
/// What the stage cache keeps of a photo's measurement copy for the settings the
/// measures read: the measures, and the haze Dehaze uses, measured on the
/// same scene values the first time a render needs it; and what renders measure on
/// the same scene values with one more setting, by that setting.
#[derive(Debug)]
pub(crate) struct Measured {
    pub(crate) measures: PhotoMeasures,
    pub(crate) haze: std::sync::OnceLock<std::sync::Arc<super::Haze>>,
    /// The Contrast pivot by the Dehaze it was measured at.
    pivots: Kept<f32>,
    /// The Shadows/Highlights map's base by the Exposure it was built at.
    maps: Kept<std::sync::Arc<crate::develop::local_tone::MapBase>>,
    /// The copy's camera color (white balance, the profile's matrix and HueSatMap,
    /// calibration), which the map's base exposes.
    colors: std::sync::OnceLock<std::sync::Arc<Vec<[f32; 3]>>>,
    /// The copy's linear scene RGB at as-shot white balance and Exposure 0, reused
    /// across Highlights slider edits to measure the post-Highlights maximum.
    as_shot: std::sync::OnceLock<std::sync::Arc<Vec<[f32; 3]>>>,
    /// As-shot measures shared across Temp/Tint edits when the profile supplies an
    /// as-shot white balance.
    pub(crate) as_shot_measures: Option<std::sync::Arc<AsShotMeasures>>,
}
impl Measured {
    pub(crate) fn new(
        measures: PhotoMeasures,
        as_shot_measures: Option<std::sync::Arc<AsShotMeasures>>,
    ) -> Self {
        let as_shot = std::sync::OnceLock::new();
        if let Some(m) = &as_shot_measures {
            let _ = as_shot.set(m.camera.clone());
        }
        Self {
            measures,
            haze: Default::default(),
            pivots: Kept::default(),
            maps: Kept::default(),
            colors: Default::default(),
            as_shot,
            as_shot_measures,
        }
    }
    /// The copy's camera color, made by `make` unless kept. Not initialised in place: a
    /// render that waited on it could be the task its parallel work runs; renders
    /// making it at the same time make the same colors.
    pub(crate) fn colors(
        &self,
        make: impl FnOnce() -> Vec<[f32; 3]>,
    ) -> std::sync::Arc<Vec<[f32; 3]>> {
        if let Some(c) = self.colors.get() {
            return c.clone();
        }
        let colors = std::sync::Arc::new(make());
        self.colors.get_or_init(|| colors).clone()
    }
    /// The copy's linear scene RGB at as-shot white balance and Exposure 0, made by
    /// `make` unless kept.
    pub(crate) fn as_shot(
        &self,
        make: impl FnOnce() -> Vec<[f32; 3]>,
    ) -> std::sync::Arc<Vec<[f32; 3]>> {
        if let Some(c) = self.as_shot.get() {
            return c.clone();
        }
        let colors = std::sync::Arc::new(make());
        self.as_shot.get_or_init(|| colors).clone()
    }
    /// How many pivots and map bases are kept.
    #[cfg(test)]
    pub(crate) fn kept(&self) -> [usize; 2] {
        [
            self.pivots.0.lock().unwrap().len(),
            self.maps.0.lock().unwrap().len(),
        ]
    }
    /// The Shadows/Highlights map's base at Exposure `exposure`, built by `build` unless
    /// kept.
    pub(crate) fn map_base(
        &self,
        exposure: f32,
        build: impl FnOnce() -> crate::develop::local_tone::MapBase,
    ) -> std::sync::Arc<crate::develop::local_tone::MapBase> {
        self.maps.get_or(exposure, || std::sync::Arc::new(build()))
    }
    /// The Contrast pivot at Dehaze `dehaze`, measured by `measure` unless kept.
    pub(crate) fn pivot(&self, dehaze: f32, measure: impl FnOnce() -> f32) -> f32 {
        self.pivots.get_or(dehaze, measure)
    }
}
/// Values by the setting they were made with, the last few used.
#[derive(Debug)]
struct Kept<T>(std::sync::Mutex<Vec<(u32, T)>>);
impl<T> Default for Kept<T> {
    fn default() -> Self {
        Self(Default::default())
    }
}
impl<T: Clone> Kept<T> {
    /// Values kept: a slider's few last positions.
    const LEN: usize = 4;
    /// The value for `setting`, made by `make` unless kept. Not locked while making,
    /// whose parallel work may run other renders' tasks; renders making it at the same
    /// time make the same value.
    fn get_or(&self, setting: f32, make: impl FnOnce() -> T) -> T {
        let key = setting.to_bits();
        let lock = || {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        if let Some((_, v)) = lock().iter().find(|(k, _)| *k == key) {
            return v.clone();
        }
        let value = make();
        let mut kept = lock();
        kept.retain(|(k, _)| *k != key);
        kept.insert(0, (key, value.clone()));
        kept.truncate(Self::LEN);
        value
    }
}
/// Long edge of the copy the maximum is taken on: on a 920-pixel probe Camera Raw
/// counts a bright spot fully from about 8 pixels across, and not at 2.
pub(crate) const MAX_EDGE: u32 = 128;

impl Default for PhotoMeasures {
    /// A photo whose white is the sensor's at 1 and that reaches it.
    fn default() -> Self {
        Self {
            sensor_white: 0.,
            max: 0.,
            min: -12.,
            dark: -12.,
            p99: -1.,
            whites_p99: -1.,
            hdr_whites_p99: -1.,
            hdr_whites_p01: -12.,
            whites_p01: -12.,
            rendered: false,
            contrast_pivot: crate::develop::basic_tone::TYPICAL_PIVOT,
        }
    }
}
impl PhotoMeasures {
    /// The level positive Whites follows in an HDR render (log2) at `exposure` stops:
    /// twice the non-flat 99th percentile of luminance with the same narrow-DR lift as
    /// SDR ([`Self::whites_top`]), without the sensor's white cap ([`super::hdr_whites`]).
    pub(crate) fn hdr_whites_level(&self, exposure: f32) -> f32 {
        let dr = (self.hdr_whites_p99 - self.hdr_whites_p01).max(0.);
        self.hdr_whites_p99 + exposure + 1. + 0.2 * (5. - dr).max(0.)
    }
    /// The white point (log2 W*) at `exposure` stops: the sensor's white, limited to
    /// twice the photo's maximum but not below 1; with the sensor's white below 1
    /// (negative Exposure), that white but not below 0.5, so highlights expand by at
    /// most a stop.
    pub(crate) fn white_point(&self, exposure: f32) -> f32 {
        let sensor = self.sensor_white + exposure;
        if sensor < 0. {
            sensor.max(-1.)
        } else {
            sensor.min((self.max + exposure + 1.).max(0.))
        }
    }
    /// The level SDR positive Whites stretches toward (log2) at `exposure` stops: twice
    /// the 99th percentile of non-flat luminance, lifted by `0.2 * max(0, 5 - dr)` when
    /// the photo's dynamic range `dr = whites_p99 - whites_p01` is under 5 stops, and
    /// capped at `sensor.max(sensor.clamp(-1, 0) + 1)` (Camera Raw 18.7, measured on
    /// synthetic probes; docs/scene-tone-stage.md#whites-and-blacks). Rendered files
    /// keep their legacy cap at `sensor_white`.
    pub(crate) fn whites_top(&self, exposure: f32) -> f32 {
        if self.rendered {
            return (self.whites_p99 + 1.).min(self.sensor_white) + exposure;
        }
        let sensor = self.sensor_white + exposure;
        let cap = sensor.max(sensor.clamp(-1., 0.) + 1.);
        let dr = (self.whites_p99 - self.whites_p01).max(0.);
        (self.whites_p99 + exposure + 1. + 0.2 * (5. - dr).max(0.)).min(cap)
    }
    /// The black key (log2 of the photo's darkest level) at `exposure` stops.
    pub(crate) fn black_key(&self, exposure: f32) -> f32 {
        self.min + exposure
    }
    /// The level the default black follows (log2, the 0.1th percentile of luminance) at
    /// `exposure` stops.
    pub(crate) fn dark_key(&self, exposure: f32) -> f32 {
        self.dark + exposure
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn white(sensor: f32, max: f32, exposure: f32) -> f32 {
        PhotoMeasures {
            sensor_white: sensor.log2(),
            max: max.log2(),
            min: -12.,
            dark: -12.,
            p99: -1.,
            whites_p99: -1.,
            hdr_whites_p99: -1.,
            hdr_whites_p01: -12.,
            whites_p01: -12.,
            rendered: false,
            ..Default::default()
        }
        .white_point(exposure)
        .exp2()
    }

    /// Whites stretches toward twice the photo's 99th percentile of luminance, not its
    /// maximum: on 22 training photos that level reproduces Camera Raw's Whites +100 to
    /// 0.1 stops on average, the maximum to 1.0.
    #[test]
    fn whites_stretch_toward_twice_the_99th_percentile() {
        let measures = |max: f32, p99: f32| PhotoMeasures {
            sensor_white: 1.,
            max,
            min: -12.,
            dark: -12.,
            p99,
            whites_p99: p99,
            hdr_whites_p99: p99,
            hdr_whites_p01: -12.,
            whites_p01: -12.,
            rendered: false,
            ..Default::default()
        };
        // A specular highlight at the sensor's white does not hold Whites back.
        assert_eq!(measures(1., -3.).whites_top(0.), -2.);
        // Capped at `sensor.clamp(-1, 0) + 1`; Exposure moves it.
        assert_eq!(measures(1., 0.5).whites_top(0.), 1.);
        assert_eq!(measures(1., -3.).whites_top(-1.), -3.);
        // Narrow dynamic range (< 5 stops) lifts the stretch target by 0.2 * (5 - dr).
        let narrow = PhotoMeasures {
            sensor_white: 0.,
            max: -1.,
            min: -3.,
            dark: -3.,
            p99: -1.,
            whites_p99: -1.,
            hdr_whites_p99: -1.,
            hdr_whites_p01: -3.,
            whites_p01: -3.,
            rendered: false,
            ..Default::default()
        };
        assert!((narrow.whites_top(0.) - 0.6).abs() < 1e-6);
    }

    #[test]
    fn the_white_point_follows_the_rule_measured_on_probes() {
        // A photo reaching its sensor's white keeps it as the white point.
        assert!((white(4., 4., 0.) - 4.).abs() < 1e-5);
        // A dim photo: twice its maximum.
        assert!((white(4., 1., 0.) - 2.).abs() < 1e-5);
        // Never below 1 while the sensor's white is above it.
        assert!((white(4., 0.25, 0.) - 1.).abs() < 1e-5);
        // Negative Exposure: the sensor's white, expanded by at most a stop.
        assert!((white(1., 1., -1.) - 0.5).abs() < 1e-5);
        assert!((white(1., 1., -2.) - 0.5).abs() < 1e-5);
        assert!((white(1., 1., -0.5) - 0.5f32.sqrt()).abs() < 1e-5);
        // Exposure moves the sensor's white and the photo together.
        assert!((white(2., 2., 1.) - 4.).abs() < 1e-5);
    }
}
