//! Image Sizing's Resize to Fit: how big an export is, as Lightroom's Export
//! dialog offers it. An export is never enlarged: a photo already within the
//! size is exported at its own size, whatever the mode.
//!
//! The engine renders to a long edge in pixels. [`Fit::max_edge`] turns a mode
//! into that long edge for one photo's cropped size, so every mode reaches the
//! engine the way Long Edge always has.
use serde::{Deserialize, Serialize};

/// The largest edge an export can have, in pixels.
pub const MAX_EDGE: u32 = 30_000;

/// Centimetres in an inch.
const CM_PER_INCH: f64 = 2.54;

/// What Resize to Fit fits the photo to. Every mode keeps the photo's aspect
/// ratio.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FitMode {
    /// Within a box `width` wide and `height` tall, as given.
    WidthHeight,
    /// Within a box of `width` × `height` either way round, so 1080 × 1350
    /// takes portrait and landscape photos alike.
    Dimensions,
    #[default]
    LongEdge,
    ShortEdge,
    /// To a number of pixels, in millions.
    Megapixels,
    /// To a percentage of the photo's own size.
    Percentage,
}
impl FitMode {
    pub const ALL: [Self; 6] = [
        Self::WidthHeight,
        Self::Dimensions,
        Self::LongEdge,
        Self::ShortEdge,
        Self::Megapixels,
        Self::Percentage,
    ];
    /// Its name in the Resize to Fit menu, which is Lightroom's.
    pub fn label(self) -> &'static str {
        match self {
            Self::WidthHeight => "Width & Height",
            Self::Dimensions => "Dimensions",
            Self::LongEdge => "Long Edge",
            Self::ShortEdge => "Short Edge",
            Self::Megapixels => "Megapixels",
            Self::Percentage => "Percentage",
        }
    }
    /// Whether the mode's size is a length, which can be given in inches or
    /// centimetres as well as pixels.
    pub fn uses_unit(self) -> bool {
        !matches!(self, Self::Megapixels | Self::Percentage)
    }
}

/// The unit Resize to Fit's lengths are given in. Inches and centimetres
/// become pixels at the export's Resolution.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SizeUnit {
    #[default]
    Pixels,
    Inches,
    Centimeters,
}
impl SizeUnit {
    pub const ALL: [Self; 3] = [Self::Pixels, Self::Inches, Self::Centimeters];
    /// Its name in the units menu.
    pub fn label(self) -> &'static str {
        match self {
            Self::Pixels => "pixels",
            Self::Inches => "in",
            Self::Centimeters => "cm",
        }
    }
    /// Pixels in one of this unit at `ppi` pixels per inch (clamped to the
    /// exportable `1..=10_000` range, matching EXIF metadata encoding).
    pub fn pixels_per(self, ppi: u32) -> f64 {
        let ppi = f64::from(ppi.clamp(1, 10_000));
        match self {
            Self::Pixels => 1.,
            Self::Inches => ppi,
            Self::Centimeters => ppi / CM_PER_INCH,
        }
    }
}

/// The unit Resolution is shown in. The settings keep pixels per inch
/// whichever is shown, so releases before the choice read the same value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ResolutionUnit {
    #[default]
    PerInch,
    PerCentimeter,
}
impl ResolutionUnit {
    pub const ALL: [Self; 2] = [Self::PerInch, Self::PerCentimeter];
    pub fn label(self) -> &'static str {
        match self {
            Self::PerInch => "pixels per inch",
            Self::PerCentimeter => "pixels per cm",
        }
    }
    /// `ppi` in this unit (clamped to `1..=10_000`).
    pub fn from_ppi(self, ppi: u32) -> f64 {
        let ppi = f64::from(ppi.clamp(1, 10_000));
        match self {
            Self::PerInch => ppi,
            Self::PerCentimeter => ppi / CM_PER_INCH,
        }
    }
    /// `value` in this unit as whole pixels per inch.
    pub fn to_ppi(self, value: f64) -> u32 {
        let ppi = match self {
            Self::PerInch => value,
            Self::PerCentimeter => value * CM_PER_INCH,
        };
        ppi.round().clamp(1., 10_000.) as u32
    }
}

/// Resize to Fit's mode and the size each mode was last given, so switching
/// modes back finds its own value. Lengths are in `unit`.
///
/// Saved as `export.json`'s `fit` object, with `long_edge` beside it for
/// releases that know only Long Edge in pixels; see
/// [`super::ExportSettings::from_value`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Fit {
    pub mode: FitMode,
    pub unit: SizeUnit,
    /// Width & Height's and Dimensions' box.
    pub width: f64,
    pub height: f64,
    pub long_edge: f64,
    pub short_edge: f64,
    pub megapixels: f64,
    /// 1–100: an export is never enlarged.
    pub percent: f64,
}
impl Default for Fit {
    fn default() -> Self {
        Self::long_edge(2048)
    }
}

/// The bounds of each value, which the dialog offers and
/// [`Fit::validate`] checks.
pub const MEGAPIXELS_MIN: f64 = 0.01;
pub const MEGAPIXELS_MAX: f64 = 900.;
pub const PERCENT_MIN: f64 = 1.;
pub const PERCENT_MAX: f64 = 100.;

impl Fit {
    /// Long Edge at `pixels`, with the other modes at their defaults: what
    /// settings saved before the other modes mean.
    pub fn long_edge(pixels: u32) -> Self {
        Self {
            mode: FitMode::LongEdge,
            unit: SizeUnit::Pixels,
            width: 2048.,
            height: 2048.,
            long_edge: f64::from(pixels),
            short_edge: 1080.,
            megapixels: 12.,
            percent: 50.,
        }
    }
    /// The scale a `width` × `height` photo is exported at, at most 1, with
    /// lengths taken at `ppi`.
    fn scale(&self, width: u32, height: u32, ppi: u32) -> f64 {
        let (w, h) = (f64::from(width.max(1)), f64::from(height.max(1)));
        let (long, short) = (w.max(h), w.min(h));
        let px = |v: f64| (v * self.unit.pixels_per(ppi)).round();
        let scale = match self.mode {
            FitMode::WidthHeight => (px(self.width) / w).min(px(self.height) / h),
            FitMode::Dimensions => {
                let (a, b) = (px(self.width), px(self.height));
                (a.max(b) / long).min(a.min(b) / short)
            }
            FitMode::LongEdge => px(self.long_edge) / long,
            FitMode::ShortEdge => px(self.short_edge) / short,
            FitMode::Megapixels => (self.megapixels * 1e6 / (w * h)).sqrt(),
            FitMode::Percentage => self.percent / 100.,
        };
        if scale.is_finite() {
            scale.clamp(0., 1.)
        } else {
            1.
        }
    }
    /// The long edge, in pixels, the engine renders a `width` × `height` photo
    /// (cropped, as exported) to, or 0 for its own size. The engine rounds the
    /// other edge from it, which gives the mode's own edge exactly: a short
    /// edge of 1080 comes out 1080, not 1079.
    pub fn max_edge(&self, width: u32, height: u32, ppi: u32) -> u32 {
        let scale = self.scale(width, height, ppi);
        let long = width.max(height);
        if scale >= 1. {
            return 0;
        }
        ((f64::from(long) * scale).round() as u32).clamp(1, long)
    }
    /// The size a `width` × `height` photo is exported at, rounded as the
    /// engine rounds it from [`Self::max_edge`].
    pub fn size(&self, width: u32, height: u32, ppi: u32) -> (u32, u32) {
        let edge = self.max_edge(width, height, ppi);
        let long = width.max(height);
        if edge == 0 || long <= edge {
            return (width, height);
        }
        let scale = f64::from(edge) / f64::from(long);
        let round = |v: u32| ((f64::from(v) * scale).round() as u32).max(1);
        (round(width), round(height))
    }
    /// Long Edge's value in whole pixels at `ppi`, which releases that know
    /// only Long Edge read as `long_edge`.
    pub fn long_edge_pixels(&self, ppi: u32) -> u32 {
        let px = self.long_edge * self.unit.pixels_per(ppi);
        if px.is_finite() {
            px.round().clamp(1., f64::from(MAX_EDGE)) as u32
        } else {
            1
        }
    }
    /// Gives the lengths in `unit`, converted at `ppi` so each still names the
    /// same size: 3000 pixels at 300 ppi become 10 in. Inches and centimetres
    /// keep their full precision (the dialog rounds only what it shows), so a
    /// valid size stays valid; pixels are whole.
    pub fn set_unit(&mut self, unit: SizeUnit, ppi: u32) {
        if unit == self.unit {
            return;
        }
        let factor = self.unit.pixels_per(ppi) / unit.pixels_per(ppi);
        let convert = |v: f64| {
            let v = v * factor;
            if unit == SizeUnit::Pixels {
                v.round()
            } else {
                v
            }
        };
        self.width = convert(self.width);
        self.height = convert(self.height);
        self.long_edge = convert(self.long_edge);
        self.short_edge = convert(self.short_edge);
        self.unit = unit;
    }
    /// The lengths the mode uses, in its unit.
    fn lengths(&self) -> Vec<f64> {
        match self.mode {
            FitMode::WidthHeight | FitMode::Dimensions => vec![self.width, self.height],
            FitMode::LongEdge => vec![self.long_edge],
            FitMode::ShortEdge => vec![self.short_edge],
            FitMode::Megapixels | FitMode::Percentage => Vec::new(),
        }
    }
    /// Whether the mode's size can be exported at `ppi`: each length above 0
    /// and at most [`MAX_EDGE`] pixels, megapixels and percentages within
    /// their bounds. A failure is [`rawmakase_model::error::Invalid`].
    pub fn validate(&self, ppi: u32) -> anyhow::Result<()> {
        for length in self.lengths() {
            let px = length * self.unit.pixels_per(ppi);
            require!(
                // A whole pixel converted to a print unit and back can come out a
                // hair under 1, which still renders as 1.
                px.is_finite() && px >= 1. - 1e-6,
                "The export size must be at least 1 pixel"
            );
            let rounded = px.round();
            if rounded > f64::from(MAX_EDGE) {
                if self.unit == SizeUnit::Pixels {
                    refuse!("Export edge must not exceed {MAX_EDGE} pixels");
                }
                refuse!(
                    "At {ppi} ppi that is {rounded} pixels; an export edge must not exceed {MAX_EDGE}"
                );
            }
        }
        match self.mode {
            FitMode::Megapixels => require!(
                (MEGAPIXELS_MIN..=MEGAPIXELS_MAX).contains(&self.megapixels),
                "Megapixels must be {MEGAPIXELS_MIN}–{MEGAPIXELS_MAX}"
            ),
            FitMode::Percentage => require!(
                (PERCENT_MIN..=PERCENT_MAX).contains(&self.percent),
                "Percentage must be {PERCENT_MIN}–{PERCENT_MAX}"
            ),
            _ => {}
        }
        Ok(())
    }
}

/// The saved `fit` object when this release can't read all of it: one whose mode
/// or unit only a later release knows (`whole`), which Long Edge at `long_edge`
/// stands in for, as it does in releases before the other modes, or the fields
/// a later release added to it (`extra`). Saved back: the whole until Resize to
/// Fit is changed here ([`super::ExportSettings::clear_later_fit`]), the extra
/// fields always.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LaterFit {
    pub(super) whole: Option<serde_json::Value>,
    extra: serde_json::Map<String, serde_json::Value>,
}
impl LaterFit {
    /// Whether Resize to Fit's mode or unit is one only a later release knows,
    /// which Long Edge stands in for here.
    pub fn is_later(&self) -> bool {
        self.whole.is_some()
    }
}

/// The `fit` object's fields this release writes. `over` is the `long_edge` it
/// was saved beside, and `over_ppi` is the `ppi` a physical-unit fit was saved
/// beside: when either differs, an earlier release changed the size or
/// resolution since, and Long Edge at its pixel value wins.
const KNOWN: [&str; 10] = [
    "mode",
    "unit",
    "width",
    "height",
    "long_edge",
    "short_edge",
    "megapixels",
    "percent",
    "over",
    "over_ppi",
];

/// Takes `long_edge` and `fit` out of saved settings and reads Resize to Fit
/// from them; settings without `fit` are Long Edge at `long_edge`.
pub(super) fn read(saved: &mut serde_json::Value) -> (Fit, LaterFit) {
    let Some(map) = saved.as_object_mut() else {
        return (Fit::default(), LaterFit::default());
    };
    let edge = map
        .remove("long_edge")
        .and_then(|v| v.as_u64())
        .map_or(2048, |v| v.min(u64::from(u32::MAX)) as u32);
    let ppi = map
        .get("ppi")
        .and_then(|v| v.as_u64())
        .map_or(240, |v| v.clamp(1, 10_000) as u32);
    let Some(saved_fit) = map.remove("fit") else {
        return (Fit::long_edge(edge), LaterFit::default());
    };
    // Changed since by a release that knows only Long Edge, which then wins,
    // whatever the object holds.
    let over_ppi = saved_fit
        .get("over_ppi")
        .and_then(|v| v.as_u64())
        .map(|v| v.clamp(1, 10_000) as u32);
    let ppi_changed = over_ppi.is_some_and(|saved_ppi| saved_ppi != ppi);
    let changed =
        saved_fit.get("over").and_then(|v| v.as_u64()) != Some(u64::from(edge)) || ppi_changed;
    let extra: serde_json::Map<String, serde_json::Value> = saved_fit
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, _)| !KNOWN.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let Ok(mut fit) = Fit::deserialize(&saved_fit) else {
        let whole = (!changed).then_some(saved_fit);
        return (Fit::long_edge(edge), LaterFit { whole, extra });
    };
    if changed {
        // In pixels, so the size that release saved is the size exported.
        fit.set_unit(SizeUnit::Pixels, over_ppi.unwrap_or(ppi));
        fit.mode = FitMode::LongEdge;
        fit.long_edge = f64::from(edge);
    }
    (fit, LaterFit { whole: None, extra })
}

/// Writes Resize to Fit into saved settings: `long_edge` always, and `fit`
/// unless it is plain Long Edge in pixels with nothing else changed, so
/// settings that never left Long Edge save as releases before the modes did.
pub(super) fn write(
    saved: &mut serde_json::Value,
    fit: &Fit,
    later: &LaterFit,
    ppi: u32,
) -> serde_json::Result<()> {
    let edge = fit.long_edge_pixels(ppi);
    saved["long_edge"] = edge.into();
    if let Some(whole) = &later.whole {
        let mut whole = whole.clone();
        if let Some(map) = whole.as_object_mut()
            && map.contains_key("over_ppi")
        {
            map.insert("over_ppi".into(), ppi.clamp(1, 10_000).into());
        }
        saved["fit"] = whole;
        return Ok(());
    }
    if later.extra.is_empty() && *fit == Fit::long_edge(edge) {
        return Ok(());
    }
    let mut object = match serde_json::to_value(fit)? {
        serde_json::Value::Object(map) => map,
        _ => serde_json::Map::new(),
    };
    object.insert("over".into(), edge.into());
    if fit.mode.uses_unit() && fit.unit != SizeUnit::Pixels {
        object.insert("over_ppi".into(), ppi.clamp(1, 10_000).into());
    }
    for (k, v) in &later.extra {
        object.entry(k.clone()).or_insert_with(|| v.clone());
    }
    saved["fit"] = serde_json::Value::Object(object);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fit(mode: FitMode, configure: impl FnOnce(&mut Fit)) -> Fit {
        let mut fit = Fit {
            mode,
            ..Fit::default()
        };
        configure(&mut fit);
        fit
    }

    #[test]
    fn long_edge_sizes_as_it_always_has() {
        let f = Fit::long_edge(2048);
        assert_eq!(f.size(6000, 4000, 240), (2048, 1365));
        assert_eq!(f.max_edge(6000, 4000, 240), 2048);
        // Never enlarged: the engine's "own size".
        assert_eq!(f.max_edge(1600, 1200, 240), 0);
        assert_eq!(f.size(1600, 1200, 240), (1600, 1200));
    }

    #[test]
    fn width_and_height_fit_the_box_as_given() {
        let f = fit(FitMode::WidthHeight, |f| {
            (f.width, f.height) = (1080., 1350.)
        });
        assert_eq!(f.size(6000, 4000, 240), (1080, 720));
        assert_eq!(f.size(4000, 6000, 240), (900, 1350));
    }

    #[test]
    fn dimensions_fit_either_orientation() {
        let f = fit(FitMode::Dimensions, |f| {
            (f.width, f.height) = (1080., 1350.)
        });
        assert_eq!(f.size(4000, 5000, 240), (1080, 1350));
        assert_eq!(f.size(5000, 4000, 240), (1350, 1080));
        assert_eq!(f.size(6000, 4000, 240), (1350, 900));
    }

    #[test]
    fn short_edge_comes_out_exact_on_awkward_crops() {
        let f = fit(FitMode::ShortEdge, |f| f.short_edge = 1080.);
        for (w, h) in [
            (6000, 4000),
            (5997, 3999),
            (4001, 6007),
            (7952, 5304),
            (3001, 2999),
        ] {
            let (ow, oh) = f.size(w, h, 240);
            assert_eq!(ow.min(oh), 1080, "{w}×{h} → {ow}×{oh}");
        }
    }

    #[test]
    fn the_binding_edge_of_a_box_comes_out_exact() {
        let f = fit(FitMode::WidthHeight, |f| {
            (f.width, f.height) = (1000., 333.)
        });
        for (w, h) in [(6000, 4000), (5997, 3999), (4001, 6007), (3001, 2999)] {
            let (ow, oh) = f.size(w, h, 240);
            assert!(ow <= 1000 && oh <= 333, "{w}×{h} → {ow}×{oh}");
            assert!(ow == 1000 || oh == 333, "{w}×{h} → {ow}×{oh}");
        }
    }

    #[test]
    fn megapixels_and_percentage_scale_the_area_and_edges() {
        let mp = fit(FitMode::Megapixels, |f| f.megapixels = 6.);
        let (w, h) = mp.size(6000, 4000, 240);
        assert_eq!((w, h), (3000, 2000));
        let pc = fit(FitMode::Percentage, |f| f.percent = 25.);
        assert_eq!(pc.size(6000, 4000, 240), (1500, 1000));
        assert_eq!(
            fit(FitMode::Percentage, |f| f.percent = 100.).max_edge(6000, 4000, 240),
            0
        );
    }

    #[test]
    fn print_lengths_become_pixels_at_the_resolution() {
        let f = fit(FitMode::LongEdge, |f| {
            f.unit = SizeUnit::Inches;
            f.long_edge = 10.;
        });
        assert_eq!(f.size(6000, 4000, 300), (3000, 2000));
        assert_eq!(f.size(6000, 4000, 240), (2400, 1600));
        let cm = fit(FitMode::Dimensions, |f| {
            f.unit = SizeUnit::Centimeters;
            (f.width, f.height) = (15., 10.);
        });
        // 15 cm at 254 ppi is 1500 px.
        assert_eq!(cm.size(6000, 4000, 254), (1500, 1000));
    }

    #[test]
    fn changing_unit_keeps_the_size() {
        let mut f = Fit::long_edge(3000);
        f.set_unit(SizeUnit::Inches, 300);
        assert!((f.long_edge - 10.).abs() < 1e-9);
        f.set_unit(SizeUnit::Centimeters, 300);
        assert!((f.long_edge - 25.4).abs() < 1e-9);
        f.set_unit(SizeUnit::Pixels, 300);
        assert_eq!(f.long_edge, 3000.);
        assert_eq!(f.long_edge_pixels(300), 3000);
    }

    #[test]
    fn a_tiny_size_survives_a_change_of_unit() {
        // Round 1 review: 1 px at 300 ppi rounded to 0.00 in and was refused.
        // Round 2: in centimetres it came back as 0.9999999999999999 px.
        for unit in [SizeUnit::Inches, SizeUnit::Centimeters] {
            for ppi in [72, 240, 300, 1200] {
                let mut f = Fit::long_edge(1);
                f.set_unit(unit, ppi);
                assert!(f.validate(ppi).is_ok(), "{unit:?} {ppi}: {}", f.long_edge);
                assert_eq!(f.long_edge_pixels(ppi), 1);
                f.set_unit(SizeUnit::Pixels, ppi);
                assert_eq!(f.long_edge, 1.);
            }
        }
    }

    #[test]
    fn sizes_beyond_the_engine_or_nothing_are_refused() {
        assert!(Fit::long_edge(30_000).validate(240).is_ok());
        assert!(Fit::long_edge(30_001).validate(240).is_err());
        assert!(Fit::long_edge(0).validate(240).is_err());
        let inches = fit(FitMode::LongEdge, |f| {
            f.unit = SizeUnit::Inches;
            f.long_edge = 200.;
        });
        assert!(inches.validate(100).is_ok());
        assert!(inches.validate(300).is_err());
        assert!(
            fit(FitMode::Percentage, |f| f.percent = 0.)
                .validate(240)
                .is_err()
        );
        assert!(
            fit(FitMode::Megapixels, |f| f.megapixels = f64::NAN)
                .validate(240)
                .is_err()
        );
        // Another mode's value doesn't matter.
        assert!(
            fit(FitMode::Percentage, |f| f.long_edge = 0.)
                .validate(240)
                .is_ok()
        );
    }

    #[test]
    fn resolution_units_keep_pixels_per_inch() {
        let cm = ResolutionUnit::PerCentimeter;
        assert_eq!(cm.to_ppi(100.), 254);
        assert_eq!(cm.to_ppi(cm.from_ppi(300).round()), 300);
        assert_eq!(ResolutionUnit::PerInch.to_ppi(240.), 240);
    }
}

#[cfg(test)]
mod saved_tests {
    use super::super::ExportSettings;
    use super::*;
    use serde_json::json;

    fn read(value: serde_json::Value) -> ExportSettings {
        ExportSettings::from_value(value).unwrap()
    }
    fn dimensions() -> ExportSettings {
        ExportSettings {
            resize: true,
            fit: Fit {
                mode: FitMode::Dimensions,
                width: 1080.,
                height: 1350.,
                ..Fit::long_edge(1600)
            },
            ..ExportSettings::default()
        }
    }

    #[test]
    fn long_edge_settings_save_as_releases_before_the_modes_did() {
        let old = read(json!({"resize": true, "long_edge": 1600}));
        assert_eq!(old.fit, Fit::long_edge(1600));
        let saved = old.to_value().unwrap();
        assert_eq!(saved["long_edge"], 1600);
        assert!(saved.get("fit").is_none(), "{saved}");
        assert!(old.later_fields.0.is_empty());
    }

    #[test]
    fn another_mode_round_trips_beside_its_long_edge() {
        let s = dimensions();
        let saved = s.to_value().unwrap();
        // What a release before the modes reads: Long Edge's own value.
        assert_eq!(saved["long_edge"], 1600);
        assert_eq!(saved["fit"]["mode"], "Dimensions");
        assert_eq!(read(saved).fit, s.fit);
    }

    #[test]
    fn a_long_edge_changed_by_an_earlier_release_wins() {
        let mut saved = dimensions().to_value().unwrap();
        // That release keeps `fit` among its later fields and saves its own Long Edge.
        saved["long_edge"] = 900.into();
        let s = read(saved.clone());
        assert_eq!(s.fit.mode, FitMode::LongEdge);
        assert_eq!(s.fit.long_edge, 900.);
        assert_eq!((s.fit.width, s.fit.height), (1080., 1350.));
        // In inches too, the pixels that release saved are what is exported
        // (round 1 review: 901 px became 3.75 in, so 900 px).
        saved["fit"]["unit"] = "Inches".into();
        saved["fit"]["width"] = 4.5.into();
        saved["ppi"] = 240.into();
        saved["long_edge"] = 901.into();
        let s = read(saved);
        assert_eq!((s.fit.unit, s.fit.long_edge), (SizeUnit::Pixels, 901.));
        assert_eq!(s.fit.width, 1080.);
        assert_eq!(s.size_for(6000, 4000), (901, 601));
        assert_eq!(s.to_value().unwrap()["long_edge"], 901);
    }

    #[test]
    fn a_long_edge_changed_by_an_earlier_release_wins_over_a_later_mode() {
        // Round 1 review: a later mode was refused though Long Edge had changed since.
        let s = read(json!({
            "resize": true, "long_edge": 900, "fit": {"mode": "Fill", "over": 1600}
        }));
        assert!(!s.later_fit.is_later());
        assert_eq!(s.fit, Fit::long_edge(900));
        assert!(s.check_output().is_ok());
    }

    #[test]
    fn a_later_mode_is_kept_and_refused_until_one_is_chosen() {
        let later = json!({"mode": "Fill", "width": 800, "height": 800, "over": 1600});
        let mut s = read(json!({"resize": true, "long_edge": 1600, "fit": later}));
        assert!(s.later_fit.is_later());
        assert_eq!(s.fit, Fit::long_edge(1600));
        let refused = s.check_output().unwrap_err();
        assert!(refused.is::<rawmakase_model::error::Invalid>());
        assert!(refused.to_string().contains("later version"), "{refused}");
        assert_eq!(s.to_value().unwrap()["fit"], later);
        // Resize off doesn't use it, so nothing is refused.
        s.resize = false;
        assert!(s.check_output().is_ok());
        s.fit.mode = FitMode::ShortEdge;
        s.clear_later_fit();
        assert_eq!(s.to_value().unwrap()["fit"]["mode"], "ShortEdge");
    }

    #[test]
    fn a_later_field_inside_fit_is_saved_back() {
        let mut saved = dimensions().to_value().unwrap();
        saved["fit"]["sharpen_after"] = true.into();
        let mut s = read(saved);
        s.fit.width = 1200.;
        let saved = s.to_value().unwrap();
        assert_eq!(saved["fit"]["sharpen_after"], true);
        assert_eq!(saved["fit"]["width"], 1200.);
        assert!(s.later_fields.0.get("fit").is_none());
    }

    #[test]
    fn resolution_unit_is_saved_only_when_chosen() {
        let mut s = ExportSettings::default();
        assert!(s.to_value().unwrap().get("resolution_unit").is_none());
        s.resolution_unit = ResolutionUnit::PerCentimeter;
        let saved = s.to_value().unwrap();
        assert_eq!(saved["resolution_unit"], "PerCentimeter");
        assert_eq!(saved["ppi"], 240);
        assert_eq!(read(saved).resolution_unit, ResolutionUnit::PerCentimeter);
    }

    #[test]
    fn sizing_follows_the_resize_switch() {
        let mut s = dimensions();
        assert_eq!(s.size_for(5000, 4000), (1350, 1080));
        assert_eq!(s.max_edge_for(5000, 4000), 1350);
        s.resize = false;
        assert_eq!(s.size_for(5000, 4000), (5000, 4000));
        assert_eq!(s.max_edge_for(5000, 4000), 0);
    }

    #[test]
    fn fractional_print_length_rounds_before_scaling() {
        // 2.01 in at 240 ppi is 482.4 px, which rounds to 482 px (not 483 px).
        let box_fit = Fit {
            mode: FitMode::WidthHeight,
            unit: SizeUnit::Inches,
            width: 4.,
            height: 2.01,
            ..Fit::default()
        };
        assert_eq!(box_fit.size(6000, 4000, 240), (723, 482));

        let dim_fit = Fit {
            mode: FitMode::Dimensions,
            unit: SizeUnit::Inches,
            width: 4.,
            height: 2.01,
            ..Fit::default()
        };
        assert_eq!(dim_fit.size(6000, 4000, 240), (723, 482));

        let short_fit = Fit {
            mode: FitMode::ShortEdge,
            unit: SizeUnit::Inches,
            short_edge: 2.01,
            ..Fit::default()
        };
        assert_eq!(short_fit.size(6000, 4000, 240), (723, 482));
    }

    #[test]
    fn length_rounding_above_max_edge_is_rejected() {
        // 120.002 in at 250 ppi is 30,000.5 px, which rounds to 30,001 px.
        let over = Fit {
            mode: FitMode::LongEdge,
            unit: SizeUnit::Inches,
            long_edge: 120.002,
            ..Fit::default()
        };
        assert!(over.validate(250).is_err());

        // 120 in at 250 ppi is exactly 30,000 px and remains valid.
        let exact = Fit {
            mode: FitMode::LongEdge,
            unit: SizeUnit::Inches,
            long_edge: 120.,
            ..Fit::default()
        };
        assert!(exact.validate(250).is_ok());
    }

    #[test]
    fn checked_max_edge_refuses_derived_edge_above_max_edge() {
        // Short Edge of 800 px on a 40,000x1,000 panorama derives 32,000 px.
        let mut s = ExportSettings {
            resize: true,
            fit: Fit {
                mode: FitMode::ShortEdge,
                short_edge: 800.,
                ..Fit::default()
            },
            ..ExportSettings::default()
        };
        assert!(s.check_size().is_ok());
        let err = s.checked_max_edge_for(40_000, 1_000).unwrap_err();
        assert!(err.is::<rawmakase_model::error::Invalid>());
        assert!(err.to_string().contains("32000"), "{err}");

        // Original-size output (resize off or scale >= 1) keeps the 0 sentinel.
        s.resize = false;
        assert_eq!(s.checked_max_edge_for(40_000, 1_000).unwrap(), 0);
        s.resize = true;
        s.fit = Fit {
            mode: FitMode::ShortEdge,
            short_edge: 1_000.,
            ..Fit::default()
        };
        assert_eq!(s.checked_max_edge_for(40_000, 1_000).unwrap(), 0);
    }

    #[test]
    fn later_extra_fields_survive_legacy_override_and_mode_change() {
        // Legacy override over an unknown mode keeps unknown fields.
        let s = read(json!({
            "resize": true,
            "long_edge": 900,
            "fit": { "mode": "Fill", "over": 1600, "future_parameter": 42 }
        }));
        assert!(!s.later_fit.is_later());
        assert_eq!(s.fit, Fit::long_edge(900));
        let saved = s.to_value().unwrap();
        assert_eq!(saved["fit"]["mode"], "LongEdge");
        assert_eq!(saved["fit"]["long_edge"], 900.);
        assert_eq!(saved["fit"]["future_parameter"], 42);

        // Replacing an unknown mode in this release also keeps unknown fields.
        let mut s = read(json!({
            "resize": true,
            "long_edge": 1600,
            "fit": { "mode": "Fill", "over": 1600, "future_parameter": 42 }
        }));
        s.fit.mode = FitMode::ShortEdge;
        s.clear_later_fit();
        let saved = s.to_value().unwrap();
        assert_eq!(saved["fit"]["mode"], "ShortEdge");
        assert_eq!(saved["fit"]["future_parameter"], 42);
    }

    #[test]
    fn unclamped_ppi_is_bounded_in_unit_conversions() {
        // Zero or oversized ppi from a hand-edited file must not produce inf/NaN
        // when switching units or diverge from the 1..=10_000 EXIF clamp.
        let mut f = Fit::long_edge(2048);
        f.set_unit(SizeUnit::Inches, 0);
        assert!(f.long_edge.is_finite() && f.width.is_finite());
        assert_eq!(f.long_edge, 2048.);
        f.set_unit(SizeUnit::Centimeters, 0);
        assert!(f.long_edge.is_finite());

        assert_eq!(SizeUnit::Inches.pixels_per(0), 1.);
        assert_eq!(SizeUnit::Inches.pixels_per(50_000), 10_000.);
        assert_eq!(ResolutionUnit::PerInch.from_ppi(0), 1.);
        assert_eq!(ResolutionUnit::PerInch.from_ppi(50_000), 10_000.);
    }

    #[test]
    fn a_ppi_change_in_an_earlier_release_falls_back_to_pixel_long_edge_for_print_units() {
        let s = ExportSettings {
            resize: true,
            ppi: 240,
            fit: Fit {
                mode: FitMode::LongEdge,
                unit: SizeUnit::Inches,
                long_edge: 100.,
                ..Fit::default()
            },
            ..ExportSettings::default()
        };
        let mut saved = s.to_value().unwrap();
        assert_eq!(saved["long_edge"], 24_000);
        assert_eq!(saved["fit"]["over_ppi"], 240);

        // An earlier release changes only ppi to 400 while keeping long_edge at 24,000.
        saved["ppi"] = 400.into();
        let reloaded = read(saved);
        assert_eq!(reloaded.fit.mode, FitMode::LongEdge);
        assert_eq!(reloaded.fit.unit, SizeUnit::Pixels);
        assert_eq!(reloaded.fit.long_edge, 24_000.);
        assert!(reloaded.check_output().is_ok());
    }

    #[test]
    fn changing_resolution_keeps_a_preserved_later_fit_with_over_ppi() {
        let later = json!({
            "mode": "Fill",
            "unit": "Inches",
            "over": 1600,
            "over_ppi": 240
        });
        let mut s = read(json!({
            "resize": true,
            "ppi": 240,
            "long_edge": 1600,
            "fit": later
        }));
        assert!(s.later_fit.is_later());

        // Changing Resolution in this release updates over_ppi on the preserved
        // object so reloading still keeps and refuses the later-release mode.
        s.ppi = 300;
        let saved = s.to_value().unwrap();
        assert_eq!(saved["fit"]["over_ppi"], 300);

        let reloaded = read(saved);
        assert!(reloaded.later_fit.is_later());
        assert!(reloaded.check_output().is_err());
    }
}
