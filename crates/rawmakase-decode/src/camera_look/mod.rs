//! Camera Look (fitted): a profile fitted to one photo's embedded JPEG, the maker's
//! in-camera rendering (docs/lightroom-profiles.md#camera-look-fitted).
//!
//! The photo is rendered small (192 pixels on the long edge, from stages four
//! times that reduced in boxes) at its default crop and orientation, with the
//! camera's built-in lens corrections, which its JPEG has, and no others. The
//! preview is reduced to the same pixels, aligned, and masked where it can't be
//! learned from ([`pairs`]). A third of the photo, in whole tiles, is held out.
//!
//! - With a usable color matrix, a look over RAWmakase Standard is fitted from
//!   the scene tone stage's output ([`solve`]).
//! - Without one (or for the no-matrix trial, `FitInputs::drop_matrix`), a forward
//!   matrix is fitted first, from the camera input stage (before highlight
//!   reconstruction), and the look over it.
//!
//! A look is used only when its full render beats the baseline on the held-out
//! tiles ([`gate`]): a color look, else one of the curve alone, else none. The
//! look that is used is then fitted again to every pair, the held-out ones too.
//! Fitting is deterministic; nothing here reads or writes the catalog or a cache.
use rawmakase_cancel::Cancel;
pub mod cache;
#[cfg(test)]
mod film_looks_fit;
mod gate;
mod pairs;
mod solve;

pub use gate::Scores;
pub use pairs::Alignment;
use rawmakase_engine::develop;
use rawmakase_model::{
    camera_data::{Decode, Metadata},
    camera_profiles::{CameraProfile, PRO_TO_RGB, fitted},
    color::{mul, srgb_decode, srgb_encode},
    model::recipe::Recipe,
};
use serde::Serialize;
use std::{
    path::Path,
    sync::{Arc, Condvar, Mutex},
};

type Rgb = [f32; 3];

/// The fit's version: part of a fit cache's key, raised whenever what a fit makes
/// of a photo changes.
// 9: RAWmakase Standard clamps negative linear ProPhoto channels toward achromatic,
//    which changes the scene colors a fit over it sees for out-of-gamut pixels.
// 10: measured highlight recovery changes the scene colors and score renders.
// 11: keep measured highlight recovery monotonic.
pub const FIT_VERSION: u32 = 11;
/// The proxy's long edge, and how much larger its renders are.
const PROXY_EDGE: u32 = 192;
const RENDER_FACTOR: u32 = 4;
/// Linear ProPhoto RGB to XYZ D50.
const PRO_TO_XYZ: [[f32; 3]; 3] = [
    [0.797_674_9, 0.135_191_7, 0.031_353_4],
    [0.288_040_2, 0.711_874_1, 0.000_085_7],
    [0., 0., 0.825_210],
];

/// What a fit is asked to do.
#[derive(Clone, Copy, Debug, Default)]
pub struct FitInputs {
    /// Fit a matrix even for a camera that has one, as for a camera without (the
    /// no-matrix trial); its own then only serves for comparison.
    pub drop_matrix: bool,
}

/// Which look a fit settled on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Colour,
    ToneOnly,
    Monochrome,
}

/// A look a fit tried, how it scored on the held-out tiles, and why it was not
/// used, if it was not.
#[derive(Clone, Debug, Serialize)]
pub struct Candidate {
    pub kind: Kind,
    pub scores: Scores,
    pub refused: Option<String>,
}

/// What a fit measured, used or refused: for `rawmakase fit-look --report`.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Report {
    pub camera: String,
    pub matrix_source: String,
    pub preview: [u32; 2],
    pub space: &'static str,
    /// The preview was cut to the photo's aspect ratio (an in-camera crop).
    pub preview_cut: bool,
    pub alignment: Alignment,
    pub fit_pairs: usize,
    pub holdout_pairs: usize,
    /// The share of held-out pairs in color.
    pub coloured: f32,
    pub monochrome: bool,
    /// The render the look replaces: RAWmakase Standard, else no profile.
    pub baseline: Scores,
    pub candidates: Vec<Candidate>,
    /// The fitted color look and an unconstrained reference fit (the look plus a
    /// free 3D correction), both applied to the scene tone stage's output directly:
    /// what the look's representation loses.
    pub direct: Option<Direct>,
    /// The no-matrix trial: the fitted matrix base alone, and how far the fitted
    /// matrix's color is from the camera's own matrix's on the fitted pixels.
    pub trial: Option<Trial>,
    pub kind: Option<Kind>,
    pub refusal: Option<String>,
    pub seconds: f32,
    /// What the base's grey was tinted by to match the camera's.
    pub grey_gains: Option<[f32; 3]>,
}
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct Direct {
    pub fitted: Scores,
    pub unconstrained: Scores,
}
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct Trial {
    pub base_only: Scores,
    pub matrix_de00: f32,
}

/// A fitted profile and what was measured.
pub struct Fitted {
    pub profile: CameraProfile,
    pub report: Report,
}

/// Why a photo gets no fitted look.
#[derive(Debug)]
pub struct Refusal {
    pub reason: String,
    pub report: Option<Box<Report>>,
    pub alignment: Option<Alignment>,
}
fn refuse(reason: impl Into<String>) -> Refusal {
    Refusal {
        reason: reason.into(),
        report: None,
        alignment: None,
    }
}

/// The settings every pairing and gate render uses, whatever the user's defaults:
/// Adobe Default with `profile`, white balance as shot, the camera's built-in lens
/// correction and no lens profile.
fn pairing_recipe(m: &Metadata, profile: Option<CameraProfile>) -> Recipe {
    let mut r = Recipe::with_profiles(m, &[]);
    r.profile = profile.map(Arc::new);
    r.profile_amount = 1.;
    r.reset_white_balance(m);
    r.lens_profile = false;
    r.lens_builtin = m.lens.is_some();
    r
}

/// The render of `r` at the proxy's size, as linear sRGB: made at the stages' size
/// (`stages`; a pixel or two off it, from the render's whole-pixel crop, is the
/// same picture, see [`pairs::to_size`]) and reduced in the same boxes.
fn full_render(
    im: &rawmakase_model::camera_data::CameraImage,
    r: &Recipe,
    stages: [u32; 2],
    cancel: Cancel<'_>,
) -> Result<Vec<Rgb>, Refusal> {
    let valid = r.checked().map_err(|e| refuse(format!("{e:#}")))?;
    let out = develop::render(im, &valid, PROXY_EDGE * RENDER_FACTOR, cancel)
        .map_err(|e| refuse(format!("{e:#}")))?;
    let linear: Vec<Rgb> = out.pixels.iter().map(|p| p.map(srgb_decode)).collect();
    let sized = pairs::to_size(&linear, [out.width, out.height], stages).ok_or_else(|| {
        refuse(format!(
            "The render is {} × {}, its stages {} × {}",
            out.width, out.height, stages[0], stages[1]
        ))
    })?;
    Ok(pairs::reduce(&sized, stages[0], stages[1]).2)
}

/// `im` with each pixel 1 where the sensor reached 0.99 of its white in any channel
/// (the image is white balanced by `Metadata::wb`), else 0. Sampled through the
/// render's geometry, a sample above 0 touched a clipped pixel, whatever gains the
/// lens correction or a gain map multiply it by.
fn clip_indicator(
    im: &rawmakase_model::camera_data::CameraImage,
) -> rawmakase_model::camera_data::CameraImage {
    let wb = im.metadata.wb.map(|v| v.max(1e-6));
    rawmakase_model::camera_data::CameraImage {
        width: im.width,
        height: im.height,
        recovered: Default::default(),
        pixels: im
            .pixels
            .iter()
            .map(|p| [f32::from(u8::from((0..3).any(|c| p[c] / wb[c] >= 0.99))); 3])
            .collect(),
        metadata: im.metadata.clone(),
        fast: im.fast,
        scale_factor: im.scale_factor,
        scale_clipped: im.scale_clipped,
        hdr: Default::default(),
        infrared: Default::default(),
    }
}

/// A refusal once `cancel` is set: the fit's caller no longer wants it.
fn stopped(cancel: Cancel<'_>) -> Result<(), Refusal> {
    match cancel.is_cancelled() {
        true => Err(refuse("Fitting cancelled")),
        false => Ok(()),
    }
}

/// The stage `stage` of `r` at the proxy's size.
fn stage(
    im: &rawmakase_model::camera_data::CameraImage,
    r: &Recipe,
    stage: develop::quality::Stage,
    cancel: Cancel<'_>,
) -> Result<rawmakase_model::rendered::Rendered, Refusal> {
    develop::quality::render_stage_sized(im, r, stage, PROXY_EDGE * RENDER_FACTOR, cancel)
        .map_err(|e| refuse(format!("{e:#}")))
}

/// `profiles`, the photo's listed profiles, with Camera Look (fitted) added when
/// it is the photo's default: a photo without color data
/// (`fitted::Eligibility::Absent`) whose fit is accepted. From the fit cache when
/// it holds the file's result, else fitted now and stored (a failure to store is
/// logged, the fit still used). Any other photo's list is returned as it is, at the
/// cost of looking at its metadata. `Recipe::with_profile_preference` takes the
/// fitted look only when nothing else applies, so the raw defaults, Reset,
/// previews and exports all start from it alike.
/// A fit stopped by `cancel` is neither used nor stored.
pub fn with_default(
    path: &Path,
    lenses: &crate::photo::LensProfiles,
    fits: &cache::FitCache,
    m: &Metadata,
    mut profiles: Vec<Arc<CameraProfile>>,
    cancel: Cancel<'_>,
) -> Vec<Arc<CameraProfile>> {
    if fitted::eligibility(m, &profiles) != fitted::Eligibility::Absent {
        return profiles;
    }
    if let Some(p) = default_profile(path, lenses, m, fits, cancel) {
        profiles.push(Arc::new(p));
    }
    profiles
}

/// The default fit of an `Absent` photo, through the fit cache `fits`.
fn default_profile(
    path: &Path,
    lenses: &crate::photo::LensProfiles,
    m: &Metadata,
    fits: &cache::FitCache,
    cancel: Cancel<'_>,
) -> Option<CameraProfile> {
    let key = fits.key(path).ok()?;
    let cached = || fits.dir().and_then(|dir| cache::load(dir, &key, m));
    if let Some(result) = cached() {
        return result.ok();
    }
    // One fit of a file at a time where waiting is safe: another caller's is
    // waited for, and its result read from the cache (see `claim`).
    let _turn = claim(&key, cancel)?;
    if let Some(result) = cached() {
        return result.ok();
    }
    // A fit that panics must not stop the photo opening: it starts from what it
    // would have without one, and is tried again next time.
    let fitted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        fit(path, lenses, &FitInputs::default(), cancel)
    }));
    let Ok(fitted) = fitted else {
        eprintln!(
            "Camera Look (fitted): fitting {} stopped unexpectedly",
            path.display()
        );
        return None;
    };
    let result = fitted.map(|f| f.profile).map_err(|e| e.reason);
    // A file replaced or changed while it was fitted: the result may be of either
    // file, so it is neither used nor stored.
    if cancel.is_cancelled() || fits.key(path).ok().as_ref() != Some(&key) {
        return None;
    }
    if let Some(dir) = fits.dir()
        && let Err(e) = cache::store(dir, &key, &result)
    {
        eprintln!(
            "Camera Look (fitted): the fit of {} isn't cached: {e:#}",
            path.display()
        );
    }
    result.ok()
}

/// The files being fitted, by fit key, and a wake-up for each fit that ends.
static FITTING: (Mutex<Vec<cache::FitKey>>, Condvar) = (Mutex::new(Vec::new()), Condvar::new());
/// The fit of a file, claimed by one caller until dropped.
struct Claim(cache::FitKey);
/// What claiming a file's fit came to.
enum Turn {
    /// This caller fits the file; others wait for it.
    #[allow(dead_code)]
    Mine(Claim),
    /// Another caller is fitting it and this one may not wait: it fits the
    /// file too.
    Theirs,
}
impl Drop for Claim {
    fn drop(&mut self) {
        let mut fitting = FITTING.0.lock().unwrap_or_else(|e| e.into_inner());
        fitting.retain(|key| *key != self.0);
        FITTING.1.notify_all();
    }
}
/// Claims the fit of `key`, waiting while another caller fits the same file;
/// `None` once `cancel` is set, also when the key comes free: both jobs are
/// often cancelled together, and a cancelled one must not start a fit.
/// A caller on a Rayon thread never waits ([`Turn::Theirs`]): while a fit waits
/// on its pool's work, a thread running part of that work may take the next job,
/// and if that job waited for the fit, neither would end. Different files that
/// read the same (hard links, copies) can't be told apart before the key, so no
/// rule about which jobs run together could rule that out.
fn claim(key: &cache::FitKey, cancel: Cancel<'_>) -> Option<Turn> {
    let may_wait = rayon::current_thread_index().is_none();
    let mut fitting = FITTING.0.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        if cancel.is_cancelled() {
            return None;
        }
        if !fitting.contains(key) {
            break;
        }
        if !may_wait {
            return Some(Turn::Theirs);
        }
        // Bounded, so a cancel is seen without the fit ending.
        fitting = FITTING
            .1
            .wait_timeout(fitting, std::time::Duration::from_millis(50))
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
    fitting.push(key.clone());
    Some(Turn::Mine(Claim(key.clone())))
}

/// The camera's embedded JPEG of a photo, upright, as sRGB, and the look the camera
/// names for it.
pub struct CameraPreview {
    pub image: image::RgbImage,
    pub look: Option<String>,
}

/// The [`CameraPreview`] of the photo at `path`: converted from the color space the
/// file states; one that states none is taken to be sRGB already.
pub fn preview_srgb(
    path: &Path,
    lenses: &crate::photo::LensProfiles,
) -> anyhow::Result<CameraPreview> {
    let mut raw = crate::photo::open(path, lenses)?;
    let look = raw.metadata.camera_look.clone();
    let image = crate::raw::thumbnail(&mut raw)?;
    let image = match pairs::preview_pro(path, &mut raw, &image) {
        Some(pro) => {
            let bytes = pro
                .iter()
                .flat_map(|q| {
                    mul(PRO_TO_RGB, *q).map(|v| (srgb_encode(v.clamp(0., 1.)) * 255. + 0.5) as u8)
                })
                .collect();
            image::RgbImage::from_raw(image.width(), image.height(), bytes)
                .ok_or_else(|| anyhow::anyhow!("The preview's pixels don't fit its size"))?
        }
        None => image,
    };
    Ok(CameraPreview { image, look })
}

/// A fitted look beside what it was fitted to, for `rawmakase fit-look --dump`: the
/// renders through the fit's own recipe, and the camera's JPEG lined up on them.
/// Encoded sRGB, except `scene`.
pub struct Comparison {
    pub width: u32,
    pub height: u32,
    pub fitted: Vec<Rgb>,
    /// The render the look replaces: RAWmakase Standard, else no profile.
    pub baseline: Vec<Rgb>,
    /// NaN outside the JPEG.
    pub jpeg: Vec<Rgb>,
    /// What the look's table receives: the scene tone stage's linear ProPhoto RGB.
    pub scene: Vec<Rgb>,
}

/// The [`Comparison`] of the photo at `path` and its fit, at `edge` pixels on the long
/// edge or the JPEG's, if that is smaller.
pub fn compare(
    path: &Path,
    lenses: &crate::photo::LensProfiles,
    fitted: &Fitted,
    edge: u32,
) -> anyhow::Result<Comparison> {
    let cancel = Cancel::NEVER;
    let mut raw = crate::photo::open(path, lenses)?;
    let m = raw.metadata.clone();
    let preview = pairs::preview(path, &mut raw).map_err(|e| anyhow::anyhow!(e.reason))?;
    let edge = edge.min(preview.width.max(preview.height));
    let im = raw.develop(Decode::Half, cancel)?;
    let render = |profile: Option<CameraProfile>| {
        let recipe = pairing_recipe(&m, profile);
        develop::render(&im, &recipe.checked()?, edge, cancel)
    };
    let look = render(Some(fitted.profile.clone()))?;
    let baseline = render(fitted::standard_base(&m))?;
    let (width, height) = (look.width, look.height);
    let scene = develop::quality::render_stage_sized(
        &im,
        &pairing_recipe(&m, Some(fitted::base_of(&fitted.profile))),
        develop::quality::Stage::SceneOutput,
        edge,
        cancel,
    )?;
    anyhow::ensure!(
        [baseline.width, baseline.height] == [width, height]
            && [scene.width, scene.height] == [width, height],
        "The renders differ in size"
    );
    let (preview, _) = pairs::to_aspect(preview, width, height);
    let sampled = pairs::sample_aligned(&preview, [width, height], &fitted.report.alignment);
    let jpeg = sampled
        .iter()
        .map(|p| mul(PRO_TO_RGB, *p).map(|v| srgb_encode(v.clamp(0., 1.))))
        .zip(&sampled)
        .map(|(e, p)| if p[0].is_nan() { [f32::NAN; 3] } else { e })
        .collect();
    Ok(Comparison {
        width,
        height,
        fitted: look.pixels,
        baseline: baseline.pixels,
        jpeg,
        scene: scene.pixels,
    })
}

/// Fits a camera look to the photo at `path`, or says why it can't.
pub fn fit(
    path: &Path,
    lenses: &crate::photo::LensProfiles,
    inputs: &FitInputs,
    cancel: Cancel<'_>,
) -> Result<Fitted, Refusal> {
    let start = std::time::Instant::now();
    let mut raw = crate::photo::open(path, lenses).map_err(|e| refuse(format!("{e:#}")))?;
    let m = raw.metadata.clone();
    let mut report = Report {
        camera: format!("{} {}", m.make, m.model),
        matrix_source: format!("{:?}", m.matrix_source),
        ..Default::default()
    };
    let with_report = |mut e: Refusal, report: &Report| {
        let mut report = report.clone();
        report.refusal = Some(e.reason.clone());
        if let Some(a) = e.alignment {
            report.alignment = a;
        }
        report.seconds = start.elapsed().as_secs_f32();
        e.report = Some(Box::new(report));
        e
    };
    let preview = pairs::preview(path, &mut raw).map_err(|e| with_report(e, &report))?;
    report.preview = [preview.width, preview.height];
    report.space = preview.space;
    let im = raw
        .develop(Decode::Half, cancel)
        .map_err(|e| with_report(refuse(format!("{e:#}")), &report))?;
    let known = fitted::standard_base(&m);
    let result = fit_pairs(&im, &m, preview, known, inputs, cancel, &mut report);
    report.seconds = start.elapsed().as_secs_f32();
    match result {
        Ok(profile) => Ok(Fitted { profile, report }),
        Err(e) => Err(with_report(e, &report)),
    }
}

fn fit_pairs(
    im: &rawmakase_model::camera_data::CameraImage,
    m: &Metadata,
    preview: pairs::Preview,
    known: Option<CameraProfile>,
    inputs: &FitInputs,
    cancel: Cancel<'_>,
    report: &mut Report,
) -> Result<CameraProfile, Refusal> {
    use develop::quality::Stage;
    let neutral = pairing_recipe(m, None);
    let camera = stage(im, &neutral, Stage::CameraInput, cancel)?;
    let clipped = stage(&clip_indicator(im), &neutral, Stage::CameraInput, cancel)?;
    let proxy = pairs::proxy(&camera, &clipped);
    let (preview, cut) = pairs::to_aspect(preview, proxy.width, proxy.height);
    report.preview_cut = cut;
    let (sampled, alignment) = pairs::align(
        &preview,
        &proxy,
        known.is_none() || inputs.drop_matrix,
        cancel,
    )?;
    report.alignment = alignment;
    let (w, h) = (proxy.width, proxy.height);
    let usable = pairs::usable(&proxy, &sampled);
    let held = pairs::holdout(w, h);
    let target = sampled.pro;
    let fitting: Vec<bool> = usable.iter().zip(&held).map(|(u, h)| *u && !h).collect();
    let testing: Vec<bool> = usable.iter().zip(&held).map(|(u, h)| *u && *h).collect();
    report.fit_pairs = fitting.iter().filter(|v| **v).count();
    report.holdout_pairs = testing.iter().filter(|v| **v).count();
    let target_srgb: Vec<Rgb> = target.iter().map(|p| mul(PRO_TO_RGB, *p)).collect();
    report.coloured = gate::coloured(&target_srgb, &testing);
    report.monochrome = pairs::monochrome(&target, &usable);
    if report.fit_pairs < 256 {
        return Err(refuse(format!("Only {} pairs to fit", report.fit_pairs)));
    }
    let pick = |v: &[Rgb], mask: &[bool]| -> Vec<Rgb> {
        v.iter()
            .zip(mask)
            .filter(|(_, m)| **m)
            .map(|(p, _)| *p)
            .collect()
    };
    let fit_target = pick(&target, &fitting);
    // The base: the camera's matrix, else one fitted from the camera input stage.
    let (base, fitted_matrix) = match known.clone().filter(|_| !inputs.drop_matrix) {
        Some(base) => (base, false),
        None => {
            let xyz: Vec<Rgb> = fit_target.iter().map(|p| mul(PRO_TO_XYZ, *p)).collect();
            let forward =
                solve::forward_matrix(&pick(&proxy.camera, &fitting), &xyz).map_err(refuse)?;
            let base = fitted::matrix_base(m, forward).map_err(|e| refuse(format!("{e:#}")))?;
            (base, true)
        }
    };
    let scene_of = |base: &CameraProfile| -> Result<Vec<Rgb>, Refusal> {
        let rendered = stage(
            im,
            &pairing_recipe(m, Some(base.clone())),
            Stage::SceneOutput,
            cancel,
        )?;
        let (sw, sh, scene) = pairs::reduce(&rendered.pixels, rendered.width, rendered.height);
        if [sw, sh] != [w, h] {
            return Err(refuse("The photo's stages differ in size"));
        }
        Ok(scene)
    };
    let mut scene = scene_of(&base)?;
    // The camera's grey, which a look's table can't move, is the base's to match.
    let mut base = base;
    if let Some(gains) = solve::grey_gains(&pick(&scene, &fitting), &fit_target) {
        base = fitted::with_grey_gains(&base, gains);
        scene = scene_of(&base)?;
        report.grey_gains = Some(gains);
    }
    // Renders judge a look at the proxy's size: a small copy serves, at a fraction of
    // the half-size photo's cost.
    let small =
        develop::quality::healed_preview(im, &neutral, PROXY_EDGE * RENDER_FACTOR * 2, cancel)
            .map_err(|e| refuse(format!("{e:#}")))?;
    let stages = [camera.width, camera.height];
    let baseline = full_render(&small, &pairing_recipe(m, known.clone()), stages, cancel)?;
    report.baseline = gate::score(&baseline, &target_srgb, &testing, w, h);
    if fitted_matrix {
        let base_only = full_render(
            &small,
            &pairing_recipe(m, Some(base.clone())),
            stages,
            cancel,
        )?;
        let matrix_de00 = known.as_ref().map_or(0., |k| {
            matrix_distance(k, &base, &pick(&proxy.camera, &fitting))
        });
        report.trial = Some(Trial {
            base_only: gate::score(&base_only, &target_srgb, &testing, w, h),
            matrix_de00,
        });
    }
    stopped(cancel)?;
    let fit_scene = pick(&scene, &fitting);
    let kinds: &[Kind] = if report.monochrome {
        &[Kind::Monochrome]
    } else {
        &[Kind::Colour, Kind::ToneOnly]
    };
    // The look of `kind` over the base that takes `scene` to `target`.
    let look_of = |kind: Kind, scene: &[Rgb], target: &[Rgb]| {
        let mut look = match kind {
            Kind::Colour => solve::colour_look(&base, scene, target),
            Kind::ToneOnly => solve::tone_look(&base, scene, target),
            Kind::Monochrome => solve::monochrome_look(scene, target),
        };
        look.camera_look = m.camera_look.clone();
        fitted::with_look(&base, &look).map_err(|e| refuse(format!("{e:#}")))
    };
    let mut chosen = None;
    stopped(cancel)?;
    // The tone-only look is the fallback: only a refused color look needs it fitted
    // and rendered.
    for &kind in kinds {
        stopped(cancel)?;
        let profile = look_of(kind, &fit_scene, &fit_target)?;
        let render = full_render(
            &small,
            &pairing_recipe(m, Some(profile.clone())),
            stages,
            cancel,
        )?;
        let scores = gate::score(&render, &target_srgb, &testing, w, h);
        let refused = match kind {
            Kind::Colour => gate::colour_refusal(&scores, &report.baseline, report.coloured),
            Kind::ToneOnly | Kind::Monochrome => gate::tone_refusal(&scores, &report.baseline),
        };
        if kind == Kind::Colour && !cancel.is_cancelled() {
            report.direct = Some(direct(
                &profile,
                &scene,
                &target_srgb,
                &fitting,
                &testing,
                w,
                h,
            ));
        }
        let accepted = refused.is_none();
        report.candidates.push(Candidate {
            kind,
            scores,
            refused,
        });
        if accepted {
            report.kind = Some(kind);
            // The held-out third has judged the look; the one used learns from it
            // too. A small face may lie whole in a held-out tile, and its colors
            // would otherwise be guessed from the rest of the photo's.
            stopped(cancel)?;
            chosen = Some(look_of(
                kind,
                &pick(&scene, &usable),
                &pick(&target, &usable),
            )?);
            break;
        }
    }
    chosen.ok_or_else(|| {
        let why = report
            .candidates
            .iter()
            .filter_map(|c| c.refused.clone())
            .collect::<Vec<_>>()
            .join("; ");
        refuse(format!("No fitted look beats the baseline: {why}"))
    })
}

/// The fitted color look and the unconstrained reference fit, each on the scene
/// stage's output directly, scored on the held-out pixels.
fn direct(
    profile: &CameraProfile,
    scene: &[Rgb],
    target_srgb: &[Rgb],
    fitting: &[bool],
    testing: &[bool],
    w: u32,
    h: u32,
) -> Direct {
    let fitted: Vec<Rgb> = scene.iter().map(|s| profile.finish(*s)).collect();
    let (fs, ft): (Vec<Rgb>, Vec<Rgb>) = scene
        .iter()
        .zip(target_srgb)
        .zip(fitting)
        .filter(|(_, m)| **m)
        .map(|((s, t), _)| (*s, *t))
        .unzip();
    let lattice = solve::Lattice::fit(profile, &fs, &ft);
    let free: Vec<Rgb> = scene.iter().map(|s| lattice.apply(*s)).collect();
    Direct {
        fitted: gate::score(&fitted, target_srgb, testing, w, h),
        unconstrained: gate::score(&free, target_srgb, testing, w, h),
    }
}

/// The mean CIEDE2000 between the colors two profiles' matrices give `camera`
/// (white-balanced camera RGB), at D65.
fn matrix_distance(a: &CameraProfile, b: &CameraProfile, camera: &[Rgb]) -> f32 {
    let (ma, mb) = (a.camera_matrix(6504.), b.camera_matrix(6504.));
    let to_lab = |m, c: Rgb| {
        let srgb = mul(PRO_TO_RGB, mul(m, c)).map(|v| f64::from(v.clamp(0., 1.)));
        crate::color_difference::lab(srgb)
    };
    let total: f64 = camera
        .iter()
        .map(|c| crate::color_difference::delta_e2000(to_lab(ma, *c), to_lab(mb, *c)))
        .sum();
    (total / camera.len().max(1) as f64) as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    fn chart(name: &str) -> std::path::PathBuf {
        std::path::PathBuf::from(format!(
            "{}/../../tests/corpus/charts/{name}.dng",
            env!("CARGO_MANIFEST_DIR")
        ))
    }

    /// Only a photo without color data gets a default fit, through the cache: a
    /// photo with a profile is never fitted, and a photo whose fit is refused (no
    /// preview here) is not fitted again.
    #[test]
    fn only_a_photo_without_colour_data_is_fitted_by_default_and_only_once() {
        let named = chart("synthetic-d65");
        let m = crate::photo::open(&named, &crate::photo::LensProfiles::none())
            .unwrap()
            .metadata;
        let (profiles, _) = rawmakase_model::camera_profiles::ProfileLibrary::none().installed(&m);
        let cancel = AtomicBool::new(false);
        assert_eq!(
            with_default(
                &named,
                &crate::photo::LensProfiles::none(),
                &cache::FitCache::none(),
                &m,
                profiles.clone(),
                Cancel::new(&cancel)
            ),
            profiles
        );
        // The chart with its color tags renamed: no color data at all.
        let dir = tempfile::tempdir().unwrap();
        let mut bytes = std::fs::read(&named).unwrap();
        let first = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
        let count = u16::from_le_bytes(bytes[first..first + 2].try_into().unwrap()) as usize;
        for i in 0..count {
            let at = first + 2 + i * 12;
            let tag = u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap());
            if [50721, 50722, 50938, 50939, 50964, 50965, 50982].contains(&tag) {
                bytes[at..at + 2].copy_from_slice(&(tag + 10000).to_le_bytes());
            }
        }
        let bare = dir.path().join("bare.dng");
        std::fs::write(&bare, &bytes).unwrap();
        let m = crate::photo::open(&bare, &crate::photo::LensProfiles::none())
            .unwrap()
            .metadata;
        assert_eq!(fitted::eligibility(&m, &[]), fitted::Eligibility::Absent);
        let fits = cache::FitCache::under(&dir.path().join("cache"), "test");
        let cache = fits.dir().unwrap().to_path_buf();
        assert!(
            default_profile(
                &bare,
                &crate::photo::LensProfiles::none(),
                &m,
                &fits,
                Cancel::new(&cancel)
            )
            .is_none()
        );
        let key = fits.key(&bare).unwrap();
        assert!(
            matches!(cache::load(&cache, &key, &m), Some(Err(_))),
            "the refusal is kept"
        );
        // Cancelled: nothing used, nothing stored (another file: the cache is keyed
        // by content, so a copy would share the first one's entry).
        let other = dir.path().join("other.dng");
        bytes.push(0);
        std::fs::write(&other, &bytes).unwrap();
        assert!(
            default_profile(
                &other,
                &crate::photo::LensProfiles::none(),
                &m,
                &fits,
                Cancel::new(&AtomicBool::new(true))
            )
            .is_none()
        );
        assert!(cache::load(&cache, &fits.key(&other).unwrap(), &m).is_none());
    }

    /// While a file is fitted, another caller for it waits instead of fitting it
    /// too, gives up once cancelled, and goes on once the first has finished.
    #[test]
    fn a_file_is_fitted_by_one_caller_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.dng");
        std::fs::write(&path, b"one file, fitted once").unwrap();
        let key = cache::FitCache::under(dir.path(), "test")
            .key(&path)
            .unwrap();
        let first = claim(&key, Cancel::NEVER).unwrap();
        // Cancelled while it waits.
        assert!(claim(&key, Cancel::new(&AtomicBool::new(true))).is_none());
        let waiting = std::thread::spawn({
            let key = key.clone();
            move || claim(&key, Cancel::NEVER).is_some()
        });
        std::thread::sleep(std::time::Duration::from_millis(150));
        assert!(
            !waiting.is_finished(),
            "a second fit started beside the first"
        );
        drop(first);
        assert!(waiting.join().unwrap());
        // Released again: the same file is free, but not to a cancelled job,
        // as when the holder and its waiter are cancelled at once.
        assert!(claim(&key, Cancel::new(&AtomicBool::new(true))).is_none());
        assert!(claim(&key, Cancel::NEVER).is_some());
    }

    /// A caller on a Rayon thread doesn't wait for another's fit of the file:
    /// the fit may be waiting for work that thread runs under it.
    #[test]
    fn a_caller_on_a_rayon_thread_never_waits_for_a_fit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("linked.dng");
        std::fs::write(&path, b"one file, two names").unwrap();
        let key = cache::FitCache::under(dir.path(), "test")
            .key(&path)
            .unwrap();
        let held = claim(&key, Cancel::NEVER).unwrap();
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        pool.spawn(move || {
            let turn = claim(&key, Cancel::NEVER);
            tx.send(matches!(turn, Some(Turn::Theirs))).unwrap();
        });
        let theirs = rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("a Rayon thread waited for another caller's fit");
        assert!(theirs);
        drop(held);
    }

    /// A photo whose lens correction brightens the corners: bright but unclipped
    /// samples there are not taken for clipped, and a clipped one still is.
    #[test]
    fn clipping_is_the_sensor_s_whatever_the_lens_gain() {
        use rawmakase_model::camera_data::CameraImage;
        let wb = [2., 1., 1.5];
        let (w, h) = (96u32, 64u32);
        let mut pixels: Vec<Rgb> = vec![[0.6 * wb[0], 0.6, 0.6 * wb[2]]; (w * h) as usize];
        let clipped_at = (h / 2 * w + w / 2) as usize;
        pixels[clipped_at] = [1.0 * wb[0], 0.6, 0.6 * wb[2]];
        let im = CameraImage {
            width: w,
            height: h,
            pixels: pixels.into(),
            metadata: Metadata {
                width: w,
                height: h,
                wb,
                lens: Some(rawmakase_model::optics::LensCorrection {
                    default_on: true,
                    vignetting: Some(rawmakase_model::optics::Radial {
                        knots: vec![0., 1.2],
                        values: vec![1., 3.],
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            },
            recovered: Default::default(),
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        };
        let r = pairing_recipe(&im.metadata, None);
        assert!(r.lens_builtin);
        let cancel = AtomicBool::new(false);
        let at = |stage: &rawmakase_model::rendered::Rendered, x: u32, y: u32| {
            stage.pixels[(y * stage.width + x) as usize]
        };
        let camera = develop::quality::render_stage(
            &im,
            &r,
            develop::quality::Stage::CameraInput,
            Cancel::new(&cancel),
        )
        .unwrap();
        // The corner is brighter than the white once the lens gain is in.
        assert!(at(&camera, 0, 0)[1] > 0.99, "{:?}", at(&camera, 0, 0));
        let clipped = develop::quality::render_stage(
            &clip_indicator(&im),
            &r,
            develop::quality::Stage::CameraInput,
            Cancel::new(&cancel),
        )
        .unwrap();
        assert_eq!(at(&clipped, 0, 0), [0.; 3]);
        assert!(at(&clipped, w / 2, h / 2)[0] > 0.);
    }
}
