//! Tone preparation: the curve tables a render looks up, and what it measures from the photo first (the scene tone stage's measures, the contrast pivot).
use super::*;
use crate::color::hdr_curve::{HdrChannelCurve, HdrPointCurve};

pub(crate) struct CurveSet {
    /// Where the stage stops.
    pub(super) output: PixelOutput,
    /// The color space the finished pixels are encoded in: sRGB but for an export
    /// in another space.
    pub(super) space: crate::color::OutputSpace,
    pub(super) exposure_gain: f32,
    /// Contrast as a measured Camera Raw curve.
    pub(super) basic: Option<crate::develop::tone_lut::ToneLut>,
    /// The Shadows/Highlights base level, built per image by `for_image`.
    pub(super) local: Option<crate::develop::local_tone::LocalToneMap>,
    /// The measured post-curve color mixer (rendered SDR and HDR masters; `None` on
    /// RAW SDR, where Saturation, Vibrance and HSL run before `ProfileToneCurve`).
    pub(super) mixer: Option<crate::develop::color_mixer::ColorMixer>,
    /// RAW SDR Saturation amount applied in linear ProPhoto RGB before the profile's
    /// look tables and tone curve (`color_mixer::apply_raw_saturation`); 0 for rendered
    /// files and HDR masters.
    pub(super) raw_saturation: f32,
    /// RAW SDR Vibrance lookup applied in linear ProPhoto RGB after the profile's look
    /// tables and before its tone curve (`color_mixer::RawVibrance`); `None` for
    /// rendered files, HDR masters and Vibrance 0.
    pub(super) raw_vibrance: Option<crate::develop::color_mixer::RawVibrance>,
    /// RAW SDR Color Mixer (HSL) applied in C¹-smooth linear ProPhoto HSL after
    /// [`Self::raw_vibrance`] and before the profile's tone curve
    /// (`color_mixer::RawHsl`); `None` for rendered files, HDR masters and zero HSL.
    pub(super) raw_hsl: Option<crate::develop::color_mixer::RawHsl>,
    /// The black & white mix's grid (`black_white::gray_grid`), for black & white
    /// renders.
    pub(crate) gray_grid: Option<Vec<[f32; 3]>>,
    /// Point Color swatches.
    pub(super) point_colors: Option<crate::develop::point_color::PointColors>,
    /// The measured color grading, when grading is active.
    pub(super) grade: Option<crate::develop::color_grade::ColorGrade>,
    pub(super) color_adjustments: bool,
    /// The profile look's RGB table, at the recipe's Profile Amount.
    pub(super) rgb_table: Option<crate::camera_profiles::RgbLook>,
    pub(super) calibration: crate::develop::calibration::Calibration,
    /// What Contrast follows of the photo, for the global slider and the masks'.
    pub(super) photo: crate::develop::basic_tone::PhotoTone,
    /// The measured parametric curve, when a region is set.
    pub(super) parametric: Option<crate::develop::tone_lut::ToneLut>,
    /// The master point curve, when it is not the identity: cut at white in SDR, in an
    /// HDR master as [`HdrPointCurve`] has it.
    pub(super) master: Option<CurveLut>,
    /// Each channel's curve: the user's, then in SDR the look's ([`channel_curves`]);
    /// `None` when the channel is the identity.
    pub(super) channels: [Option<CurveLut>; 3],
    /// What the scene tone stage measured of the photo.
    pub(crate) measures: crate::develop::scene_tone::PhotoMeasures,
    /// The scene tone stage (S3) for these measures.
    pub(super) scene: crate::develop::scene_tone::SceneTone,
    /// An HDR render's profile stage and limit; `None` renders SDR.
    pub(super) hdr: Option<HdrFinish>,
    /// The SDR rendition's sliders, on an HDR edit's SDR rendition.
    pub(super) sdr_rendition: Option<crate::develop::sdr_rendition::SdrRenditionTone>,
    /// Apply S4's profile tone curve with PV2012's hue-ratio-preserving operator
    /// (`CameraProfile::finish_rendered`), enabled for SDR renders of rendered files
    /// (`is_rendered() && hdr.is_none()`).
    pub(super) rendered_tone: bool,
    /// A converted negative's print rendition ([`crate::develop::negative::renders_as_print`]):
    /// the profile stage leaves out the profile's tone curve (without a profile, the
    /// default shoulder), and Auto tone's ramp its black. The scene tone stage's part
    /// is in [`Self::scene`].
    pub(super) print: bool,
    /// Highlight Priority (S3) or Color Priority (S4) post-crop vignette when active
    /// in the per-pixel pipeline for a spatial output frame: both signs in SDR, and
    /// darkening (`Amount < 0`, with `Highlights` protection) in HDR masters
    /// (`PostCropVignette::is_hdr_pipeline_active`). `None` for Paint Overlay, HDR
    /// lightening (which run in `hdr_spatial_finish`), or non-spatial renders such as
    /// `.cube` LUT baking.
    pub(super) vignette: Option<crate::develop::effects::PostCropVignette>,
    /// Scene-linear white ceiling for Highlight Priority: `2^(sensor_white + exposure)`
    /// when lightening (`Amount > 0`) and `2^(exposure + camera_exposure)` when protecting
    /// highlights (`Amount < 0`).
    pub(super) vignette_white: f32,
}
/// How an HDR render finishes after the scene tone stage: the profile's tables and
/// curve, and its look's, unclipped ([`crate::camera_profiles::CameraProfile::finish_hdr`]),
/// then Contrast ([`crate::develop::basic_tone::HdrContrast`]), the tone curves
/// ([`HdrCurves`]), the color mixer, Saturation and Vibrance ([`CurveSet::mixer`]),
/// color grading (`ColorGrade::apply_hdr`) and the black & white mix
/// ([`CurveSet::gray_grid`]) as SDR renders apply them, above white too
/// (docs/hdr.md#the-color-stage). The color stage's other controls are not
/// rendered: an HDR edit that uses them does not validate (`model::hdr::check_recipe`).
pub(super) struct HdrFinish {
    tone: crate::camera_profiles::hdr_tone::HdrTone,
    look: Option<crate::camera_profiles::hdr_look::LookTone>,
    /// Contrast at the photo's pivot, set once the pivot is measured.
    contrast: Option<crate::develop::basic_tone::HdrContrast>,
    /// `None` when every curve is the identity, so the master is the profile's.
    curves: Option<HdrCurves>,
}
/// The user's tone curves as they render in HDR (`color::hdr_curve`): Levels, the
/// parametric curve, the master point curve, then each channel's point curve, as in
/// SDR, and after it the look's channel curve.
struct HdrCurves {
    /// Black point, white point and midtone, when they are not the default.
    levels: Option<[f32; 3]>,
    parametric: Option<crate::develop::tone_lut::ToneLut>,
    master: Option<HdrPointCurve>,
    /// Red, green and blue's own curves, each when it is not the identity; when none
    /// is, `None`.
    channels: Option<[Option<HdrChannelCurve>; 3]>,
    /// Refine Saturation (0 to 1) on the master curve.
    refine: f32,
    /// The look's Red, Green and Blue curves (its `channels`, on
    /// [`crate::camera_profiles::CameraProfile::enhanced`]), after the user's, each
    /// with its HDR rule when it isn't the identity.
    look: Option<LookChannels>,
}
/// A look's channel curves in HDR: each curve's samples (sRGB-encoded, 0–1), and its
/// [`crate::camera_profiles::hdr_look::LookTone`] when it isn't the identity.
struct LookChannels {
    curves: Box<[CurveLut; 3]>,
    tones: [Option<crate::camera_profiles::hdr_look::LookTone>; 3],
}
impl LookChannels {
    fn new(r: &Recipe) -> Option<Self> {
        use crate::camera_profiles::hdr_look::LookTone;
        let curves = r.profile.as_ref()?.enhanced.as_ref()?.channels()?;
        Some(Self {
            tones: curves
                .each_ref()
                .map(|c| (!c.is_identity()).then(|| LookTone::of(c))),
            curves: Box::new(curves.clone()),
        })
    }
    /// Linear ProPhoto RGB (1 = graphics white, not negative) through the curves.
    fn apply(&self, p: [f32; 3]) -> [f32; 3] {
        use crate::camera_profiles::hdr_look::{decode, encode};
        std::array::from_fn(|c| match &self.tones[c] {
            Some(tone) => decode(tone.evaluate(&self.curves[c], encode(p[c]))),
            None => p[c],
        })
    }
}
impl HdrCurves {
    fn new(r: &Recipe) -> Option<Self> {
        let parametric = parametric_curve(r);
        let levels = [r.black_point, r.white_point, r.midtone];
        let levels = (levels != [0., 1., 1.]).then_some(levels);
        // A channel curve that renders as the identity (`hdr_curve::renders_identity`,
        // also one on the diagonal that ends left of white) leaves its channel alone.
        use crate::color::hdr_curve::renders_identity;
        let channels = (!r.effects.channels.iter().all(renders_identity)).then(|| {
            r.effects
                .channels
                .each_ref()
                .map(|c| (!renders_identity(c)).then(|| HdrChannelCurve::new(c)))
        });
        let master = (!renders_identity(&r.curve)).then(|| HdrPointCurve::new(&r.curve));
        let look = LookChannels::new(r);
        if levels.is_none()
            && parametric.is_none()
            && master.is_none()
            && channels.is_none()
            && look.is_none()
        {
            return None;
        }
        Some(Self {
            levels,
            parametric,
            master,
            channels,
            refine: r.curve_saturation,
            look,
        })
    }
    /// What the curves take in for linear ProPhoto RGB: it encoded, after Levels.
    fn input(&self, pro: [f32; 3]) -> [f32; 3] {
        let p = pro.map(crate::color::hdr_curve::encode);
        match self.levels {
            Some([black, white, midtone]) => {
                p.map(|e| crate::color::hdr_curve::levels(e, black, white, midtone))
            }
            None => p,
        }
    }
    /// Linear ProPhoto RGB (1 = graphics white, not negative) through the curves.
    fn apply(&self, pro: [f32; 3]) -> [f32; 3] {
        use crate::color::hdr_curve::{CEILING, decode, parametric};
        let p = self.input(pro);
        let p = match &self.parametric {
            Some(curve) => rgb_tone(p, |e| parametric(e, |x| curve.eval(x))),
            None => p,
        };
        let p = match &self.master {
            Some(curve) => {
                crate::color::hdr_curve::apply_master(p, |e| curve.evaluate(e), self.refine)
            }
            None => p,
        };
        // An identity channel curve leaves its channel as the master curve renders it.
        let channels = self.channels.as_ref();
        let p = std::array::from_fn(|c| {
            let e = match channels.and_then(|curves| curves[c].as_ref()) {
                Some(curve) => curve.evaluate(p[c]),
                None => p[c],
            };
            decode(e).min(CEILING)
        });
        match &self.look {
            Some(look) => look.apply(p),
            None => p,
        }
    }
}
/// Point Color on an HDR master's linear display RGB (1 = graphics white). Camera Raw
/// 18.7 applies its swatches to each channel taken into color grading's HDR domain
/// (`color_grade_curves::to_hdr_domain`, 16 times white at 1) and back, where they
/// clip at 1 as SDR's clip at white (docs/hdr.md#point-color). A pixel brighter than 16
/// is taken with its brightest channel at 16 and scaled back.
fn point_colors_hdr(p: &crate::develop::point_color::PointColors, rgb: [f32; 3]) -> [f32; 3] {
    use crate::develop::color_grade_curves::{HDR_TOP, from_hdr_domain, to_hdr_domain};
    let pro = mul(crate::camera_profiles::RGB_TO_PRO, rgb);
    let k = pro.into_iter().fold(HDR_TOP, f32::max) / HDR_TOP;
    let u = pro.map(|v| if v > 0. { to_hdr_domain(v / k) } else { v / k });
    let out = p.render_prophoto(u).color;
    let pro = out.map(|u| {
        if u > 0. {
            from_hdr_domain(u.min(1.)) * k
        } else {
            u * k
        }
    });
    mul(crate::camera_profiles::PRO_TO_RGB, pro)
}
/// What the HDR master of `r` renders a neutral of scene value `x` as (linear
/// ProPhoto entering the scene tone stage, after Exposure), as its luminance: the scene
/// tone stage's global curves, its toe and its Whites and Blacks, then the profile, its
/// look, Contrast, the tone curves and the color stage, without local adjustments (the
/// curves are the render's own, [`CurveSet::for_image`], so Shadows' black shift is
/// in them). That is the HDR response Highlight Priority's vignette exposes through
/// (docs/hdr.md#vignette-and-grain). `None` when `r` renders no master.
pub(crate) fn hdr_neutral_response(im: Source, r: &Recipe) -> Option<impl Fn(f32) -> f32> {
    let camera = camera_stage(&im.image.metadata, r);
    let lut = CurveSet::for_image(im, r, camera, false);
    lut.hdr.as_ref()?;
    Some(move |x: f32| {
        let scene = lut.scene.apply([x.max(0.); 3], [0.5, 0.5], 1., None);
        let hdr = lut.hdr.as_ref().expect("checked above");
        crate::develop::scene_tone::luminance(hdr.finish(scene, r, &lut, None, None))
    })
}
/// Aligns `local`'s negative Clarity blur map to the exact vignetting and gain-map space
/// of the render:
/// - unchanged vignetting and gain map: reuses `MapBase`'s cached `l255` directly;
/// - any residual radial vignetting or `GainMap` difference: re-weights the measurement
///   copy per channel in camera space before `apply_negative_crop`, `scene_color`, and
///   `exposure_stage`, so camera clipping, value-dependent `HueSatMap` tables, chromatic
///   gain maps, and nonlinear film inversions all preserve flat-field identity.
fn prepare_neg_clarity_for_image(
    im: Source,
    r: &Recipe,
    mr: &Recipe,
    lut: &CurveSet,
    camera: Camera,
    local: &mut crate::develop::local_tone::LocalToneMap,
) {
    let sdr = !r.hdr.is_active();
    let (mw, mh) = (local.width, local.height);
    if mw == 0 || mh == 0 {
        local.prepare_neg_clarity(&lut.scene.global, sdr);
        return;
    }
    let file_correction = !r.file_lens_correction_left_out(&im.metadata);
    let copy_lens = im
        .metadata
        .lens
        .as_ref()
        .filter(|l| file_correction || !l.default_on);
    let copy_radial = copy_lens
        .filter(|l| l.vignetting_measured)
        .and_then(|l| Some((l.vignetting.as_ref()?, l.centre)));
    let copy_grid = copy_lens.and_then(|l| l.gain_map.as_ref());
    let render_vf = VignetteField::new(im.image, r);
    let render_gf = GainField::new(im.image, r);
    let (iw, ih) = (im.width as f32, im.height as f32);
    let grid_differs = match (copy_grid, &render_gf) {
        (None, None) => false,
        (Some(cg), Some(gf)) => (gf.amount - 1.).abs() > 1e-6 || gf.grid.as_ref() != cg,
        _ => true,
    };
    let radial_differs = match (copy_radial, &render_vf) {
        (None, None) => false,
        (Some((ct, [cx, cy])), Some(vf)) => {
            (vf.amount - 1.).abs() > 1e-6
                || (vf.center[0] - cx * iw).abs() > 1e-5
                || (vf.center[1] - cy * ih).abs() > 1e-5
                || vf.table() != ct
        }
        _ => true,
    };
    if !radial_differs && !grid_differs {
        local.prepare_neg_clarity(&lut.scene.global, sdr);
        return;
    }
    let mut raw_copy = measured_copy(im, mr).into_owned();
    if raw_copy.width as usize != mw || raw_copy.height as usize != mh {
        local.prepare_neg_clarity(&lut.scene.global, sdr);
        return;
    }
    let half = iw.hypot(ih) * 0.5;
    let (fw, fh) = (mw as f32, mh as f32);
    raw_copy
        .pixels
        .par_iter_mut()
        .enumerate()
        .for_each(|(idx, p)| {
            let (ix, iy) = (idx % mw, idx / mw);
            let u = (ix as f32 + 0.5) / fw;
            let v = (iy as f32 + 0.5) / fh;
            let sx = u * iw - 0.5;
            let sy = v * ih - 0.5;
            let r_rad = if radial_differs {
                render_vf.as_ref().map_or(1., |vf| vf.gain(sx, sy))
            } else {
                1.
            };
            let c_rad = if radial_differs {
                copy_radial.map_or(1., |(t, [cx, cy])| {
                    t.eval(((u - cx) * iw).hypot((v - cy) * ih) / half)
                })
            } else {
                1.
            };
            let r_grid = if grid_differs {
                render_gf.as_ref().map_or([1.; 3], |gf| gf.gain(sx, sy))
            } else {
                [1.; 3]
            };
            let c_grid = if grid_differs {
                copy_grid.map_or([1.; 3], |cg| cg.gain(v, u))
            } else {
                [1.; 3]
            };
            for c in 0..3 {
                p[c] *= (r_rad * r_grid[c]) / (c_rad * c_grid[c]).max(1e-6);
            }
        });
    let cropped = apply_negative_crop(std::borrow::Cow::Owned(raw_copy), mr);
    let l255: Vec<f32> = cropped
        .image
        .pixels
        .par_iter()
        .map(|&p| {
            let pro = exposure_stage(scene_color(p, r, lut, camera, None), lut, None);
            crate::develop::clarity::l255(pro)
        })
        .collect();
    local.prepare_neg_clarity_from_l255(&lut.scene.global, &l255, sdr);
}

/// DNG RGBTone with `curve`: it maps the largest and smallest channel, and the middle
/// one keeps its relative position, as the SDR curves apply.
fn rgb_tone(p: [f32; 3], curve: impl Fn(f32) -> f32) -> [f32; 3] {
    let lo = p.into_iter().fold(f32::INFINITY, f32::min);
    let hi = p.into_iter().fold(0f32, f32::max);
    let (a, b) = (curve(lo), curve(hi));
    if hi - lo > 1e-8 {
        p.map(|v| a + (b - a) * (v - lo) / (hi - lo))
    } else {
        [b; 3]
    }
}
/// What the GPU port's HDR master reads of [`HdrFinish`] past the profile: Contrast's
/// table, output at its top and slope beyond; and, with tone curves, whether Levels
/// apply and where the master curve's extension starts, its value there and slope
/// beyond ([`crate::color::hdr_curve::HdrPointCurve::extension`]), and each channel
/// curve's that is not the identity, when any is not.
/// The GPU parameters for [`HdrCurves`]: whether Levels apply and, when the master point
/// curve is not the identity, its extension (`[start, value, slope]`).
pub(crate) struct HdrCurvesGpu {
    pub(crate) levels: bool,
    pub(crate) master: Option<[f32; 3]>,
}

/// A channel's curve in an HDR master: its extension, and whether it stays four stops above
/// white beyond that ([`HdrChannelCurve`]).
pub(crate) struct HdrChannelGpu {
    pub(crate) extension: [f32; 3],
    pub(crate) stays: bool,
}

pub(crate) struct HdrFinishGpu<'a> {
    pub(crate) contrast: Option<(&'a [f32], f32, f32)>,
    pub(crate) curves: Option<HdrCurvesGpu>,
    pub(crate) channels: Option<[Option<HdrChannelGpu>; 3]>,
    /// The look's channel curves, after the user's: their samples and HDR rules.
    pub(crate) look: Option<(
        &'a [CurveLut; 3],
        [Option<crate::camera_profiles::hdr_look::LookTone>; 3],
    )>,
}
impl HdrFinish {
    pub(super) fn gpu(&self) -> HdrFinishGpu<'_> {
        HdrFinishGpu {
            contrast: self.contrast.as_ref().map(|c| c.gpu()),
            curves: self.curves.as_ref().map(|c| HdrCurvesGpu {
                levels: c.levels.is_some(),
                master: c.master.as_ref().map(|m| m.extension()),
            }),
            channels: self
                .curves
                .as_ref()
                .and_then(|c| c.channels.as_ref())
                .map(|curves| {
                    curves.each_ref().map(|c| {
                        c.as_ref().map(|c| HdrChannelGpu {
                            extension: c.curve().extension(),
                            stays: c.stays(),
                        })
                    })
                }),
            look: self
                .curves
                .as_ref()
                .and_then(|c| c.look.as_ref())
                .map(|l| (l.curves.as_ref(), l.tones)),
        }
    }
}
impl HdrFinish {
    /// For a recipe with HDR on and a profile whose curve renders in HDR.
    pub(super) fn new(r: &Recipe) -> Option<Self> {
        if !r.hdr.is_active() {
            return None;
        }
        let profile = r.profile.as_ref()?;
        Some(Self {
            tone: profile.hdr_tone().ok()?,
            look: profile.hdr_look(),
            contrast: None,
            curves: HdrCurves::new(r),
        })
    }
    /// Linear ProPhoto RGB from the scene tone stage to the HDR master before its
    /// limit: linear ProPhoto RGB, 1 = graphics white, not negative.
    /// A mask's Contrast, Hue, Saturation, Blacks, Point Curves and Color Grading
    /// (`local`) apply where SDR's do.
    pub(super) fn finish(
        &self,
        scene: [f32; 3],
        r: &Recipe,
        lut: &CurveSet,
        local: Option<pixel::Local<'_>>,
        vignette_pos: Option<[f32; 2]>,
    ) -> [f32; 3] {
        let local_delta = local.map(|l| l.delta);
        let cp_vignette = lut
            .vignette
            .filter(|v| v.style == crate::model::effects::VignetteStyle::ColorPriority)
            .zip(vignette_pos);
        let apply_cp = |p: [f32; 3]| match cp_vignette {
            Some((v, [nx, ny])) => {
                let (q, mask) = v.radial(nx, ny);
                v.apply_linear(p, q, mask, 1.0)
            }
            None => p,
        };
        let local_hue = local.and_then(|l| l.hdr_hue).filter(|h| h[2] > 0.);
        let local_color = local_delta
            .filter(|d| local_hue.is_some() || local::uses(d, &[slot::HUE, slot::SATURATION]));
        let between_look_and_tone = |p: [f32; 3]| {
            let p = local_color.map_or(p, |d| {
                local::hue_saturation_hdr_with(d, local_hue.as_ref(), p)
            });
            apply_cp(p)
        };
        let rgb = match &r.profile {
            Some(profile) => profile.finish_hdr_with(
                scene,
                &self.tone,
                self.look.as_ref(),
                between_look_and_tone,
            ),
            None => mul(
                crate::camera_profiles::PRO_TO_RGB,
                between_look_and_tone(scene),
            ),
        };
        let pro = mul(crate::camera_profiles::RGB_TO_PRO, rgb);
        // Contrast follows the profile and its look, as in SDR's color stage, and the
        // curves follow Contrast, as SDR's `curve_input` applies them.
        let pro = match &self.contrast {
            Some(contrast) => contrast.apply(pro.map(|v| v.max(0.))),
            None => pro,
        }
        .map(|v| v.max(0.));
        // A mask's Contrast follows the global one, before the curves, as SDR's
        // `curve_input` applies it.
        let pro = match local_delta {
            Some(d) if local::uses(d, &local::TONE_SLOTS) => local::tone_hdr(d, pro, &lut.photo),
            _ => pro,
        };
        if lut.output == PixelOutput::CurveInput {
            let encode = crate::color::hdr_curve::encode;
            return (self.curves.as_ref()).map_or_else(|| pro.map(encode), |c| c.input(pro));
        }
        let pro = self.curves.as_ref().map_or(pro, |c| c.apply(pro));
        let local_blacks = local_delta.filter(|d| d[slot::BLACKS] != 0.);
        // The color mixer and the black & white mix follow Contrast and the tone
        // curves, as in SDR's color stage. A mask's Blacks runs right after a look's
        // RGB table (and B&W gray conversion) and before global Color Grading and
        // per-mask Point Curves / Color Grading, matching Camera Raw 19.0.1.
        let pro = if lut.mixer.is_none()
            && lut.point_colors.is_none()
            && lut.rgb_table.is_none()
            && lut.grade.is_none()
            && lut.gray_grid.is_none()
        {
            match local_blacks {
                Some(d) => local::blacks_hdr(d[slot::BLACKS], pro),
                None => pro,
            }
        } else {
            let rgb = mul(crate::camera_profiles::PRO_TO_RGB, pro);
            // Band Luminance fades by the scene's level, before the profile's curve.
            let rgb = lut
                .mixer
                .as_ref()
                .map_or(rgb, |m| m.apply_at(rgb, Some(scene)));
            // Point Color follows the mixer, as in SDR.
            let rgb = lut
                .point_colors
                .as_ref()
                .map_or(rgb, |p| point_colors_hdr(p, rgb));
            let toning = |rgb: [f32; 3]| {
                // A look's RGB table follows the mixer, as in SDR, on overrange-encoded
                // values.
                let rgb = lut.rgb_table.as_ref().map_or(rgb, |t| t.apply_hdr(rgb));
                // A mask's Blacks follows a look's RGB table (and B&W gray conversion)
                // and precedes global Color Grading, matching Camera Raw 19.0.1.
                let rgb = match local_blacks {
                    Some(d) => mul(
                        crate::camera_profiles::PRO_TO_RGB,
                        local::blacks_hdr(
                            d[slot::BLACKS],
                            mul(crate::camera_profiles::RGB_TO_PRO, rgb),
                        ),
                    ),
                    None => rgb,
                };
                // Color grading follows the color mixer, a look's RGB table and mask
                // Blacks, as in SDR.
                lut.grade.as_ref().map_or(rgb, |g| g.apply_hdr(rgb))
            };
            let rgb = match &lut.gray_grid {
                // Black & white: the gray first, then a look's table, mask Blacks and
                // global Color Grading tone it, as in SDR (#1187). The gray's luminance
                // is unclipped: SDR renders clip it at white.
                Some(g) => {
                    let lookup = crate::develop::color_mixer::Lookup::Hdr(None, None);
                    toning([crate::develop::black_white::gray_in(g, rgb, lookup); 3])
                }
                None => toning(rgb),
            };
            mul(crate::camera_profiles::RGB_TO_PRO, rgb).map(|v| v.max(0.))
        };
        // Per-mask Point Curves and Color Grading follow global grading (and B&W gray),
        // in mask-list order, in linear ProPhoto RGB. The limit applies once, after
        // sharpening and resizing (`render_hdr`).
        match local.and_then(|l| l.finish) {
            Some((weights, pixel)) => weights.apply_curves_and_grades_hdr(pixel, pro),
            None => pro,
        }
    }
    #[cfg(test)]
    pub(super) fn has_contrast(&self) -> bool {
        self.contrast.is_some()
    }
}
impl CurveSet {
    /// Curves plus the Shadows/Highlights map of this image (which also carries the
    /// measured Clarity); built also when `local_tone` (masks change Shadows or
    /// Highlights).
    pub(super) fn for_image(im: Source, r: &Recipe, camera: Camera, local_tone: bool) -> Self {
        Self::for_image_with(im, r, camera, local_tone, None)
    }
    /// As [`Self::for_image`], optionally accelerating the local Laplacian filter via
    /// `filter` (such as the GPU compute runner).
    pub(super) fn for_image_with(
        im: Source,
        r: &Recipe,
        camera: Camera,
        local_tone: bool,
        mut filter: Option<&mut crate::develop::local_tone::LaplacianFn<'_>>,
    ) -> Self {
        let (mut lut, measured) = Self::measured_inner(im, r, camera, false);
        let sliders =
            crate::develop::local_tone::Sliders::of(r, lut.measures.sensor_white + r.exposure);
        let mr = measure_recipe(im, r);
        let mut copy: Option<MeasuredCopy<'_>> = None;
        // A rendered file's map is fitted to its white pinned at 1; a converted scan's
        // white follows its highlights as a RAW's does ([`photo_measures`]), so its map
        // is a RAW's too.
        let map_rendered = lut.measures.rendered && im.image.metadata.hdr_source.is_none();
        // The base reads what the measures read, and Exposure.
        let base =
            crate::develop::local_tone::LocalToneMap::needed(sliders, local_tone).then(|| {
                let scene_pro = |color| exposure_stage(color, &lut, None);
                match &measured {
                    // The copy's camera color reads only what the measures read: kept
                    // with them, so an Exposure change only exposes it.
                    Some(m) => m.map_base(r.exposure, || {
                        let copy = copy.get_or_insert_with(|| MeasuredCopy::for_recipe(im, &mr));
                        let small = &copy.image;
                        let map_crop =
                            copy.combined_crop(crate::develop::local_tone::active_crop_rect(small));
                        let size = [small.width, small.height];
                        let colors = m.colors(|| {
                            small
                                .pixels
                                .par_iter()
                                .map(|p| scene_color(*p, r, &lut, camera, None))
                                .collect()
                        });
                        let (lum, l255): (Vec<f32>, Vec<f32>) = colors
                            .par_iter()
                            .map(|c| {
                                let pro = scene_pro(*c);
                                (
                                    crate::develop::scene_tone::luminance(pro),
                                    crate::develop::clarity::l255(pro),
                                )
                            })
                            .unzip();
                        crate::develop::local_tone::MapBase::new_with_l255(
                            lum,
                            l255,
                            size,
                            filter.as_deref_mut(),
                        )
                        .with_crop(map_crop)
                        .with_rendered(map_rendered)
                        .with_exposure(r.exposure)
                    }),
                    None => {
                        let copy = copy.get_or_insert_with(|| MeasuredCopy::for_recipe(im, &mr));
                        let small = &copy.image;
                        let map_crop =
                            copy.combined_crop(crate::develop::local_tone::active_crop_rect(small));
                        Arc::new(
                            crate::develop::local_tone::MapBase::of_with(
                                small,
                                |p| scene_pro(scene_color(p, r, &lut, camera, None)),
                                filter.as_deref_mut(),
                            )
                            .with_crop(map_crop)
                            .with_rendered(map_rendered)
                            .with_exposure(r.exposure),
                        )
                    }
                }
            });
        lut.local = base.as_ref().map(|base| {
            crate::develop::local_tone::LocalToneMap::from_base_with(
                base,
                [im.width, im.height],
                sliders,
                local_tone,
                filter,
            )
        });
        // The dark key moves only the default black, which a print hasn't.
        let shift_dark = (r.shadows != 0. || local_tone) && !lut.print;
        // A print's shoulder keys on the frame's highlights as found, as a photo's white
        // point keys on its sensor's white: Highlights then darkens or lifts them.
        let shift_white =
            r.highlights != 0. && !r.hdr.is_active() && !lut.measures.rendered && !lut.print;
        let mut adjusted = lut.measures;
        let mut mask_keys = None;
        if (shift_dark || shift_white)
            && let (Some(map), Some(base)) = (&lut.local, &base)
        {
            let has_crop_mask = im.measure_crop.is_some();
            let cache_key = crate::develop::local_tone::ShiftCacheKey {
                shadows: r.shadows.to_bits(),
                highlights: r.highlights.to_bits(),
                local_tone,
                shift_dark,
                shift_white,
                hdr: r.hdr.is_active(),
                has_crop_mask,
            };
            let res = base.shift_result(cache_key, || {
                let logs = base.logs();
                let (sw, sh) = base.size();
                // Prime `cell_base` once before parallel loops.
                let _ = base.cell_base();
                let mut dark_shift = 0f32;
                let mut mask_keys = None;
                if shift_dark {
                    // Camera Raw keys its default black on the photo's 0.1th percentile as
                    // Shadows leaves it, not as it finds it, so the per-channel black response
                    // follows the post-Shadows dark level for both positive and negative
                    // Shadows. Masks select this response locally; an unmasked pixel keeps
                    // the global key.
                    let needs_copy = im.measure_crop.is_some() || r.negative.is_some();
                    let (map_crop, mask_ref): (Option<[usize; 4]>, Option<&[bool]>) = if needs_copy
                    {
                        let copy = copy.get_or_insert_with(|| MeasuredCopy::for_recipe(im, &mr));
                        let mc = copy.combined_crop(crate::develop::local_tone::active_crop_rect(
                            &copy.image,
                        ));
                        (mc, copy.mask.as_deref())
                    } else {
                        (base.crop(), None)
                    };
                    let [ax0, ay0, ax1, ay1] = map_crop.unwrap_or([0, 0, sw, sh]);
                    let active_vec: Option<Vec<usize>> = mask_ref.map(|mask| {
                        (ay0..ay1)
                            .flat_map(|y| (ax0..ax1).map(move |x| y * sw + x).filter(|&i| mask[i]))
                            .collect()
                    });
                    let active_len = match &active_vec {
                        Some(v) => v.len(),
                        None => (ax1 - ax0) * (ay1 - ay0),
                    };
                    let q_pre = if active_len == 0 {
                        0.
                    } else {
                        let k = ((active_len - 1) as f32 * 0.001) as usize;
                        match &active_vec {
                            Some(active) => kth_smallest_par(active.len(), k, |j| logs[active[j]]),
                            None => base.q_pre(|| {
                                let cw = ax1 - ax0;
                                kth_smallest_par(active_len, k, |j| {
                                    let y = ay0 + j / cw;
                                    let x = ax0 + j % cw;
                                    logs[y * sw + x]
                                })
                            }),
                        }
                    };
                    let shift = |shadows: f32, highlights: f32| {
                        if shadows == 0. || active_len == 0 {
                            return 0.;
                        }
                        let k = ((active_len - 1) as f32 * 0.001) as usize;
                        let eval_sh = map.cell_sh_eval(shadows, highlights);
                        let eval_h = (highlights != 0.).then(|| map.cell_sh_eval(0., highlights));
                        let post_at = |i: usize| {
                            // Divide out the highlights-only gain so the shift vanishes
                            // continuously as shadows -> 0 while capturing both Shadows and
                            // any Shadows+Highlights pair interaction when shadows != 0.
                            let g = eval_sh(i) - eval_h.as_ref().map_or(0., |f| f(i));
                            logs[i] + g
                        };
                        let q_post = match &active_vec {
                            Some(active) => {
                                kth_smallest_par(active.len(), k, |j| post_at(active[j]))
                            }
                            None => {
                                let cw = ax1 - ax0;
                                kth_smallest_par(active_len, k, |j| {
                                    let y = ay0 + j / cw;
                                    let x = ax0 + j % cw;
                                    post_at(y * sw + x)
                                })
                            }
                        };
                        q_post - q_pre
                    };
                    dark_shift = shift(r.shadows, r.highlights);
                    // One row for each tenth of a mask's total Shadows, −100 to +100.
                    mask_keys = local_tone.then(|| {
                        std::array::from_fn(|i| {
                            lut.measures.dark_key(r.exposure)
                                + shift((i as f32 - 10.) / 10., r.highlights)
                        })
                    });
                }
                let post_max = if shift_white {
                    // Camera Raw keys `GlobalTone`'s white point W* (and white3 top) on the
                    // photo's 128 px maximum as global Highlights leaves it, not as it finds
                    // it. Masked Highlights leaves the global white point untouched.
                    let (camera, bounds): (Arc<Vec<[f32; 3]>>, Option<[usize; 4]>) =
                        if let Some(m) = &measured {
                            let need_bounds = im.measure_crop.is_some() || r.negative.is_some();
                            let bounds = if need_bounds {
                                copy.get_or_insert_with(|| MeasuredCopy::for_recipe(im, &mr))
                                    .bounds
                            } else {
                                None
                            };
                            let cam = m.as_shot(|| {
                                let copy =
                                    copy.get_or_insert_with(|| MeasuredCopy::for_recipe(im, &mr));
                                as_shot_camera(&copy.image, r)
                            });
                            (cam, bounds)
                        } else {
                            let copy =
                                copy.get_or_insert_with(|| MeasuredCopy::for_recipe(im, &mr));
                            (Arc::new(as_shot_camera(&copy.image, r)), copy.bounds)
                        };
                    let divide_base = r.shadows != 0.;
                    let eval_sh = map.cell_sh_eval(r.shadows, r.highlights);
                    let eval_s = divide_base.then(|| map.cell_sh_eval(r.shadows, 0.));
                    let [bx0, by0, bx1, by1] = bounds.unwrap_or([0, 0, sw, sh]);
                    let (cw, ch) = ((bx1 - bx0) as u32, (by1 - by0) as u32);
                    let edge = crate::develop::scene_tone::MAX_EDGE;
                    let scale = (edge as f32 / cw.max(ch) as f32).min(1.);
                    let (bw, bh) = (
                        ((cw as f32 * scale).round() as u32).max(1),
                        ((ch as f32 * scale).round() as u32).max(1),
                    );
                    let pm = (0..bh)
                        .into_par_iter()
                        .map(|by| {
                            let y0 = by * ch / bh;
                            let y1 = ((by + 1) * ch / bh).max(y0 + 1);
                            let mut row_max = f32::MIN_POSITIVE;
                            for bx in 0..bw {
                                let x0 = bx * cw / bw;
                                let x1 = ((bx + 1) * cw / bw).max(x0 + 1);
                                let mut sum = [0f32; 3];
                                for yy in y0..y1 {
                                    let row = (by0 + yy as usize) * sw + bx0;
                                    for xx in x0..x1 {
                                        let i = row + xx as usize;
                                        let dg = eval_sh(i) - eval_s.as_ref().map_or(0., |f| f(i));
                                        let g = dg.exp2();
                                        let c = camera[i];
                                        sum[0] += c[0] * g;
                                        sum[1] += c[1] * g;
                                        sum[2] += c[2] * g;
                                    }
                                }
                                let inv = 1. / ((x1 - x0) * (y1 - y0)) as f32;
                                row_max = row_max
                                    .max(sum[0] * inv)
                                    .max(sum[1] * inv)
                                    .max(sum[2] * inv);
                            }
                            row_max
                        })
                        .reduce(|| f32::MIN_POSITIVE, f32::max);
                    Some(pm.log2())
                } else {
                    None
                };
                crate::develop::local_tone::ShiftResult {
                    dark_shift,
                    mask_keys,
                    post_max,
                }
            });
            if shift_dark {
                adjusted.dark += res.dark_shift;
            }
            if let Some(pm) = res.post_max {
                adjusted.max = pm.min(adjusted.sensor_white);
            }
            mask_keys = res.mask_keys;
        }
        let haze = lut.scene.haze.take();
        lut.scene = crate::develop::scene_tone::SceneTone::new(r, &adjusted, haze);
        if let Some(keys) = mask_keys {
            lut.scene.global.set_shadow_black(r.shadows, &keys);
        }
        if let Some(mut local) = lut.local.take() {
            if local.needs_neg_clarity() {
                prepare_neg_clarity_for_image(im, r, &mr, &lut, camera, &mut local);
            }
            lut.local = Some(local);
        }
        if let Some(path) = crate::develop::rule_dump::path() {
            // Diagnostics, beside the rule's own (`local_tone_rule`): the white curve
            // the rule's gains go through, as raw f32 pairs of scene value and output
            // at sixteenth-stops from 2^-6 to 2^5. `scene-tone-rule.py` undoes it in
            // the second ensemble's targets, also above the photo's top.
            let bytes: Vec<u8> = (-96..=80)
                .flat_map(|k| {
                    let x = (k as f32 / 16.).exp2();
                    [x, lut.scene.global.white_curve(x)]
                })
                .flat_map(f32::to_le_bytes)
                .collect();
            let _ = std::fs::write(format!("{path}.white"), bytes);
            let measures: Vec<u8> = [
                lut.measures.sensor_white,
                lut.measures.max,
                lut.measures.dark,
                lut.measures.p99,
            ]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect();
            let _ = std::fs::write(format!("{path}.measures"), measures);
        }
        lut
    }
    /// Curves with the scene tone stage for this image's measures, and Contrast at
    /// its pivot when the recipe measures it.
    #[cfg(test)]
    pub(super) fn with_photo_measures(im: Source, r: &Recipe, camera: Camera) -> Self {
        Self::measured_inner(im, r, camera, true).0
    }
    /// Curves with the scene tone stage for this image's measures, and Contrast at
    /// its pivot when the recipe measures it, with the stage cache's entry for the
    /// measures when there is one. When `build_scene` is `false`, `lut.scene` holds
    /// only the dehazing model until [`Self::for_image`] builds
    /// [`crate::develop::scene_tone::SceneTone`] once with the final post-shift measures.
    fn measured_inner(
        im: Source,
        r: &Recipe,
        camera: Camera,
        build_scene: bool,
    ) -> (Self, Option<Arc<crate::develop::scene_tone::Measured>>) {
        let measures_pivot = measures_contrast_pivot(r);
        let mut lut = Self::new_inner(r, im.metadata.is_rendered(), !measures_pivot, false);
        let (measures, haze, measured) = cached_photo_measures(im, r, camera);
        let dehazing = haze.as_ref().map(|haze| {
            crate::develop::scene_tone::Dehazing::new(
                haze.clone(),
                [im.width, im.height],
                r.exposure,
            )
        });
        if build_scene {
            lut.measure(measures, dehazing, r);
        } else {
            lut.measures = measures;
            lut.scene = crate::develop::scene_tone::SceneTone::placeholder(dehazing);
        }
        if measures_pivot {
            lut.photo.contrast_pivot = if im.metadata.is_rendered() {
                // Rendered files keep their Lightroom-calibrated post-profile pivot,
                // which reads what the measures read, and Dehaze.
                let measure = || contrast_pivot(im, r, camera, &lut.measures, haze);
                match &measured {
                    Some(m) => m.pivot(r.effects.dehaze, measure),
                    None => measure(),
                }
            } else {
                lut.measures.contrast_pivot
            };
            lut.basic = basic_tone(r, &lut.photo);
            if let Some(hdr) = &mut lut.hdr {
                hdr.contrast = crate::develop::basic_tone::HdrContrast::new(r.contrast, &lut.photo);
            }
        }
        (lut, measured)
    }
    /// The scene tone stage for a photo's measures, and its haze as this render removes
    /// it.
    pub(super) fn measure(
        &mut self,
        measures: crate::develop::scene_tone::PhotoMeasures,
        haze: Option<crate::develop::scene_tone::Dehazing>,
        r: &Recipe,
    ) {
        self.measures = measures;
        self.scene = crate::develop::scene_tone::SceneTone::new(r, &measures, haze);
    }
    /// Scene-linear white ceiling for Highlight Priority: lightening (`Amount > 0`) blends
    /// toward sensor clip `2^(sensor_white + exposure)`, while darkening's Highlights
    /// protection keys on `2^(exposure + camera_exposure)` (nominal diffuse white). On a
    /// converted negative print (`print`), paper white is pinned at `1.0`.
    pub(super) fn vignette_white_for(r: &Recipe, sensor_white: f32, print: bool) -> f32 {
        if print {
            return 1.0;
        }
        let ev = if r.effects.vignette > 0. {
            sensor_white + r.exposure
        } else {
            r.exposure + r.camera_exposure
        };
        ev.exp2().max(1e-4)
    }
    /// Enables Highlight Priority (S3) or Color Priority (S4) post-crop vignette for
    /// `frame`: both signs in SDR, and darkening in HDR (HDR lightening and Paint
    /// Overlay run in `hdr_spatial_finish`).
    pub(super) fn set_vignette(
        &mut self,
        r: &Recipe,
        frame: crate::develop::effects::VignetteFrame,
    ) {
        self.vignette_white = Self::vignette_white_for(r, self.measures.sensor_white, self.print);
        let active = if self.hdr.is_some() {
            crate::develop::effects::PostCropVignette::is_hdr_pipeline_active(&r.effects)
        } else {
            crate::develop::effects::PostCropVignette::is_pipeline_active(&r.effects)
        };
        self.vignette = active
            .then(|| crate::develop::effects::PostCropVignette::new(&r.effects, frame.full))
            .flatten();
    }
    #[cfg(test)]
    pub(super) fn new(r: &Recipe) -> Self {
        Self::new_for(r, false)
    }
    /// Lightweight `CurveSet` carrying only `exposure_gain` and `calibration`, for
    /// `photo_measures` and `as_shot_stage` which only evaluate `scene_color` and
    /// `exposure_stage`.
    fn scene_only(r: &Recipe) -> Self {
        let photo = crate::develop::basic_tone::PhotoTone {
            contrast_pivot: crate::develop::basic_tone::TYPICAL_PIVOT,
        };
        Self {
            output: PixelOutput::Display,
            space: crate::color::OutputSpace::Srgb,
            exposure_gain: 2f32.powf(r.exposure + r.camera_exposure),
            basic: None,
            local: None,
            photo,
            mixer: None,
            raw_saturation: 0.,
            raw_vibrance: None,
            raw_hsl: None,
            gray_grid: None,
            point_colors: None,
            grade: None,
            rgb_table: None,
            color_adjustments: false,
            calibration: crate::develop::calibration::Calibration::new(
                r.effects.calibration,
                r.effects.shadow_tint,
            ),
            parametric: None,
            master: None,
            channels: [None, None, None],
            measures: Default::default(),
            scene: crate::develop::scene_tone::SceneTone::placeholder(None),
            hdr: None,
            sdr_rendition: None,
            rendered_tone: false,
            print: false,
            vignette: None,
            vignette_white: 2f32.powf(r.exposure + r.camera_exposure).max(1e-4),
        }
    }
    pub(super) fn new_for(r: &Recipe, is_rendered: bool) -> Self {
        Self::new_inner(r, is_rendered, true, true)
    }
    /// Builds a [`CurveSet`] for baking a point-wise sRGB 3D `.cube` LUT over a
    /// rendered pseudo-scene. Uses canonical rendered
    /// [`crate::develop::scene_tone::PhotoMeasures`] (matching
    /// [`crate::develop::rendered::scene_from_rendered`] as the exact identity at
    /// default settings) and, when Shadows or Highlights are non-zero, derives their
    /// curves from a smooth canonical rendered ramp without spatial Clarity or Dehaze.
    pub(crate) fn for_pointwise_lut(r: &Recipe, camera: Camera) -> Self {
        let mut lut = Self::new_inner(r, true, true, false);
        let measures = crate::develop::scene_tone::PhotoMeasures {
            rendered: true,
            ..Default::default()
        };
        lut.measure(measures, None, r);
        if r.shadows != 0. || r.highlights != 0. {
            const REF_W: u32 = 64;
            const REF_H: u32 = 64;
            let mut lum = Vec::with_capacity((REF_W * REF_H) as usize);
            for y in 0..REF_H {
                let dy = (y as f32 / (REF_H - 1) as f32 - 0.5) * 0.02;
                for x in 0..REF_W {
                    let v = ((x as f32 + 0.5) / REF_W as f32 + dy).clamp(0., 1.);
                    let lin = crate::color::srgb_decode(v);
                    let pro = mul(crate::camera_profiles::RGB_TO_PRO, [lin; 3]);
                    let scene_in = crate::develop::rendered::scene_from_rendered(pro);
                    let color = scene_color(scene_in, r, &lut, camera, None);
                    let exposed = exposure_stage(color, &lut, None);
                    lum.push(crate::develop::scene_tone::luminance(exposed));
                }
            }
            let base = Arc::new(
                crate::develop::local_tone::MapBase::new_with(lum, [REF_W, REF_H], None)
                    .with_rendered(true)
                    .with_exposure(r.exposure),
            );
            let sliders = crate::develop::local_tone::Sliders {
                shadows: r.shadows,
                highlights: r.highlights,
                clarity: 0.,
                mask_neg_clarity: false,
                mask_pos_clarity: false,
                hdr: false,
                sensor_white: measures.sensor_white + r.exposure,
            };
            lut.local = Some(crate::develop::local_tone::LocalToneMap::from_base_with(
                &base,
                [REF_W, REF_H],
                sliders,
                false,
                None,
            ));
        }
        lut
    }
    fn new_inner(r: &Recipe, is_rendered: bool, build_basic: bool, build_scene: bool) -> Self {
        let photo = crate::develop::basic_tone::PhotoTone {
            contrast_pivot: crate::develop::basic_tone::TYPICAL_PIVOT,
        };
        let hdr = HdrFinish::new(r);
        let raw_sdr = !is_rendered && !r.hdr.is_active();
        let rendered_tone = is_rendered && hdr.is_none();
        Self {
            output: PixelOutput::Display,
            space: crate::color::OutputSpace::Srgb,
            exposure_gain: 2f32.powf(r.exposure + r.camera_exposure),
            basic: if build_basic {
                basic_tone(r, &photo)
            } else {
                None
            },
            local: None,
            photo,
            mixer: crate::develop::color_mixer::ColorMixer::for_source(r, is_rendered),
            raw_saturation: if raw_sdr { r.saturation } else { 0. },
            raw_vibrance: raw_sdr
                .then(|| crate::develop::color_mixer::RawVibrance::new(r.vibrance))
                .flatten(),
            raw_hsl: raw_sdr
                .then(|| crate::develop::color_mixer::RawHsl::new(r.hsl))
                .flatten(),
            gray_grid: r
                .effects
                .monochrome
                .then(|| crate::develop::black_white::gray_grid(r.effects.gray_mix)),
            // Camera Raw leaves Point Color out of black & white renders.
            point_colors: (!r.effects.monochrome)
                .then(|| crate::develop::point_color::PointColors::new(&r.point_colors))
                .flatten(),
            grade: crate::develop::color_grade::ColorGrade::new(r),
            rgb_table: r
                .profile
                .as_ref()
                .and_then(|p| p.enhanced.as_ref()?.rgb().cloned()),
            // Only Defringe and Monochrome run in Oklab (`adjust_color`); Vibrance,
            // Saturation and HSL are applied in the measured color mixer before Oklab.
            color_adjustments: r.effects.defringe != [0.; 2] || r.effects.monochrome,
            calibration: crate::develop::calibration::Calibration::new(
                r.effects.calibration,
                r.effects.shadow_tint,
            ),
            parametric: parametric_curve(r),
            master: (!r.curve.is_identity()).then(|| match hdr {
                Some(_) => HdrPointCurve::new(&r.curve).into_samples(),
                None => CurveLut::new(&r.curve),
            }),
            channels: channel_curves(r, hdr.is_none()),
            measures: Default::default(),
            scene: if build_scene {
                crate::develop::scene_tone::SceneTone::new(r, &Default::default(), None)
            } else {
                crate::develop::scene_tone::SceneTone::placeholder(None)
            },
            hdr,
            // Only an HDR edit's SDR rendition keeps them (`Recipe::resolved`).
            sdr_rendition: (!r.hdr.enabled)
                .then(|| crate::develop::sdr_rendition::SdrRenditionTone::new(&r.hdr.sdr))
                .flatten(),
            rendered_tone,
            print: crate::develop::negative::renders_as_print(r),
            vignette: None,
            vignette_white: Self::vignette_white_for(
                r,
                0.,
                crate::develop::negative::renders_as_print(r),
            ),
        }
    }
}
/// Each channel's curve: the user's, then, in SDR (`sdr`), the look's (its
/// `channels`, on [`crate::camera_profiles::CameraProfile::enhanced`]), which Camera
/// Raw 18.7 applies after the user's, as one table on sRGB-encoded ProPhoto RGB. An
/// HDR master keeps the user's alone, which its curves extend above white, and applies
/// the look's after them by their own rule ([`LookChannels`]).
fn channel_curves(r: &Recipe, sdr: bool) -> [Option<CurveLut>; 3] {
    let look = r
        .profile
        .as_ref()
        .and_then(|p| p.enhanced.as_ref()?.channels())
        .filter(|_| sdr);
    std::array::from_fn(|c| {
        let user_id = r.effects.channels[c].is_identity();
        match look {
            Some(look) => {
                if user_id && look[c].is_identity() {
                    None
                } else {
                    let user = CurveLut::new(&r.effects.channels[c]);
                    Some(CurveLut::from_fn(|i| {
                        look[c].evaluate_as_look(user.values()[i])
                    }))
                }
            }
            None if user_id => None,
            None if sdr => Some(CurveLut::new(&r.effects.channels[c])),
            None => Some(HdrPointCurve::new(&r.effects.channels[c]).into_samples()),
        }
    })
}
/// The curve after the profile: Contrast. Whites, Blacks and Dehaze are the scene tone
/// stage's.
fn basic_tone(
    r: &Recipe,
    photo: &crate::develop::basic_tone::PhotoTone,
) -> Option<crate::develop::tone_lut::ToneLut> {
    crate::develop::basic_tone::contrast_curve(r.contrast, photo)
}
/// `photo_measures`, and `photo_haze` when the recipe removes haze
/// (`scene_tone::needs_haze`), through the stage cache when the source has its
/// measurement copy and the cache: kept per copy, matrix and the recipe fields they
/// read, so Exposure, tone and Dehaze edits reuse them. With the cache, also its entry,
/// which keeps what else is measured on the same scene values.
fn cached_photo_measures(
    im: Source,
    r: &Recipe,
    camera: Camera,
) -> (
    crate::develop::scene_tone::PhotoMeasures,
    Option<Arc<crate::develop::scene_tone::Haze>>,
    Option<Arc<crate::develop::scene_tone::Measured>>,
) {
    let needs_haze = crate::develop::scene_tone::needs_haze(r);
    let (Some(copy), Some(cache)) = (im.measured, im.measures) else {
        let pm = photo_measures(im, r, camera);
        return (
            pm,
            needs_haze.then(|| Arc::new(photo_haze(im, r, camera, pm.sensor_white.exp2()))),
            None,
        );
    };
    let mr = measure_recipe(im, r);
    let key = crate::develop::stage_cache::MeasuresKey::new(
        copy,
        im.unretouched,
        im.signed_measured,
        &mr,
        camera,
    );
    // Not locked while measuring, whose parallel work may run other renders' tasks.
    let cache = || {
        cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    let (cached, reused_as_shot) = {
        let mut guard = cache();
        let hit = guard.get(&key);
        let reused = if hit.is_none()
            && r.profile
                .as_ref()
                .and_then(|p| p.as_shot_white_balance(&copy.metadata))
                .is_some()
        {
            guard
                .find_value(|k| k.as_shot_same(&key))
                .and_then(|m| m.as_shot_measures.clone())
        } else {
            None
        };
        (hit, reused)
    };
    let measured = match cached {
        Some(measured) => measured,
        None => {
            let (pm, as_shot_measures) = photo_measures_with(im, r, camera, reused_as_shot);
            let measured = Arc::new(crate::develop::scene_tone::Measured::new(
                pm,
                as_shot_measures,
            ));
            cache().insert(
                key,
                measured.clone(),
                std::mem::size_of::<crate::develop::scene_tone::Measured>(),
            );
            measured
        }
    };
    let haze = needs_haze.then(|| {
        if let Some(haze) = measured.haze.get() {
            return haze.clone();
        }
        // Not initialised in place either: a render that waited on it could be the
        // task this measure's parallel work runs. Renders measuring it at the same time
        // compute the same haze; the first one stored is kept.
        let haze = Arc::new(photo_haze(
            im,
            r,
            camera,
            measured.measures.sensor_white.exp2(),
        ));
        measured.haze.get_or_init(|| haze).clone()
    });
    (measured.measures, haze, Some(measured))
}
/// What the scene tone stage measures of the photo: its reduced copy at the stage's
/// input, with the user's Exposure at 0. Reads only the copy (and its metadata), `matrix`
/// and the recipe fields `stage_cache::MeasuresKey` holds.
pub(super) fn photo_measures(
    im: Source,
    r: &Recipe,
    camera: Camera,
) -> crate::develop::scene_tone::PhotoMeasures {
    photo_measures_with(im, r, camera, None).0
}
fn photo_measures_with(
    im: Source,
    r: &Recipe,
    camera: Camera,
    reused_as_shot: Option<Arc<crate::develop::scene_tone::AsShotMeasures>>,
) -> (
    crate::develop::scene_tone::PhotoMeasures,
    Option<Arc<crate::develop::scene_tone::AsShotMeasures>>,
) {
    let mr = measure_recipe(im, r);
    let copy = MeasuredCopy::for_recipe(im, &mr);
    let small = &copy.image;
    let base = Recipe {
        exposure: 0.,
        ..r.clone()
    };
    let lut = CurveSet::scene_only(&base);
    let edge = crate::develop::scene_tone::MAX_EDGE;
    let sensor_crop =
        crate::develop::local_tone::active_crop_rect(small).filter(|&[x0, y0, x1, y1]| {
            // Tiny sub-percent sensor margins are already clamped at raw resolution by
            // `crop_clamped_preview`; only slice `small` when a substantial optical-black
            // border (>2% of pixels, e.g. Sony A7R VI) would bias quantiles like `p99`.
            (x1 - x0) * (y1 - y0) < small.pixels.len() * 98 / 100
        });
    let crop = copy.combined_crop(sensor_crop);
    let [cx0, cy0, cx1, cy1] = crop.unwrap_or([0, 0, small.width as usize, small.height as usize]);
    let (cw, ch) = (cx1 - cx0, cy1 - cy0);
    let sw = small.width as usize;
    let lum_of = |p: [f32; 3]| {
        crate::develop::scene_tone::luminance(exposure_stage(
            scene_color(p, &base, &lut, camera, None),
            &lut,
            None,
        ))
    };
    let grid_lum: Vec<f32> = (0..cw * ch)
        .into_par_iter()
        .map(|i| {
            let y = cy0 + i / cw;
            let x = cx0 + i % cw;
            lum_of(small.pixels[y * sw + x])
        })
        .collect();
    let active_lum: Option<Vec<f32>> = copy
        .mask
        .as_deref()
        .map(|mask| {
            let mut out = Vec::with_capacity(cw * ch);
            for y in cy0..cy1 {
                let row = y * sw;
                let grow = (y - cy0) * cw;
                for x in cx0..cx1 {
                    if mask[row + x] {
                        out.push(grid_lum[grow + (x - cx0)]);
                    }
                }
            }
            out
        })
        .filter(|v| !v.is_empty());
    // The copy without retouching, when it differs, for the darkest level so a local
    // repair (red eye, spot removal) does not move the whole photo's black.
    let unretouched_lum: Option<Vec<f32>> = match (im.measured, im.unretouched) {
        (Some(mcopy), Some(plain)) if !Arc::ptr_eq(mcopy, plain) => {
            let pw = plain.width as usize;
            let out: Vec<f32> = match copy.mask.as_deref() {
                Some(mask) => (cy0..cy1)
                    .into_par_iter()
                    .flat_map_iter(|y| {
                        let row = y * pw;
                        let mrow = y * sw;
                        (cx0..cx1)
                            .filter(move |&x| mask[mrow + x])
                            .map(move |x| lum_of(plain.pixels[row + x]))
                    })
                    .collect(),
                None => (0..cw * ch)
                    .into_par_iter()
                    .map(|i| {
                        let y = cy0 + i / cw;
                        let x = cx0 + i % cw;
                        lum_of(plain.pixels[y * pw + x])
                    })
                    .collect(),
            };
            (!out.is_empty()).then_some(out)
        }
        _ => None,
    };
    // The white point, photo maximum, and flat-cell mask are measured at the as-shot
    // white balance, so a Temp/Tint change reuses them when the profile supplies one.
    let as_shot_measures = match reused_as_shot {
        Some(reused) => reused,
        None => {
            let metadata = &small.metadata;
            let (as_shot, shot_camera, base_lut) = as_shot_stage(metadata, r);
            let camera_as_shot: Vec<[f32; 3]> = small
                .pixels
                .par_iter()
                .map(|p| {
                    exposure_stage(
                        scene_color(*p, &as_shot, &base_lut, shot_camera, None),
                        &base_lut,
                        None,
                    )
                })
                .collect();
            let max = copy
                .box_reduce_active(&camera_as_shot, edge)
                .into_iter()
                .flatten()
                .fold(f32::MIN_POSITIVE, f32::max);
            let (white, white_camera) = match shot_camera.negative {
                Some(_) => (
                    crate::develop::negative::WHITE,
                    Camera {
                        negative: None,
                        ..shot_camera
                    },
                ),
                None => (
                    (0..3)
                        .map(|c| metadata.wb[c].max(1e-3))
                        .fold(0f32, f32::max),
                    shot_camera,
                ),
            };
            let white = crate::develop::scene_tone::luminance(exposure_stage(
                scene_color([white; 3], &as_shot, &base_lut, white_camera, None),
                &base_lut,
                None,
            ));
            let white = match shot_camera.negative {
                Some(_) => white.max(max),
                None => white,
            };
            let rendered = metadata.is_rendered() && shot_camera.negative.is_none();
            let (flat, bw, bh) = if !grid_lum.is_empty() && !rendered && white > 1e-6 {
                let as_shot_lum: Vec<f32> = match crop {
                    Some([x0, y0, x1, y1]) => (y0..y1)
                        .into_par_iter()
                        .flat_map_iter(|y| {
                            camera_as_shot[y * sw + x0..y * sw + x1]
                                .iter()
                                .map(|p| crate::develop::scene_tone::luminance(*p))
                        })
                        .collect(),
                    None => camera_as_shot
                        .par_iter()
                        .map(|p| crate::develop::scene_tone::luminance(*p))
                        .collect(),
                };
                let scale = (edge as f32 / cw.max(ch) as f32).min(1.);
                let (bw, bh) = (
                    ((cw as f32 * scale).round() as usize).max(1),
                    ((ch as f32 * scale).round() as usize).max(1),
                );
                let med_a = (cw.max(ch) > edge as usize && cw >= 3 && ch >= 3)
                    .then(|| median_3x3(&as_shot_lum, cw, ch));
                let src_a = med_a.as_deref().unwrap_or(&as_shot_lum);
                let mut flat = Vec::with_capacity(bw * bh);
                for by in 0..bh {
                    let y0 = by * ch / bh;
                    let y1 = ((by + 1) * ch / bh).max(y0 + 1);
                    for bx in 0..bw {
                        let x0 = bx * cw / bw;
                        let x1 = ((bx + 1) * cw / bw).max(x0 + 1);
                        let count = (x1 - x0) * (y1 - y0);
                        let is_flat = if count > 1 {
                            let mut sum_a = 0f32;
                            let mut lo_a = f32::INFINITY;
                            let mut hi_a = f32::NEG_INFINITY;
                            for yy in y0..y1 {
                                let row = yy * cw;
                                for xx in x0..x1 {
                                    let av = src_a[row + xx];
                                    sum_a += av;
                                    lo_a = lo_a.min(av);
                                    hi_a = hi_a.max(av);
                                }
                            }
                            let mean_a = sum_a / count as f32;
                            hi_a - lo_a <= 1e-4 * mean_a.max(1e-6)
                        } else {
                            let idx = y0 * cw + x0;
                            let av = src_a[idx];
                            let mut diff = 0f32;
                            if y0 > 0 {
                                diff = diff.max((av - src_a[idx - cw]).abs());
                            }
                            if y0 + 1 < ch {
                                diff = diff.max((av - src_a[idx + cw]).abs());
                            }
                            if x0 > 0 {
                                diff = diff.max((av - src_a[idx - 1]).abs());
                            }
                            if x0 + 1 < cw {
                                diff = diff.max((av - src_a[idx + 1]).abs());
                            }
                            diff <= 1e-4 * av.max(1e-6)
                        };
                        flat.push(is_flat);
                    }
                }
                (flat, bw, bh)
            } else {
                (Vec::new(), 0, 0)
            };
            Arc::new(crate::develop::scene_tone::AsShotMeasures {
                max,
                white,
                rendered,
                flat,
                bw,
                bh,
                camera: Arc::new(camera_as_shot),
            })
        }
    };
    let (max, white, rendered) = (
        as_shot_measures.max,
        as_shot_measures.white,
        as_shot_measures.rendered,
    );
    // For SDR positive Whites (`whites_p99` and `whites_p01`), remove single-pixel
    // point sources via a 3×3 median on the reduced copy, box-reduce to `MAX_EDGE`
    // (128 px), and exclude flat cells (tested at as-shot white balance).
    let (whites_p99, hdr_whites_p99, hdr_whites_p01, whites_p01) =
        if !grid_lum.is_empty() && !rendered && white > 1e-6 {
            let (bw, bh) = (as_shot_measures.bw, as_shot_measures.bh);
            let med_s = (cw.max(ch) > edge as usize && cw >= 3 && ch >= 3)
                .then(|| median_3x3(&grid_lum, cw, ch));
            let src_s = med_s.as_deref().unwrap_or(&grid_lum);
            let total_cells = bw * bh;
            let mut all_cells = Vec::with_capacity(total_cells);
            let mut kept = Vec::with_capacity(total_cells);
            for by in 0..bh {
                let y0 = by * ch / bh;
                let y1 = ((by + 1) * ch / bh).max(y0 + 1);
                for bx in 0..bw {
                    let x0 = bx * cw / bw;
                    let x1 = ((bx + 1) * cw / bw).max(x0 + 1);
                    let count = (x1 - x0) * (y1 - y0);
                    let mut sum_s = 0f32;
                    for yy in y0..y1 {
                        let row = yy * cw;
                        for xx in x0..x1 {
                            sum_s += src_s[row + xx];
                        }
                    }
                    let mean_s = sum_s / count as f32;
                    all_cells.push(mean_s);
                    if !as_shot_measures.flat[by * bw + bx] {
                        kept.push(mean_s);
                    }
                }
            }
            let kth = |vals: &mut Vec<f32>, pct: usize| {
                let k = (vals.len() - 1) * pct / 100;
                *vals.select_nth_unstable_by(k, f32::total_cmp).1
            };
            let wp99 = if kept.len() >= 100 && kept.len() * 50 >= total_cells {
                kth(&mut kept, 99)
            } else {
                kth(&mut all_cells, 99)
            };
            let k01 = (all_cells.len() - 1) / 100;
            let wp01 = *all_cells.select_nth_unstable_by(k01, f32::total_cmp).1;
            let (hwp99, hwp01) = hdr_whites_quantiles(
                small,
                r,
                &grid_lum,
                src_s,
                [cx0, cy0, cw, ch],
                edge as usize,
            );
            (Some(wp99), Some(hwp99), Some(hwp01), Some(wp01))
        } else {
            (None, None, None, None)
        };
    let lum: &[f32] = active_lum.as_deref().unwrap_or(&grid_lum);
    let min = lum.par_iter().copied().reduce(|| f32::INFINITY, f32::min);
    let p99 = if lum.is_empty() {
        1.
    } else {
        let k = (lum.len() - 1) * 99 / 100;
        kth_largest_par(lum.len(), lum.len() - 1 - k, |i| lum[i])
    };
    let whites_p99 = whites_p99.unwrap_or(p99);
    let hdr_whites_p99 = hdr_whites_p99.unwrap_or(p99);
    let whites_p01 = whites_p01.unwrap_or(min);
    let hdr_whites_p01 = hdr_whites_p01.unwrap_or(whites_p01);
    let dark_slice = unretouched_lum.as_deref().unwrap_or(lum);
    let dark = if dark_slice.is_empty() {
        min
    } else {
        let k_dark = (dark_slice.len() - 1) / 1000;
        kth_smallest_par(dark_slice.len(), k_dark, |i| dark_slice[i])
    };
    let contrast_pivot = if rendered {
        crate::develop::basic_tone::TYPICAL_PIVOT
    } else {
        // Camera Raw 18.7 measures a raw photo's Contrast pivot on the linear ProPhoto
        // scene input (at Exposure 0, before the scene tone stage, profile curve and
        // Dehaze) box-reduced to `MAX_EDGE` (128 px) without `clip_at_black` so zero-mean
        // high-ISO shadow read noise averages cleanly instead of rectifying upward.
        let signed_raw = match im.signed_measured {
            Some(copy) => std::borrow::Cow::Borrowed(copy.as_ref()),
            None => std::borrow::Cow::Owned(super::signed_measurement_source(
                Source::new(im.untextured.unwrap_or(im.image)),
                edge,
                !r.file_lens_correction_left_out(&im.metadata),
            )),
        };
        let signed_copy = apply_negative_crop(signed_raw, &mr);
        let signed_img = &signed_copy.image;
        let signed_sensor_crop = crate::develop::local_tone::active_crop_rect(signed_img)
            .filter(|&[x0, y0, x1, y1]| (x1 - x0) * (y1 - y0) < signed_img.pixels.len() * 98 / 100);
        let signed_crop = signed_copy.combined_crop(signed_sensor_crop);
        let [sx0, sy0, sx1, sy1] =
            signed_crop.unwrap_or([0, 0, signed_img.width as usize, signed_img.height as usize]);
        let sw = signed_img.width as usize;
        let mut lums = Vec::with_capacity((sx1 - sx0) * (sy1 - sy0));
        for y in sy0..sy1 {
            let row = y * sw;
            for x in sx0..sx1 {
                let pro = exposure_stage(
                    scene_color(signed_img.pixels[row + x], &base, &lut, camera, None),
                    &lut,
                    None,
                );
                lums.push(crate::develop::basic_tone::scene_luminance(pro));
            }
        }
        crate::develop::basic_tone::scene_pivot(&lums)
    };
    let pm = crate::develop::scene_tone::PhotoMeasures {
        sensor_white: if rendered { 0. } else { white.max(1e-6).log2() },
        // Highlights rebuilt above the sensor's clip do not raise it.
        max: if rendered { 0. } else { max.min(white).log2() },
        min: min.max(2f32.powi(-20)).log2(),
        dark: dark.max(2f32.powi(-20)).log2(),
        p99: crate::develop::local_tone::level(p99),
        whites_p99: crate::develop::local_tone::level(whites_p99),
        hdr_whites_p99: crate::develop::local_tone::level(hdr_whites_p99),
        hdr_whites_p01: crate::develop::local_tone::level(hdr_whites_p01),
        whites_p01: crate::develop::local_tone::level(whites_p01),
        rendered,
        contrast_pivot,
    };
    // Ordinary rendered files never reuse `as_shot_measures` (no as-shot WB profile
    // reuse or RAW flat-cell pass), so release the `camera_as_shot` buffer here.
    (pm, (!rendered).then_some(as_shot_measures))
}

/// Computes `(hdr_whites_p99, hdr_whites_p01)` for Camera Raw's HDR positive Whites
/// anchor: applies built-in lens vignetting and distortion crop when active (so cameras
/// whose built-in vignetting is not baked into `measurement_source` still anchor their
/// corner highlights as Camera Raw does), removes single-pixel specks via a 3×3 median,
/// takes `hdr_whites_p99` on the box-reduced `edge` (128 px) grid excluding flat /
/// dark-noise cells (`range <= (1e-4 * mean).max(1e-4)`), and takes `hdr_whites_p01` on
/// the pre-median measurement grid before the 128 px reduction so fine dark shadows in
/// narrow-DR photos are not averaged upward.
fn hdr_whites_quantiles(
    small: &CameraImage,
    r: &Recipe,
    grid_lum: &[f32],
    med_lum: &[f32],
    [cx0, cy0, cw, ch]: [usize; 4],
    edge: usize,
) -> (f32, f32) {
    let lens = r
        .file_lens_correction(&small.metadata)
        .filter(|_| !r.file_lens_correction_left_out(&small.metadata));
    let vig = lens
        .filter(|l| !l.vignetting_measured)
        .and_then(|l| Some((l.vignetting.as_ref()?, l.centre)));
    let lens_map = lens
        .filter(|l| l.distortion.is_some() && small.width > 1 && small.height > 1)
        .and_then(|_| crate::develop::image_space::LensMap::builtin_default(small));

    let adjusted: Option<Vec<f32>> = if vig.is_some() || lens_map.is_some() {
        let (sw, sh) = (small.width as f32, small.height as f32);
        let half = sw.hypot(sh) * 0.5;
        let vig_gain = |sx: f32, sy: f32| match vig {
            Some((table, [vx, vy])) => {
                let dx = sx + 0.5 - vx * sw;
                let dy = sy + 0.5 - vy * sh;
                table.eval(dx.hypot(dy) / half)
            }
            None => 1.,
        };
        let sample_grid = |sx: f32, sy: f32| {
            let fx = (sx - cx0 as f32).clamp(0., (cw - 1) as f32);
            let fy = (sy - cy0 as f32).clamp(0., (ch - 1) as f32);
            let (x0, y0) = (fx as usize, fy as usize);
            let (x1, y1) = ((x0 + 1).min(cw - 1), (y0 + 1).min(ch - 1));
            let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
            let a = grid_lum[y0 * cw + x0] * (1. - tx) + grid_lum[y0 * cw + x1] * tx;
            let b = grid_lum[y1 * cw + x0] * (1. - tx) + grid_lum[y1 * cw + x1] * tx;
            a * (1. - ty) + b * ty
        };
        let mut out = vec![0f32; cw * ch];
        if let Some(ref map) = lens_map {
            // Sample over the rectified `ImageFrame::inset` (mapped across `cw × ch`).
            let inset = crate::model::image_frame::ImageFrame::new(small).inset;
            let [ix0, iy0, iw, ih] =
                if inset.iter().all(|v| v.is_finite()) && inset[2] > 0. && inset[3] > 0. {
                    [inset[0] * sw, inset[1] * sh, inset[2] * sw, inset[3] * sh]
                } else {
                    [cx0 as f32, cy0 as f32, cw as f32, ch as f32]
                };
            out.par_iter_mut().enumerate().for_each(|(i, dst)| {
                let (x, y) = (i % cw, i / cw);
                let ox = ix0 + (x as f32 + 0.5) * iw / cw as f32 - 0.5;
                let oy = iy0 + (y as f32 + 0.5) * ih / ch as f32 - 0.5;
                let [sx, sy] = map.forward(ox, oy);
                *dst = sample_grid(sx, sy) * vig_gain(sx, sy);
            });
        } else {
            out.par_iter_mut().enumerate().for_each(|(i, dst)| {
                let (x, y) = (i % cw, i / cw);
                *dst = grid_lum[i] * vig_gain((cx0 + x) as f32, (cy0 + y) as f32);
            });
        }
        Some(out)
    } else {
        None
    };

    let med_adj = adjusted.as_deref().and_then(|plane| {
        (cw.max(ch) > edge && cw >= 3 && ch >= 3).then(|| median_3x3(plane, cw, ch))
    });
    let src = med_adj
        .as_deref()
        .or(adjusted.as_deref())
        .unwrap_or(med_lum);

    let scale = (edge as f32 / cw.max(ch) as f32).min(1.);
    let (bw, bh) = (
        ((cw as f32 * scale).round() as usize).max(1),
        ((ch as f32 * scale).round() as usize).max(1),
    );
    let total_cells = bw * bh;
    let mut all_cells = Vec::with_capacity(total_cells);
    let mut kept = Vec::with_capacity(total_cells);
    for by in 0..bh {
        let y0 = by * ch / bh;
        let y1 = ((by + 1) * ch / bh).max(y0 + 1);
        for bx in 0..bw {
            let x0 = bx * cw / bw;
            let x1 = ((bx + 1) * cw / bw).max(x0 + 1);
            let count = (x1 - x0) * (y1 - y0);
            let (mean, is_flat) = if count > 1 {
                let mut sum = 0f32;
                let mut lo = f32::INFINITY;
                let mut hi = f32::NEG_INFINITY;
                for yy in y0..y1 {
                    let row = yy * cw;
                    for xx in x0..x1 {
                        let v = src[row + xx];
                        sum += v;
                        lo = lo.min(v);
                        hi = hi.max(v);
                    }
                }
                let mean = sum / count as f32;
                (mean, hi - lo <= (1e-4 * mean).max(1e-4))
            } else {
                let idx = y0 * cw + x0;
                let v = src[idx];
                let mut diff = 0f32;
                if y0 > 0 {
                    diff = diff.max((v - src[idx - cw]).abs());
                }
                if y0 + 1 < ch {
                    diff = diff.max((v - src[idx + cw]).abs());
                }
                if x0 > 0 {
                    diff = diff.max((v - src[idx - 1]).abs());
                }
                if x0 + 1 < cw {
                    diff = diff.max((v - src[idx + 1]).abs());
                }
                (v, diff <= (1e-4 * v).max(1e-4))
            };
            all_cells.push(mean);
            if !is_flat {
                kept.push(mean);
            }
        }
    }
    let kth = |vals: &mut Vec<f32>, pct: usize| {
        let k = (vals.len() - 1) * pct / 100;
        *vals.select_nth_unstable_by(k, f32::total_cmp).1
    };
    let p99 = if kept.len() >= 25 && kept.len() * 500 >= total_cells {
        kth(&mut kept, 99)
    } else {
        kth(&mut all_cells, 99)
    };
    let p01_src = adjusted.as_deref().unwrap_or(grid_lum);
    let k01 = (p01_src.len() - 1) / 100;
    let p01 = kth_smallest_par(p01_src.len(), k01, |i| p01_src[i]);
    (p99, p01)
}
#[derive(Clone, Copy)]
struct OrdF32(f32);
impl PartialEq for OrdF32 {
    fn eq(&self, other: &Self) -> bool {
        self.0.total_cmp(&other.0).is_eq()
    }
}
impl Eq for OrdF32 {}
impl PartialOrd for OrdF32 {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for OrdF32 {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}
/// Exact `k`-th smallest value (0-indexed, by `f32::total_cmp`) of `f(0..len)`,
/// computed in parallel using a per-thread bounded max-heap of `k + 1` elements so
/// extreme low quantiles (such as the 0.1th percentile) avoid allocating or sorting
/// the full slice.
fn kth_smallest_par(len: usize, k: usize, f: impl Fn(usize) -> f32 + Sync) -> f32 {
    use std::collections::BinaryHeap;
    if len == 0 {
        return 0.;
    }
    let cap = k.min(len - 1) + 1;
    let heap = (0..len)
        .into_par_iter()
        .with_min_len(16_384)
        .fold(
            || BinaryHeap::<OrdF32>::with_capacity(cap),
            |mut heap, i| {
                let v = OrdF32(f(i));
                if heap.len() < cap {
                    heap.push(v);
                } else if let Some(mut top) = heap.peek_mut()
                    && v < *top
                {
                    *top = v;
                }
                heap
            },
        )
        .reduce(
            || BinaryHeap::<OrdF32>::with_capacity(cap),
            |mut a, b| {
                for v in b {
                    if a.len() < cap {
                        a.push(v);
                    } else if let Some(mut top) = a.peek_mut()
                        && v < *top
                    {
                        *top = v;
                    }
                }
                a
            },
        );
    heap.peek().map_or(0., |v| v.0)
}
/// Exact `k`-th largest value (0-indexed from the maximum, by `f32::total_cmp`) of
/// `f(0..len)`, computed in parallel using a per-thread bounded min-heap of `k + 1`
/// elements for extreme high quantiles (such as the 99th percentile).
fn kth_largest_par(len: usize, k: usize, f: impl Fn(usize) -> f32 + Sync) -> f32 {
    use std::cmp::Reverse;
    use std::collections::BinaryHeap;
    if len == 0 {
        return 0.;
    }
    let cap = k.min(len - 1) + 1;
    let heap = (0..len)
        .into_par_iter()
        .with_min_len(16_384)
        .fold(
            || BinaryHeap::<Reverse<OrdF32>>::with_capacity(cap),
            |mut heap, i| {
                let v = Reverse(OrdF32(f(i)));
                if heap.len() < cap {
                    heap.push(v);
                } else if let Some(mut top) = heap.peek_mut()
                    && v < *top
                {
                    *top = v;
                }
                heap
            },
        )
        .reduce(
            || BinaryHeap::<Reverse<OrdF32>>::with_capacity(cap),
            |mut a, b| {
                for v in b {
                    if a.len() < cap {
                        a.push(v);
                    } else if let Some(mut top) = a.peek_mut()
                        && v < *top
                    {
                        *top = v;
                    }
                }
                a
            },
        );
    heap.peek().map_or(0., |v| v.0.0)
}
/// The haze Dehaze uses (`scene_tone::Haze`), on the scene values `photo_measures`
/// reads: the measurement copy at the stage's input, Exposure 0. Airlight candidates
/// are ranked in the camera's white-balanced values (`small.pixels` × `r.wb`), a
/// scanned negative's converted first.
pub(super) fn photo_haze(
    im: Source,
    r: &Recipe,
    camera: Camera,
    sensor_white: f32,
) -> crate::develop::scene_tone::Haze {
    let mr = measure_recipe(im, r);
    let copy = MeasuredCopy::for_recipe(im, &mr);
    let small = &copy.image;
    let base = Recipe {
        exposure: 0.,
        ..r.clone()
    };
    let scene = measured_scene(small, &base, &CurveSet::scene_only(&base), camera);
    let ranked: Vec<[f32; 3]> = small
        .pixels
        .par_iter()
        .map(|p| {
            let p = camera.negative.as_ref().map_or(*p, |n| n.apply(*p));
            std::array::from_fn(|c| {
                let held = if p[c] > camera.clip[c] {
                    camera.clip[c]
                } else {
                    p[c]
                };
                held * r.wb[c]
            })
        })
        .collect();
    if small.metadata.is_rendered() && small.metadata.hdr_source.is_none() {
        crate::develop::scene_tone::Haze::of_rendered_in_mask(
            &ranked,
            &scene,
            small.width as usize,
            small.height as usize,
            copy.mask.as_deref(),
        )
    } else {
        crate::develop::scene_tone::Haze::of_in_mask(
            &ranked,
            &scene,
            small.width as usize,
            small.height as usize,
            copy.mask.as_deref(),
            sensor_white,
        )
    }
}
/// The recipe, camera stage and curves at as-shot white balance and Exposure 0, shared
/// by [`photo_measures`] and post-Highlights maximum measurement.
fn as_shot_stage(metadata: &Metadata, r: &Recipe) -> (Recipe, Camera, CurveSet) {
    let base = Recipe {
        exposure: 0.,
        ..r.clone()
    };
    let lut = CurveSet::scene_only(&base);
    let as_shot_values = r
        .profile
        .as_ref()
        .and_then(|p| p.as_shot_white_balance(metadata));
    let [temperature, tint] = as_shot_values.unwrap_or([r.temperature, r.tint]);
    let as_shot = Recipe {
        wb: Recipe::as_shot_wb(metadata, as_shot_values.is_some()),
        incremental_temperature: 0.,
        incremental_tint: 0.,
        temperature,
        tint,
        ..base
    };
    let shot_camera = super::camera_stage(metadata, &as_shot);
    (as_shot, shot_camera, lut)
}
/// The measurement copy `small` at the scene tone stage's input with as-shot white
/// balance and Exposure 0.
fn as_shot_camera(small: &CameraImage, r: &Recipe) -> Vec<[f32; 3]> {
    let (as_shot, shot_camera, lut) = as_shot_stage(&small.metadata, r);
    small
        .pixels
        .par_iter()
        .map(|p| {
            exposure_stage(
                scene_color(*p, &as_shot, &lut, shot_camera, None),
                &lut,
                None,
            )
        })
        .collect()
}
/// The measurement copy `small` at the scene tone stage's input for `base` (the recipe
/// with Exposure 0) and its curves.
fn measured_scene(
    small: &CameraImage,
    base: &Recipe,
    lut: &CurveSet,
    camera: Camera,
) -> Vec<[f32; 3]> {
    small
        .pixels
        .par_iter()
        .map(|p| exposure_stage(scene_color(*p, base, lut, camera, None), lut, None))
        .collect()
}
/// 3×3 median filter on a `w × h` single-channel plane (edge pixels clamped),
/// using a branchless 19-compare median-of-9 sorting network in parallel across rows.
fn median_3x3(src: &[f32], w: usize, h: usize) -> Vec<f32> {
    #[inline(always)]
    fn cmp_swap(a: &mut f32, b: &mut f32) {
        let (lo, hi) = (a.min(*b), a.max(*b));
        *a = lo;
        *b = hi;
    }
    #[inline(always)]
    fn median9(v: [f32; 9]) -> f32 {
        let [
            mut v0,
            mut v1,
            mut v2,
            mut v3,
            mut v4,
            mut v5,
            mut v6,
            mut v7,
            mut v8,
        ] = v;
        // Optimal 19-compare sorting network for the median of 9 elements (Knuth).
        cmp_swap(&mut v1, &mut v2);
        cmp_swap(&mut v4, &mut v5);
        cmp_swap(&mut v7, &mut v8);
        cmp_swap(&mut v0, &mut v1);
        cmp_swap(&mut v3, &mut v4);
        cmp_swap(&mut v6, &mut v7);
        cmp_swap(&mut v1, &mut v2);
        cmp_swap(&mut v4, &mut v5);
        cmp_swap(&mut v7, &mut v8);
        cmp_swap(&mut v0, &mut v3);
        cmp_swap(&mut v5, &mut v8);
        cmp_swap(&mut v4, &mut v7);
        cmp_swap(&mut v3, &mut v6);
        cmp_swap(&mut v1, &mut v4);
        cmp_swap(&mut v2, &mut v5);
        cmp_swap(&mut v4, &mut v7);
        cmp_swap(&mut v4, &mut v2);
        cmp_swap(&mut v6, &mut v4);
        cmp_swap(&mut v4, &mut v2);
        v4
    }
    let mut out = vec![0f32; w * h];
    out.par_chunks_exact_mut(w)
        .enumerate()
        .for_each(|(y, dst)| {
            let ym = y.saturating_sub(1) * w;
            let y0 = y * w;
            let yp = (y + 1).min(h - 1) * w;
            for x in 0..w {
                let xm = x.saturating_sub(1);
                let xp = (x + 1).min(w - 1);
                dst[x] = median9([
                    src[ym + xm],
                    src[ym + x],
                    src[ym + xp],
                    src[y0 + xm],
                    src[y0 + x],
                    src[y0 + xp],
                    src[yp + xm],
                    src[yp + x],
                    src[yp + xp],
                ]);
            }
        });
    out
}
/// `pixels` (`width` × `height`) averaged into boxes so the long edge is `edge`.
fn box_reduce(pixels: &[[f32; 3]], width: u32, height: u32, edge: u32) -> Vec<[f32; 3]> {
    let scale = (edge as f32 / width.max(height) as f32).min(1.);
    let (w, h) = (
        ((width as f32 * scale).round() as u32).max(1),
        ((height as f32 * scale).round() as u32).max(1),
    );
    (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let (x0, x1) = (x * width / w, ((x + 1) * width / w).max(x * width / w + 1));
            let (y0, y1) = (
                y * height / h,
                ((y + 1) * height / h).max(y * height / h + 1),
            );
            let mut sum = [0f32; 3];
            for yy in y0..y1 {
                for xx in x0..x1 {
                    let p = pixels[(yy * width + xx) as usize];
                    (0..3).for_each(|c| sum[c] += p[c]);
                }
            }
            sum.map(|v| v / ((x1 - x0) * (y1 - y0)) as f32)
        })
        .collect()
}
/// The measured parametric curve: the user's regions, then (layered) a look's own
/// curve at its Profile Amount, as Camera Raw applies it.
pub(super) fn parametric_curve(r: &Recipe) -> Option<crate::develop::tone_lut::ToneLut> {
    let look = r
        .profile
        .as_ref()
        .and_then(|p| p.enhanced.as_ref())
        .map(|look| (look.settings.parametric, look.settings.splits));
    parametric_curves(r, look)
}
/// The user's parametric curve, then the look's from its `(regions, splits)`.
fn parametric_curves(
    r: &Recipe,
    look: Option<([f32; 4], [f32; 3])>,
) -> Option<crate::develop::tone_lut::ToneLut> {
    use crate::develop::{parametric::curve, tone_lut::ToneLut};
    let user = curve(r.effects.parametric, r.effects.splits);
    ToneLut::then(
        user,
        look.and_then(|(regions, splits)| curve(regions, splits)),
    )
}
/// Whether the recipe's Contrast pivots where the photo's own measure puts it.
pub(crate) fn measures_contrast_pivot(r: &Recipe) -> bool {
    r.contrast != 0.
        || r.masks
            .iter()
            .any(|m| m.is_active() && m.adjust.contrast != 0.)
}
/// The photo reduced for measuring it, without the measured Texture: a user
/// adjustment that depends on the preview size.
fn measured_copy<'a>(im: Source<'a>, r: &Recipe) -> std::borrow::Cow<'a, CameraImage> {
    match im.measured {
        Some(copy) => std::borrow::Cow::Borrowed(copy.as_ref()),
        None => std::borrow::Cow::Owned(super::measurement_source(
            Source::new(im.untextured.unwrap_or(im.image)),
            crate::develop::local_tone::MAP_EDGE,
            !r.file_lens_correction_left_out(&im.metadata),
        )),
    }
}
/// The recipe whose crop and aspect constraint negative measurements follow: `r` as-is
/// normally, or with `im.measure_crop` restored while the Crop tool displays the full
/// uncropped scan.
fn measure_recipe<'a>(im: Source, r: &'a Recipe) -> std::borrow::Cow<'a, Recipe> {
    let Some(mc) = im.measure_crop.filter(|_| r.negative.is_some()) else {
        return std::borrow::Cow::Borrowed(r);
    };
    let mut m = r.clone();
    m.crop = mc.crop;
    m.constrain_crop = mc.constrain_crop;
    std::borrow::Cow::Owned(m)
}
/// A measurement copy prepared for `r`: for a regular photo, the borrowed copy as-is;
/// for a converted negative with an active crop or warp, a copy whose out-of-crop border
/// pixels are clamped to the nearest in-crop pixel (eliminating film-holder spikes and
/// cross-border filter halos while keeping exact spatial alignment with the full image),
/// paired with the per-pixel in-crop mask and its tight pixel bounding box.
struct MeasuredCopy<'a> {
    image: std::borrow::Cow<'a, CameraImage>,
    mask: Option<Vec<bool>>,
    bounds: Option<[usize; 4]>,
}
impl<'a> MeasuredCopy<'a> {
    fn for_recipe(im: Source<'a>, r: &Recipe) -> Self {
        apply_negative_crop(measured_copy(im, r), r)
    }
    /// Intersects `sensor_crop` (optical-black camera crop) with this copy's negative
    /// crop bounding box when present.
    fn combined_crop(&self, sensor_crop: Option<[usize; 4]>) -> Option<[usize; 4]> {
        match (sensor_crop, self.bounds) {
            (Some([ax0, ay0, ax1, ay1]), Some([bx0, by0, bx1, by1])) => {
                let (x0, y0, x1, y1) = (ax0.max(bx0), ay0.max(by0), ax1.min(bx1), ay1.min(by1));
                if x0 < x1 && y0 < y1 {
                    Some([x0, y0, x1, y1])
                } else {
                    Some([bx0, by0, bx1, by1])
                }
            }
            (None, bounds) => bounds,
            (sensor, None) => sensor,
        }
    }
    /// Box-reduces `pixels` over the negative crop bounding box when present, or over
    /// the whole measurement copy otherwise.
    fn box_reduce_active(&self, pixels: &[[f32; 3]], edge: u32) -> Vec<[f32; 3]> {
        match self.bounds {
            Some([x0, y0, x1, y1]) => {
                let w = self.image.width as usize;
                let (cw, ch) = (x1 - x0, y1 - y0);
                let mut sliced = Vec::with_capacity(cw * ch);
                for y in y0..y1 {
                    sliced.extend_from_slice(&pixels[y * w + x0..y * w + x1]);
                }
                box_reduce(&sliced, cw as u32, ch as u32, edge)
            }
            None => box_reduce(pixels, self.image.width, self.image.height, edge),
        }
    }
}
fn apply_negative_crop<'a>(
    small: std::borrow::Cow<'a, CameraImage>,
    r: &Recipe,
) -> MeasuredCopy<'a> {
    if r.negative.is_none() || small.width == 0 || small.height == 0 {
        return MeasuredCopy {
            image: small,
            mask: None,
            bounds: None,
        };
    }
    let lens = crate::develop::image_space::LensMap::new(&small, r);
    if r.crop == [0., 0., 1., 1.]
        && r.straighten == 0.
        && r.transform.is_identity()
        && r.upright.correction().is_none()
        && r.lens_manual_distortion == 0.
        && lens.is_none()
    {
        return MeasuredCopy {
            image: small,
            mask: None,
            bounds: None,
        };
    }
    let g = crate::develop::Geometry::new(&small, r, 0);
    let (w, h) = (small.width as usize, small.height as usize);
    let coords: Vec<[f32; 2]> = (0..w * h)
        .into_par_iter()
        .map(|i| {
            let (x, y) = ((i % w) as f32, (i / w) as f32);
            let [lx, ly] = lens.as_ref().map_or([x, y], |l| l.inverse(x, y));
            g.view(lx, ly)
        })
        .collect();
    let mut mask = vec![false; w * h];
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (w, h, 0usize, 0usize);
    let mut inside_count = 0usize;
    for (i, &[u, v]) in coords.iter().enumerate() {
        if u.is_finite() && v.is_finite() && (0. ..=1.).contains(&u) && (0. ..=1.).contains(&v) {
            mask[i] = true;
            inside_count += 1;
            let (x, y) = (i % w, i / w);
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    }
    if inside_count == 0 || inside_count == w * h {
        return MeasuredCopy {
            image: small,
            mask: None,
            bounds: None,
        };
    }
    let bounds = [min_x, min_y, max_x + 1, max_y + 1];
    let first_inside = mask.iter().position(|&on| on).unwrap();
    let eps_u = (0.5 / g.width.max(1) as f32).min(0.49);
    let eps_v = (0.5 / g.height.max(1) as f32).min(0.49);
    let map_in = |u: f32, v: f32| -> usize {
        let [sx, sy] = g.source(u, v);
        let [sx, sy] = lens.as_ref().map_or([sx, sy], |l| l.forward(sx, sy));
        let ix = (sx.round() as isize).clamp(0, w as isize - 1) as usize;
        let iy = (sy.round() as isize).clamp(0, h as isize - 1) as usize;
        iy * w + ix
    };
    let center_idx = {
        let c = map_in(0.5, 0.5);
        if mask[c] { c } else { first_inside }
    };
    let mut clamped = (*small).clone();
    clamped
        .pixels
        .par_iter_mut()
        .enumerate()
        .for_each(|(i, dst)| {
            if mask[i] {
                return;
            }
            let [u, v] = coords[i];
            let uc = if u.is_finite() {
                u.clamp(eps_u, 1. - eps_u)
            } else {
                0.5
            };
            let vc = if v.is_finite() {
                v.clamp(eps_v, 1. - eps_v)
            } else {
                0.5
            };
            let mut idx = map_in(uc, vc);
            if !mask[idx] {
                let uc2 = (uc + (0.5 - uc).signum() * eps_u).clamp(0., 1.);
                let vc2 = (vc + (0.5 - vc).signum() * eps_v).clamp(0., 1.);
                let idx2 = map_in(uc2, vc2);
                idx = if mask[idx2] { idx2 } else { center_idx };
            }
            *dst = small.pixels[idx];
        });
    MeasuredCopy {
        image: std::borrow::Cow::Owned(clamped),
        mask: Some(mask),
        bounds: Some(bounds),
    }
}
/// Camera Raw's Contrast pivot for this photo, from its reduced copy rendered as the
/// recipe's profile, white balance and calibration render it, at the camera's
/// exposure: the user's Exposure does not move it (measured on the chart). Dehaze is
/// rendered, the photo's `haze` read at the copy's own pixels.
pub(super) fn contrast_pivot(
    im: Source,
    r: &Recipe,
    camera: Camera,
    measures: &crate::develop::scene_tone::PhotoMeasures,
    haze: Option<Arc<crate::develop::scene_tone::Haze>>,
) -> f32 {
    if !im.metadata.is_rendered() {
        return measures.contrast_pivot;
    }
    let mr = measure_recipe(im, r);
    let copy = MeasuredCopy::for_recipe(im, &mr);
    let small = &copy.image;
    // Measured on the SDR rendering, HDR or not, as Camera Raw measures it.
    // Saturation, Vibrance and HSL apply inside `profile_stage`, so clear them here
    // to match the cached pivot key (`MeasuresKey` + Dehaze).
    let mut default = Recipe {
        exposure: 0.,
        whites: 0.,
        blacks: 0.,
        saturation: 0.,
        vibrance: 0.,
        hsl: [[0.; 3]; 8],
        ..r.clone()
    };
    default.hdr.enabled = false;
    // The SDR rendering keeps the SDR camera-stage clip even when the HDR master does not.
    let camera = if r.hdr.is_active() {
        camera_stage(&small.metadata, &default)
    } else {
        camera
    };
    let mut lut = CurveSet::new_for(&default, small.metadata.is_rendered());
    let haze = haze.map(|haze| {
        crate::develop::scene_tone::Dehazing::new(haze, [small.width, small.height], 0.)
    });
    lut.measure(*measures, haze, &default);
    let width = small.width as usize;
    let encoded: Vec<[f32; 3]> = small
        .pixels
        .par_iter()
        .enumerate()
        .map(|(i, p)| {
            let pos = [(i % width) as f32, (i / width) as f32];
            tone_stage(*p, &default, &lut, camera, pos, None).map(|v| srgb_encode(v.clamp(0., 1.)))
        })
        .collect();
    let blocks = match copy.bounds {
        Some([x0, y0, x1, y1]) => {
            let (cw, ch) = (x1 - x0, y1 - y0);
            let mut cropped = Vec::with_capacity(cw * ch);
            for y in y0..y1 {
                cropped.extend_from_slice(&encoded[y * width + x0..y * width + x1]);
            }
            crate::develop::basic_tone::blocks(&cropped, cw, ch)
        }
        None => crate::develop::basic_tone::blocks(
            &encoded,
            small.width as usize,
            small.height as usize,
        ),
    };
    let pivot = crate::develop::basic_tone::photo_pivot(&blocks);
    crate::develop::basic_tone::rendered_pivot(pivot)
}
/// What the point curves take in for `p`, encoded ProPhoto RGB entering the tone
/// curves: the RGB curve's input (after the parametric curves, the user's and then
/// the look's) and each channel curve's (after the RGB curve too), as
/// [`apply_reference_curves`] applies them. `r` is the edit as saved: the look is
/// layered here, at its Profile Amount, as the render layers it. With `hdr` they are the
/// HDR master's, which go on above white. Builds its tables per call, for one pixel at a
/// time.
pub(crate) fn point_curve_inputs(p: [f32; 3], r: &Recipe, hdr: bool) -> ([f32; 3], [f32; 3]) {
    // Only the look's parametric sliders are read, at the Profile Amount: this runs
    // on every hover frame, and [`Recipe::with_profile_adjustments`] would rescale
    // the look's tables to get them.
    let look = r
        .profile
        .as_ref()
        .and_then(|p| p.enhanced.as_ref())
        .map(|look| (look.parametric_at(r.profile_amount), look.settings.splits));
    let parametric = parametric_curves(r, look);
    if hdr {
        use crate::color::hdr_curve;
        let rgb = parametric.map_or(p, |curve| {
            let rendered = |e| hdr_curve::parametric(e, |x| curve.eval(x));
            rgb_tone(p, rendered)
        });
        if hdr_curve::renders_identity(&r.curve) {
            return (rgb, rgb);
        }
        let master = HdrPointCurve::new(&r.curve);
        let channels = hdr_curve::apply_master(rgb, |e| master.evaluate(e), r.curve_saturation);
        return (rgb, channels);
    }
    let rgb = parametric.map_or(p, |curve| curve.apply(p));
    let channels = if r.curve.is_identity() {
        rgb
    } else {
        let curve = CurveLut::new(&r.curve);
        apply_master(rgb, |x| curve.evaluate(x), r.curve_saturation)
    };
    (rgb, channels)
}
pub(super) fn apply_reference_curves(
    rgb: [f32; 3],
    r: &Recipe,
    lut: &CurveSet,
    local: Option<&LocalDelta>,
) -> [f32; 3] {
    let p = curve_input(rgb, r, lut, local);
    // No region set: the identity.
    let p = lut.parametric.as_ref().map_or(p, |curve| curve.apply(p));
    let master = lut.master.as_ref().map_or(p, |curve| {
        apply_master(p, |x| curve.evaluate(x), r.curve_saturation)
    });
    let channels = std::array::from_fn(|c| {
        let v = match &lut.channels[c] {
            Some(curve) => curve.evaluate(master[c]),
            None => master[c],
        };
        srgb_decode(v)
    });
    mul(crate::camera_profiles::PRO_TO_RGB, channels)
}

/// The parametric curve's input in each channel of encoded ProPhoto RGB: the basic
/// tone curves, a mask's tone and Levels applied.
pub(super) fn curve_input(
    rgb: [f32; 3],
    r: &Recipe,
    lut: &CurveSet,
    local: Option<&LocalDelta>,
) -> [f32; 3] {
    let p = mul(crate::camera_profiles::RGB_TO_PRO, rgb).map(|v| srgb_encode(v.clamp(0., 1.)));
    let p = lut.basic.as_ref().map_or(p, |b| b.apply_smooth(p));
    let p = match local {
        Some(d) if local::uses(d, &local::TONE_SLOTS) => local::tone(d, p, &lut.photo),
        _ => p,
    };
    p.map(|v| {
        let x = ((v - r.black_point) / (r.white_point - r.black_point))
            .clamp(0., 1.)
            .powf(1. / r.midtone);
        // Contrast renders in the basic tone curves; this is its S-curve at 0, which
        // the GPU port also applies.
        x / (x + (1. - x)).max(1e-8)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mask's positive Saturation and Hue in the master run directly in linear ProPhoto
    /// RGB (between `ProfileLookTable` and `ProfileToneCurve`), so wide-gamut colors
    /// outside display sRGB keep their unclipped value and chroma.
    #[test]
    fn hdr_mask_saturation_keeps_wide_gamut_colours() {
        use crate::camera_profiles::PRO_TO_RGB;
        let mut d = [0.; crate::develop::masks::local::LEN];
        d[slot::SATURATION] = 0.75;
        let pro = [3., 0.3, 0.15];
        let rgb = mul(PRO_TO_RGB, pro);
        assert!(
            rgb.iter().any(|v| *v < 0.),
            "{rgb:?} is in the display gamut"
        );
        let expected = local::saturate_hdr(&d, pro);
        let rendered = local::hue_saturation_hdr(&d, pro);
        assert_eq!(rendered, expected);
        assert!(
            rendered[0] >= 2.9 && rendered.iter().all(|v| v.is_finite()),
            "{rendered:?}"
        );
        d[slot::HUE] = 30.;
        let shifted = local::hue_saturation_hdr(&d, pro);
        assert_eq!(shifted, local::hue_hdr(&d, expected));
        assert!(shifted.iter().all(|v| v.is_finite()), "{shifted:?}");
    }

    /// A channel curve on the diagonal that ends left of white renders its channel as
    /// the identity in the master, above 16 times white too, as the default curve does.
    #[test]
    fn a_diagonal_channel_curve_ending_left_of_white_is_the_identity() {
        let mut r = Recipe::default();
        r.hdr.enabled = true;
        r.effects.channels[0].points = vec![[0., 0.], [200. / 255., 200. / 255.]];
        r.curve.points = vec![[0., 0.], [0.5, 0.55], [1., 1.]];
        let with = HdrCurves::new(&r).unwrap();
        r.effects.channels[0] = Default::default();
        let without = HdrCurves::new(&r).unwrap();
        for v in [0.2, 1., 3., 32., 64.] {
            let pro = [v, v * 0.8, v * 0.6];
            assert_eq!(with.apply(pro), without.apply(pro), "{v}");
        }
    }

    /// With Shadows and Highlights both set, `default_black`'s dark key follows the pair's
    /// combined dark-end lift rather than Shadows alone, stays continuous as Shadows → 0,
    /// and leaves Highlights-only identical to default.
    #[test]
    fn pair_dark_key_follows_both_sliders_and_vanishes_at_zero_shadows() {
        let (w, h) = (64u32, 64u32);
        // Dark scene with a bright highlight corner so default_black stays well inside
        // its active [-14, -7] EV range even after Shadows +100, and the pair interaction
        // shifts dark tones beyond Shadows alone.
        let pixels: Vec<[f32; 3]> = (0..w * h)
            .map(|i| {
                let x = (i % w) as f32 / w as f32;
                let y = (i / w) as f32 / h as f32;
                let v = if x > 0.85 && y > 0.85 {
                    0.8
                } else {
                    (-14. + 6. * x + 0.3 * ((i * 37 % 13) as f32 / 13.)).exp2()
                };
                [v; 3]
            })
            .collect();
        let im = CameraImage {
            width: w,
            height: h,
            recovered: Default::default(),
            pixels: pixels.into(),
            metadata: Metadata {
                wb: [1., 1., 1.],
                matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        };
        let eval = |shadows: f32, highlights: f32| {
            let r = Recipe {
                shadows,
                highlights,
                ..Default::default()
            };
            let cam = camera_stage(&im.metadata, &r);
            let lut = CurveSet::for_image(Source::new(&im), &r, cam, false);
            // Probe a deep shadow pixel through default_black (`GlobalTone::apply`),
            // alongside the default_black LUT samples directly.
            (
                lut.scene.global.apply([(-10.0f32).exp2(); 3])[0],
                lut.scene.global.default_black_samples().map(|s| s.to_vec()),
            )
        };
        let (def, def_black) = eval(0., 0.);
        let (h_only, h_only_black) = eval(0., 1.);
        let (tiny_s_with_h, _) = eval(1e-4, 1.);
        let (s_only, _) = eval(1., 0.);
        let (both_up, _) = eval(1., 1.);
        // Highlights alone does not shift default_black (though post-Highlights max may
        // shift white3.bin's row slightly); tiny Shadows + Highlights stays continuous
        // with Highlights alone (no jump at shadows = 0).
        assert_eq!(h_only_black, def_black);
        assert!(
            (h_only - def).abs() < 2e-5,
            "unexpected deep-shadow drift under H+100 alone: def={def} h_only={h_only}"
        );
        assert!(
            (tiny_s_with_h - h_only).abs() < 1e-4,
            "jump at shadows -> 0: h_only={h_only} tiny={tiny_s_with_h}"
        );
        // S+100/H+100 lifts the dark end further than S+100 alone, moving default_black's
        // key upward (darker output at the same scene input as the black point rises).
        assert!(
            (both_up - s_only).abs() > 1e-5,
            "pair dark_key did not move from S-only: s_only={s_only} both_up={both_up}"
        );
    }

    /// Global Highlights moves `GlobalTone`'s white point W* with the post-Highlights
    /// 128 px maximum: `H−100` lowers W* (less shoulder compression at bright scene
    /// values), `H+100` raises W* up to `sensor_white` (capped there), the response is
    /// continuous as `highlights -> 0` (alone, with Shadows, and with Clarity), and
    /// Shadows-only, masked-only Highlights, HDR and rendered files stay untouched.
    #[test]
    fn post_highlights_white_point_moves_with_global_highlights_and_respects_invariants() {
        let make_image = |bright: f32, source: rawmakase_model::camera_data::Source| {
            let (w, h) = (64u32, 64u32);
            let pixels: Vec<[f32; 3]> = (0..w * h)
                .map(|i| {
                    let x = (i % w) as f32 / w as f32;
                    let y = (i / w) as f32 / h as f32;
                    let tex = 1. + 0.08 * ((i * 37 % 17) as f32 / 17. - 0.5);
                    let v = if x > 0.65 && y > 0.65 {
                        bright * tex
                    } else {
                        (-6. + 3. * x).exp2() * tex
                    };
                    [v; 3]
                })
                .collect();
            CameraImage {
                width: w,
                height: h,
                recovered: Default::default(),
                pixels: pixels.into(),
                metadata: Metadata {
                    source,
                    wb: [1., 1., 1.],
                    matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                    ..Default::default()
                },
                fast: false,
                scale_factor: 1.,
                scale_clipped: 0,
                hdr: Default::default(),
                infrared: Default::default(),
            }
        };
        let white_at = |im: &CameraImage, r: &Recipe, local_tone: bool| {
            let cam = camera_stage(&im.metadata, r);
            let lut = CurveSet::for_image(Source::new(im), r, cam, local_tone);
            // Output at scene 0.8 (inside the shoulder when W* > 1) and gpu_keys()[0] (top).
            (
                lut.scene.global.white_curve(0.8),
                lut.scene.global.gpu_keys()[0],
            )
        };

        // Case 1: baseline +2 EV (sensor_white = 4.0), bright patch at 0.50 (scene = 2.0 -> W* = 4.0).
        // H−100 pulls bright patch down, lowering W* and lifting white_curve(0.8) toward linear.
        let im_hi = make_image(0.50, rawmakase_model::camera_data::Source::Raw);
        let base_r = Recipe {
            camera_exposure: 2.,
            ..Default::default()
        };
        let (def_y, def_top) = white_at(&im_hi, &base_r, false);
        let (h_down_y, h_down_top) = white_at(
            &im_hi,
            &Recipe {
                highlights: -1.,
                ..base_r.clone()
            },
            false,
        );
        assert!(
            h_down_top < def_top - 0.3 && h_down_y > def_y + 0.02,
            "H-100 should lower top/W* and lift white_curve(0.8): def=({def_y}, {def_top}) h-100=({h_down_y}, {h_down_top})"
        );

        // Shadows-only and masked-only Highlights leave white_curve untouched.
        let (s_only_y, s_only_top) = white_at(
            &im_hi,
            &Recipe {
                shadows: 1.,
                ..base_r.clone()
            },
            false,
        );
        assert_eq!(s_only_top, def_top);
        assert_eq!(s_only_y, def_y);
        let (mask_only_y, mask_only_top) = white_at(&im_hi, &base_r, true);
        assert_eq!(mask_only_top, def_top);
        assert_eq!(mask_only_y, def_y);

        // Continuity as highlights -> 0 (alone, with Shadows, and with Clarity).
        let (tiny_h_y, tiny_h_top) = white_at(
            &im_hi,
            &Recipe {
                highlights: -1e-4,
                ..base_r.clone()
            },
            false,
        );
        assert!(
            (tiny_h_top - def_top).abs() < 1e-3 && (tiny_h_y - def_y).abs() < 1e-4,
            "discontinuity at h -> 0: def=({def_y}, {def_top}) tiny=({tiny_h_y}, {tiny_h_top})"
        );
        let mut r_sc = Recipe {
            shadows: 0.8,
            ..base_r.clone()
        };
        r_sc.effects.clarity = 0.7;
        let (sc_y, sc_top) = white_at(&im_hi, &r_sc, false);
        let (sc_tiny_y, sc_tiny_top) = white_at(
            &im_hi,
            &Recipe {
                highlights: -1e-4,
                ..r_sc
            },
            false,
        );
        assert!(
            (sc_tiny_top - sc_top).abs() < 1e-3 && (sc_tiny_y - sc_y).abs() < 1e-4,
            "discontinuity at h -> 0 with Shadows+Clarity: sc=({sc_y}, {sc_top}) tiny=({sc_tiny_y}, {sc_tiny_top})"
        );
        // Continuity as highlights -> 0 with positive Clarity alone (Shadows == 0):
        // positive Clarity must be divided out of the Highlights white-point key just like
        // negative Clarity, and must not shift W* when Highlights leaves 0.
        let im_dim_c = make_image(0.16, rawmakase_model::camera_data::Source::Raw);
        let mut r_c_only = base_r.clone();
        r_c_only.effects.clarity = 0.7;
        let (c_y, c_top) = white_at(&im_dim_c, &r_c_only, false);
        let (c_tiny_y, c_tiny_top) = white_at(
            &im_dim_c,
            &Recipe {
                highlights: -1e-4,
                ..r_c_only
            },
            false,
        );
        assert!(
            (c_tiny_top - c_top).abs() < 1e-3 && (c_tiny_y - c_y).abs() < 1e-4,
            "discontinuity at h -> 0 with positive Clarity alone: c=({c_y}, {c_top}) tiny=({c_tiny_y}, {c_tiny_top})"
        );

        // Case 2: dim scene (baseline +2 EV -> sensor_white = 4.0, bright = 0.16 -> scene = 0.64 -> W* ≈ 1.3).
        // H+100 lifts the bright patch, raising top/W* up toward sensor_white (and capping at sensor_white = 2.0 log2).
        let im_dim = make_image(0.16, rawmakase_model::camera_data::Source::Raw);
        let (dim_def_y, dim_def_top) = white_at(&im_dim, &base_r, false);
        let (dim_up_y, dim_up_top) = white_at(
            &im_dim,
            &Recipe {
                highlights: 1.,
                ..base_r.clone()
            },
            false,
        );
        assert!(
            dim_up_top > dim_def_top + 0.3
                && dim_up_top <= 2. + 1e-3
                && dim_up_y < dim_def_y - 0.01,
            "H+100 should raise top/W* capped at sensor_white: def=({dim_def_y}, {dim_def_top}) h+100=({dim_up_y}, {dim_up_top})"
        );

        // Case 3: HDR and rendered files keep their global white curve unchanged under Highlights.
        let mut r_hdr = Recipe {
            highlights: -1.,
            ..base_r.clone()
        };
        r_hdr.hdr.enabled = true;
        let mut r_hdr_def = base_r;
        r_hdr_def.hdr.enabled = true;
        assert_eq!(
            white_at(&im_hi, &r_hdr, false),
            white_at(&im_hi, &r_hdr_def, false)
        );

        let im_ren = make_image(0.50, rawmakase_model::camera_data::Source::Rendered);
        let ren_def = Recipe::default();
        let ren_hl = Recipe {
            highlights: -1.,
            ..Default::default()
        };
        assert_eq!(
            white_at(&im_ren, &ren_hl, false),
            white_at(&im_ren, &ren_def, false)
        );
    }

    /// `photo_measures`'s `p99` excludes flat sensor-clipped highlight regions while
    /// keeping dark scenes and textured highlights intact.
    #[test]
    fn photo_measures_p99_ignores_flat_clipped_highlights_but_keeps_dark_scenes() {
        let make = |pixels: Vec<[f32; 3]>| CameraImage {
            width: 128,
            height: 128,
            recovered: Default::default(),
            pixels: pixels.into(),
            metadata: Metadata {
                source: rawmakase_model::camera_data::Source::Raw,
                wb: [1., 1., 1.],
                matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        };
        let measure = |im: &CameraImage, r: &Recipe| {
            let cam = camera_stage(&im.metadata, r);
            photo_measures(Source::new(im), r, cam)
        };
        // Textured mid-dark scene (~0.125) plus a 12.5% flat clipped white block (1.0):
        // flat clipped sky is excluded from SDR `whites_p99` (near −3 EV), while plain
        // `p99` (used by HDR) stays near 0 EV.
        let mut clipped = Vec::with_capacity(128 * 128);
        for y in 0..128 {
            for x in 0..128 {
                let v = if y < 16 {
                    1.0
                } else {
                    0.125 * (1. + 0.1 * ((x as f32 * 0.4).sin() * (y as f32 * 0.4).cos()))
                };
                clipped.push([v; 3]);
            }
        }
        let clipped_im = make(clipped);
        let m_clip = measure(&clipped_im, &Recipe::default());
        assert!(
            m_clip.whites_p99 < -2.5,
            "flat clipped sky leaked into whites_p99: {}",
            m_clip.whites_p99
        );
        assert!(
            m_clip.p99 > -0.2,
            "plain p99 (HDR) should keep the clipped block: {}",
            m_clip.p99
        );
        // Shifting white balance lowers the recipe-WB luminance of the clipped region,
        // yet `whites_p99` still excludes it because the clip test uses as-shot WB.
        let shifted_wb = Recipe {
            wb: [0.6, 0.85, 1.4],
            ..Recipe::default()
        };
        let m_shifted = measure(&clipped_im, &shifted_wb);
        assert!(
            m_shifted.whites_p99 < -2.5,
            "white balance shift re-admitted flat clipped sky: {}",
            m_shifted.whites_p99
        );

        // Dark scene (~0.004) with tiny gradient (< 1e-4) plus 0.5% bright speculars (0.5):
        // dark pixels must NOT be dropped, so both `whites_p99` and `p99` stay near −8 EV.
        let mut dark = Vec::with_capacity(128 * 128);
        for y in 0..128 {
            for x in 0..128 {
                let v = if y == 0 && x < 64 { 0.5 } else { 0.004 };
                dark.push([v; 3]);
            }
        }
        let m_dark = measure(&make(dark), &Recipe::default());
        assert!(
            m_dark.whites_p99 < -7.0 && m_dark.p99 < -7.0,
            "dark pixels were dropped from p99/whites_p99: {} / {}",
            m_dark.p99,
            m_dark.whites_p99
        );
    }

    #[test]
    fn rendered_and_raw_sdr_route_saturation_and_vibrance_to_their_stages_on_cpu_and_gpu() {
        let rendered = rendered_fixture(&[[180, 90, 50]; 64]);
        let mut raw = rendered.clone();
        raw.metadata.source = rawmakase_model::camera_data::Source::Raw;
        let mut r = Recipe {
            saturation: 0.75,
            vibrance: -0.5,
            ..Recipe::for_rendered(&rendered.metadata)
        };
        r.hsl[3][1] = -0.74;
        r.hsl[2][1] = 0.36;
        r.hsl[5][2] = -0.3;
        let cam_ren = camera_stage(&rendered.metadata, &r);
        let cam_raw = camera_stage(&raw.metadata, &r);
        let lut_ren = CurveSet::for_image(Source::new(&rendered), &r, cam_ren, false);
        let lut_raw = CurveSet::for_image(Source::new(&raw), &r, cam_raw, false);

        // Rendered SDR puts Saturation, Vibrance and HSL in ColorMixer.
        let expected_ren = crate::develop::color_mixer::ColorMixer::for_source(&r, true).unwrap();
        assert_eq!(lut_ren.mixer.as_ref().unwrap().delta, expected_ren.delta);
        assert_eq!(lut_ren.raw_saturation, 0.);
        assert!(lut_ren.raw_vibrance.is_none());
        assert!(lut_ren.raw_hsl.is_none());

        // RAW SDR puts Saturation, Vibrance and HSL in profile_stage, leaving ColorMixer empty.
        assert!(lut_raw.mixer.is_none());
        assert_eq!(lut_raw.raw_saturation, 0.75);
        let expected_vib = crate::develop::color_mixer::RawVibrance::new(-0.5).unwrap();
        assert_eq!(
            lut_raw.raw_vibrance.as_ref().unwrap().factors,
            expected_vib.factors
        );
        assert_eq!(lut_raw.raw_hsl.as_ref().unwrap().hsl, r.hsl);

        // GPU pixel_params mirrors the exact CPU routing for both rendered and RAW SDR.
        let gpu_ren = super::pixel_params::pixel_params(Source::new(&rendered), &r).unwrap();
        let mixer_at = gpu_ren.get(super::pixel_params::slot::MIXER)[0] as usize;
        let uploaded_ren = gpu_ren.table_slice(mixer_at, expected_ren.delta.len() * 3);
        assert_eq!(uploaded_ren, expected_ren.delta.as_flattened());
        assert_eq!(
            gpu_ren.get(super::pixel_params::slot::RAW_SATURATION)[0],
            0.
        );
        assert_eq!(gpu_ren.get(super::pixel_params::slot::RAW_VIBRANCE)[0], -1.);
        assert_eq!(
            gpu_ren.get(super::pixel_params::slot::RAW_HSL),
            &[-1., -1., -1.]
        );

        let gpu_raw = super::pixel_params::pixel_params(Source::new(&raw), &r).unwrap();
        assert_eq!(gpu_raw.get(super::pixel_params::slot::MIXER)[0], -1.);
        assert_eq!(
            gpu_raw.get(super::pixel_params::slot::RAW_SATURATION)[0],
            0.75
        );
        let vib_at = gpu_raw.get(super::pixel_params::slot::RAW_VIBRANCE)[0] as usize;
        let uploaded_vib = gpu_raw.table_slice(vib_at, expected_vib.factors.len() * 2);
        assert_eq!(uploaded_vib, expected_vib.factors.as_flattened());
        let hsl_slots = gpu_raw.get(super::pixel_params::slot::RAW_HSL);
        assert!(hsl_slots[0] >= 0. && hsl_slots[1] >= 0. && hsl_slots[2] >= 0.);
        let uploaded_hsl = gpu_raw.table_slice(hsl_slots[0] as usize, 24);
        assert_eq!(uploaded_hsl, r.hsl.as_flattened());

        // Contrast pivot stays invariant to RAW SDR Saturation, Vibrance and HSL so its
        // cache key (`MeasuresKey` + Dehaze) cannot serve a different pivot.
        let base_r = Recipe {
            contrast: 0.5,
            ..Recipe::for_rendered(&raw.metadata)
        };
        let mut sat_r = Recipe {
            saturation: 1.,
            vibrance: 1.,
            ..base_r.clone()
        };
        sat_r.hsl[3] = [0.5, -0.74, -0.5];
        let p_base = CurveSet::with_photo_measures(Source::new(&raw), &base_r, cam_raw)
            .photo
            .contrast_pivot;
        let p_sat = CurveSet::with_photo_measures(Source::new(&raw), &sat_r, cam_raw)
            .photo
            .contrast_pivot;
        assert_eq!(p_base, p_sat);
    }

    /// `photo_measures`'s `median_3x3 -> 128 px` SDR `whites_p99` rejects scattered 1×1
    /// point sources (like night streetlamps) while keeping larger textured highlights,
    /// measures `whites_p01` across all cells (including flat dark backgrounds), and sets
    /// `rendered` for rendered sources.
    #[test]
    fn photo_measures_whites_p99_rejects_point_sources_and_tracks_dynamic_range() {
        let make = |w: u32,
                    h: u32,
                    pixels: Vec<[f32; 3]>,
                    source: rawmakase_model::camera_data::Source| CameraImage {
            width: w,
            height: h,
            recovered: Default::default(),
            pixels: pixels.into(),
            metadata: Metadata {
                source,
                wb: [1., 1., 1.],
                matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        };
        let measure = |im: &CameraImage| {
            let r = Recipe::default();
            let cam = camera_stage(&im.metadata, &r);
            photo_measures(Source::new(im), &r, cam)
        };
        // 512×512 dark textured scene (~0.004) with isolated 1×1 bright lamps (1.0) in
        // about 3% of 4×4 boxes: without median_3x3 those boxes average to ~0.066 (-3.9 EV)
        // and drag whites_p99 up by +4 stops; with median_3x3 they vanish (< -7.0 EV).
        let (w, h) = (512u32, 512u32);
        let mut lamps = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                let is_lamp = (x % 16 == 2) && (y % 32 == 2);
                let v = if is_lamp {
                    1.0
                } else {
                    0.004 * (1. + 0.05 * ((x as f32 * 0.3).sin() * (y as f32 * 0.3).cos()))
                };
                lamps.push([v; 3]);
            }
        }
        let m_lamps = measure(&make(
            w,
            h,
            lamps,
            rawmakase_model::camera_data::Source::Raw,
        ));
        assert!(
            m_lamps.whites_p99 < -7.0,
            "isolated 1×1 point sources leaked into whites_p99: {}",
            m_lamps.whites_p99
        );
        assert!(
            !m_lamps.rendered && m_lamps.whites_p01 < -7.5,
            "unexpected lamps measures: {:?}",
            m_lamps
        );

        // Flat dark background (0.004, >80% of cells flat) + textured mid-bright patch
        // (0.25, 10% of frame): whites_p99 tracks the textured patch (~-2 EV) while
        // whites_p01 still reads the flat dark background (~-8 EV), so dr > 5 stops.
        let mut ramp = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                let v = if y < 64 {
                    0.25 * (1. + 0.1 * ((x as f32 * 0.25).sin() * (y as f32 * 0.25).cos()))
                } else {
                    0.004
                };
                ramp.push([v; 3]);
            }
        }
        let m_ramp = measure(&make(w, h, ramp, rawmakase_model::camera_data::Source::Raw));
        assert!(
            (m_ramp.whites_p99 - (-2.0)).abs() < 0.3 && m_ramp.whites_p01 < -7.5,
            "whites_p99={} whites_p01={}",
            m_ramp.whites_p99,
            m_ramp.whites_p01
        );

        // Rendered source pins sensor_white and max to 0 and flags `rendered = true`.
        let m_ren = measure(&make(
            64,
            64,
            vec![[0.2; 3]; 64 * 64],
            rawmakase_model::camera_data::Source::Rendered,
        ));
        assert!(m_ren.rendered && m_ren.sensor_white == 0. && m_ren.max == 0.);
    }

    #[test]
    fn kth_par_matches_select_nth() {
        let vals: Vec<f32> = (0..50_000)
            .map(|i| {
                let x = ((i as u32).wrapping_mul(2_654_435_761) >> 8) as f32 / 16_777_216.0;
                (x - 0.3) * 10.0
            })
            .collect();
        for &k in &[0usize, 1, 49, 500, 1234] {
            let mut copy = vals.clone();
            let expected_lo = *copy.select_nth_unstable_by(k, f32::total_cmp).1;
            let actual_lo = kth_smallest_par(vals.len(), k, |i| vals[i]);
            assert_eq!(actual_lo.to_bits(), expected_lo.to_bits(), "k={k}");

            let hi_idx = vals.len() - 1 - k;
            let mut copy_hi = vals.clone();
            let expected_hi = *copy_hi.select_nth_unstable_by(hi_idx, f32::total_cmp).1;
            let actual_hi = kth_largest_par(vals.len(), k, |i| vals[i]);
            assert_eq!(actual_hi.to_bits(), expected_hi.to_bits(), "k_hi={k}");
        }
    }

    #[test]
    fn shift_cache_separates_sdr_and_hdr_on_shared_map_base() {
        let mut pixels = Vec::with_capacity(64 * 64);
        for y in 0..64u32 {
            for x in 0..64u32 {
                let u = x as f32 / 63.;
                let v = y as f32 / 63.;
                let val = 0.01 + 0.85 * (u * 0.6 + v * 0.4);
                pixels.push([val, val * 0.95, val * 0.9]);
            }
        }
        let metadata = Metadata {
            width: 64,
            height: 64,
            source: rawmakase_model::camera_data::Source::Rendered,
            wb: [1., 1., 1.],
            matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            ..Default::default()
        };
        let image = Arc::new(CameraImage {
            width: 64,
            height: 64,
            pixels: pixels.into(),
            metadata,
            recovered: Default::default(),
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        });
        let measures = Arc::new(crate::develop::stage_cache::MeasuresCache::default());
        let mut sdr = Recipe {
            shadows: 0.8,
            highlights: -0.8,
            ..Recipe::default()
        };
        let mut hdr = sdr.clone();
        hdr.hdr.enabled = true;
        sdr.blacks = 0.2;
        hdr.blacks = 0.2;

        let cached_source = Source {
            measured: Some(&image),
            measures: Some(&measures),
            ..Source::new(&image)
        };
        let sdr_cam = camera_stage(&image.metadata, &sdr);
        let hdr_cam = camera_stage(&image.metadata, &hdr);
        // Prime cache with SDR, then compute HDR on the shared MapBase.
        let sdr_cached = CurveSet::for_image(cached_source, &sdr, sdr_cam, false);
        let sdr_key = crate::develop::stage_cache::MeasuresKey::new(
            &image,
            cached_source.unretouched,
            cached_source.signed_measured,
            &measure_recipe(cached_source, &sdr),
            sdr_cam,
        );
        let hdr_key = crate::develop::stage_cache::MeasuresKey::new(
            &image,
            cached_source.unretouched,
            cached_source.signed_measured,
            &measure_recipe(cached_source, &hdr),
            hdr_cam,
        );
        assert!(
            sdr_key == hdr_key,
            "SDR and HDR renders must share the same MeasuresKey and MapBase"
        );
        let sdr_measured = measures
            .lock()
            .unwrap()
            .get(&sdr_key)
            .expect("SDR render must populate MeasuresCache");
        assert!(
            sdr_measured.as_shot_measures.is_none(),
            "ordinary rendered files must not retain the as-shot camera buffer"
        );
        let sdr_map =
            sdr_measured.map_base(sdr.exposure, || unreachable!("MapBase already cached"));
        let hdr_cached = CurveSet::for_image(cached_source, &hdr, hdr_cam, false);
        let hdr_measured = measures
            .lock()
            .unwrap()
            .get(&hdr_key)
            .expect("HDR render must hit the same MeasuresCache entry");
        let hdr_map =
            hdr_measured.map_base(hdr.exposure, || unreachable!("MapBase already cached"));
        assert!(
            Arc::ptr_eq(&sdr_map, &hdr_map),
            "SDR and HDR renders must share the same MapBase instance"
        );
        let hdr_fresh = CurveSet::for_image(Source::new(&image), &hdr, hdr_cam, false);
        assert_ne!(
            sdr_cached.scene.global, hdr_fresh.scene.global,
            "fixture must produce distinct SDR and HDR global curves so a cache collision would fail"
        );
        assert_eq!(
            hdr_cached.scene.global, hdr_fresh.scene.global,
            "HDR shift_result must not reuse cached SDR pair-blended dark_shift"
        );
    }

    #[test]
    fn as_shot_measures_reuse_matches_fresh_across_white_balance() {
        let mut pixels = Vec::with_capacity(64 * 64);
        for y in 0..64u32 {
            for x in 0..64u32 {
                let u = x as f32 / 63.;
                let v = y as f32 / 63.;
                let r = 0.02 + 0.75 * u;
                let g = 0.02 + 0.65 * (0.5 * u + 0.5 * v);
                let b = 0.02 + 0.55 * v;
                pixels.push([r, g, b]);
            }
        }
        let metadata = Metadata {
            width: 64,
            height: 64,
            source: rawmakase_model::camera_data::Source::Raw,
            wb: [2.0, 1.0, 1.6],
            matrix: [[0.7, -0.1, -0.05], [-0.2, 1.1, 0.05], [0.02, -0.1, 0.85]],
            cam_xyz: [[0.7, -0.1, -0.05], [-0.2, 1.1, 0.05], [0.02, -0.1, 0.85]],
            ..Default::default()
        };
        let profile = Arc::new(
            crate::camera_profiles::CameraProfile::camera_matrix_default(&metadata)
                .expect("default camera profile"),
        );
        assert!(
            profile.as_shot_white_balance(&metadata).is_some(),
            "test profile must provide an as-shot white balance to exercise reuse"
        );
        let image = Arc::new(CameraImage {
            width: 64,
            height: 64,
            pixels: pixels.into(),
            metadata,
            recovered: Default::default(),
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        });
        let measures = Arc::new(crate::develop::stage_cache::MeasuresCache::default());
        let cached_source = Source {
            measured: Some(&image),
            measures: Some(&measures),
            ..Source::new(&image)
        };

        let base = Recipe {
            profile: Some(profile),
            highlights: -0.6,
            shadows: 0.4,
            temperature: 5200.,
            tint: 0.,
            ..Recipe::default()
        };
        let warm = Recipe {
            temperature: 7400.,
            tint: 25.,
            ..base.clone()
        };
        let cool = Recipe {
            temperature: 3400.,
            tint: -20.,
            ..base.clone()
        };

        let base_cam = camera_stage(&image.metadata, &base);
        let warm_cam = camera_stage(&image.metadata, &warm);
        let cool_cam = camera_stage(&image.metadata, &cool);

        // Prime cache with base WB, then render shifted Temp/Tint through the same cache.
        let _base_curves = CurveSet::for_image(cached_source, &base, base_cam, false);
        let warm_cached = CurveSet::for_image(cached_source, &warm, warm_cam, false);
        let cool_cached = CurveSet::for_image(cached_source, &cool, cool_cam, false);

        // Fresh uncached renders must match the cached as-shot reuse path identically.
        let warm_fresh = CurveSet::for_image(Source::new(&image), &warm, warm_cam, false);
        let cool_fresh = CurveSet::for_image(Source::new(&image), &cool, cool_cam, false);
        assert_eq!(warm_cached.scene.global, warm_fresh.scene.global);
        assert_eq!(cool_cached.scene.global, cool_fresh.scene.global);

        // Verify the cached entries actually shared the same Arc<Vec<[f32; 3]>> camera buffer.
        let base_mr = measure_recipe(cached_source, &base);
        let warm_mr = measure_recipe(cached_source, &warm);
        let base_key = crate::develop::stage_cache::MeasuresKey::new(
            &image,
            cached_source.unretouched,
            cached_source.signed_measured,
            &base_mr,
            base_cam,
        );
        let warm_key = crate::develop::stage_cache::MeasuresKey::new(
            &image,
            cached_source.unretouched,
            cached_source.signed_measured,
            &warm_mr,
            warm_cam,
        );
        assert!(base_key.as_shot_same(&warm_key));
        let mut guard = measures.lock().unwrap();
        let base_as_shot = guard
            .get(&base_key)
            .and_then(|m| m.as_shot_measures.clone())
            .expect("base entry must retain as-shot measures");
        let warm_as_shot = guard
            .get(&warm_key)
            .and_then(|m| m.as_shot_measures.clone())
            .expect("warm entry must retain as-shot measures");
        assert!(
            Arc::ptr_eq(&base_as_shot.camera, &warm_as_shot.camera),
            "Temp/Tint edit must reuse the cached as-shot camera buffer"
        );
    }

    /// When a photo's as-shot `Metadata::wb` has a channel below 1 (such as a
    /// Sony YCbCr small RAW or linear raw DNG), `as_shot_stage` applies the
    /// same DNG SDK scale as `Recipe::reset_white_balance` so `PhotoMeasures`
    /// (`max`, `sensor_white`, and `whites_p99`) stay in one exposure frame.
    #[test]
    fn as_shot_measures_share_the_dng_sdk_scale_when_wb_has_channel_below_one() {
        let mut metadata = Metadata {
            width: 32,
            height: 32,
            source: rawmakase_model::camera_data::Source::Raw,
            wb: [1.5, 1.0, 0.5],
            dng_analog_balance: Some([1.8, 1.0, 2.2]),
            matrix: [[0.7, -0.1, -0.05], [-0.2, 1.1, 0.05], [0.02, -0.1, 0.85]],
            cam_xyz: [[0.7, -0.1, -0.05], [-0.2, 1.1, 0.05], [0.02, -0.1, 0.85]],
            ..Default::default()
        };
        let profile = Arc::new(
            crate::camera_profiles::CameraProfile::camera_matrix_default(&metadata)
                .expect("default camera profile"),
        );
        metadata.daylight_wb = [1.5, 1.0, 0.5];
        let image = Arc::new(CameraImage {
            width: 32,
            height: 32,
            pixels: vec![[0.4, 0.4, 0.4]; 32 * 32].into(),
            metadata,
            recovered: Default::default(),
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        });
        let mut r = Recipe {
            profile: Some(profile),
            ..Recipe::default()
        };
        r.reset_white_balance(&image.metadata);
        assert!(
            (r.wb[0] - 2.).abs() < 1e-5,
            "expected 1/0.5 = 2.0 scale, got {:?}",
            r.wb
        );

        let cam = camera_stage(&image.metadata, &r);
        let (pm, _) = photo_measures_with(Source::new(&image), &r, cam, None);
        // `PhotoMeasures` stores luminances in log2 stops: on a flat field at
        // As Shot, `max` (from `as_shot_stage`) and `whites_p99` (from `base`
        // with `r.wb`) must agree instead of differing by `log2(1 / min(m.wb)) = 1.0 EV`.
        assert!(
            (pm.max - pm.whites_p99).abs() < 1e-2,
            "max {} vs whites_p99 {} (sensor_white {})",
            pm.max,
            pm.whites_p99,
            pm.sensor_white,
        );
        // `sensor_white` is luminance of `[max(m.wb); 3]` scaled by `r.wb`:
        // on a flat field `[0.4; 3]`, `sensor_white - max == log2(1.5 / 0.4)`.
        let expected_stops = (1.5f32 / 0.4).log2();
        let stops = pm.sensor_white - pm.max;
        assert!(
            (stops - expected_stops).abs() < 1e-2,
            "sensor_white - max = {stops} EV vs expected {expected_stops} EV"
        );
    }
}
