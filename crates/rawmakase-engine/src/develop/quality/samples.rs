//! What the panels read from the developed photo: highlights recovered once, retouching applied, and the Point Color and Targeted Adjustment samples.
use super::*;
use crate::develop::recipe::RenderedRecipe;
use rawmakase_cancel::Cancel;

/// The highlight-recovered image, computed once per decoded image. A rendered file's
/// is the file as it is: recovery rebuilds a camera's clipped channels, and a rendered
/// file's bright colors are its rendering, not clipping. It holds the file's
/// buffer with it when the file's pixels are shared ([`Pixels::share`], as
/// `rawmakase_decode`'s `photo::open_source` opens one), else a copy. A RAW's is a
/// second buffer here, where `im` is only borrowed; [`with_recovered`] makes it
/// without one.
///
/// [`Pixels::share`]: crate::camera_data::Pixels::share
pub fn recovered(im: &CameraImage, cancel: Cancel<'_>) -> Result<Arc<CameraImage>> {
    if let Some(recovered) = im.recovered.get() {
        return Ok(recovered.clone());
    }
    let recovered = Arc::new(match im.metadata.is_rendered() {
        true => im.clone(),
        false => recover_highlights(im, cancel)?,
    });
    Ok(im.recovered.get_or_init(|| recovered).clone())
}
/// The image every stage of a render of `r` starts from: the [`recovered`] image,
/// with Infrared Dust Removal's healing when `r` asks for it and the photo has an
/// infrared plane (`retouch::infrared`), which is kept with the recovered image. The
/// same image as [`recovered`]'s otherwise.
pub(crate) fn source_recovered(
    im: &CameraImage,
    r: &Recipe,
    cancel: Cancel<'_>,
) -> Result<Arc<CameraImage>> {
    let recovered = recovered(im, cancel)?;
    let after_ir = develop::retouch::infrared::cleaned(&recovered, &r.infrared_dust, cancel)?;
    let ir_key = develop::retouch::infrared::applies(im, &r.infrared_dust);
    develop::retouch::film_dust::cleaned(&recovered, &after_ir, &r.film_dust, ir_key, cancel)
}
/// The AI Denoise source a render of `r` blends with `im`: `ai` when it is `im`'s
/// ([`develop::AiSource::fits`]), with AI-detected film dust healed on it as on
/// the plain image ([`develop::AiSource::healed`]). Stops with an error once
/// `cancel` is set.
pub(crate) fn ai_source(
    im: &CameraImage,
    r: &Recipe,
    ai: Option<&develop::AiSource>,
    cancel: Cancel<'_>,
) -> Result<Option<develop::AiSource>> {
    ai.filter(|a| a.fits_denoise(im))
        .map(|a| a.healed(im, r, cancel))
        .transpose()
}
/// Makes the image a render of `r` starts from and keeps it with `im`'s recovered
/// image ([`source_recovered`]), healing a scan's dust as `r` asks, so that
/// [`develop::retouch::infrared::source_now`] finds it: for work off the interface's
/// thread that needs it when no render has made it, or another sensitivity's
/// render has replaced it. Stops with an error once `cancel` is set.
pub fn prepare_source(im: &CameraImage, r: &Recipe, cancel: Cancel<'_>) -> Result<()> {
    source_recovered(im, r, cancel).map(drop)
}
/// `im` reduced to `max` as [`develop::preview`] reduces it, from the image a render
/// of `r` starts from: healed by Infrared Dust Removal when `r` asks and `im` has a
/// plane, or by AI Film Dust Removal ([`source_recovered`]), since the reduced copy
/// has no plane to heal from and a dust map fits the photo's own size only. That
/// copy is of the recovered image, so it is its own recovered image: a render of
/// it must not rebuild highlights a second time. Anything else is reduced from
/// `im` itself, recovered later on the copy as before. Stops with an error once
/// `cancel` is set.
pub fn healed_preview(
    im: &CameraImage,
    r: &Recipe,
    max: u32,
    cancel: Cancel<'_>,
) -> Result<CameraImage> {
    let has_dust = develop::retouch::infrared::applies(im, &r.infrared_dust).is_some()
        || develop::retouch::film_dust::applies(im, &r.film_dust).is_some();
    match has_dust {
        // The healed image has no plane, so neither has a copy of it at the photo's
        // own size: it is never healed again.
        true => {
            let mut small = develop::preview(&*source_recovered(im, r, cancel)?, max);
            // One buffer for the copy and its recovered image, as the thumbnails'
            // reduced source keeps them.
            small.pixels.share();
            let _ = small.recovered.set(Arc::new(small.clone()));
            Ok(small)
        }
        false => Ok(develop::preview(im, max)),
    }
}
/// `image` with its highlight-recovered image made, which [`recovered`] then returns,
/// the two holding one buffer between them: for whoever owns a decode before it
/// is shared. Highlights are recovered in the decode's own buffer, which becomes
/// the recovered image's, and the decode keeps the values it had where recovery
/// changed them ([`Pixels::pair_masked`]): every pixel of both images is what
/// [`recovered`] would have made it, for 12 bytes a changed pixel in place of 12
/// bytes a pixel. Stops with an error once `cancel` is set, and only then.
///
/// [`Pixels::pair_masked`]: crate::camera_data::Pixels::pair_masked
pub fn with_recovered(mut image: CameraImage, cancel: Cancel<'_>) -> Result<CameraImage> {
    if image.recovered.get().is_some() {
        return Ok(image);
    }
    if image.metadata.is_rendered() {
        image.pixels.share();
        recovered(&image, cancel)?;
        return Ok(image);
    }
    let mut buffer = std::mem::take(&mut image.pixels).into_vec();
    let (changed, had) = highlights::recover_in_place(&mut buffer, &image, cancel)?;
    let (own, recovered) = crate::camera_data::Pixels::pair_masked(buffer, changed, had)
        .ok_or_else(|| anyhow::anyhow!("Highlight recovery lost count of its pixels"))?;
    image.pixels = own;
    // As `recover_highlights` makes it: a copy of the decode with other pixels.
    let mut twin = image.clone();
    twin.pixels = recovered;
    let _ = image.recovered.set(Arc::new(twin));
    Ok(image)
}
/// The camera image after highlight recovery, AI Denoise's blend and Color and
/// luminance noise reduction, before retouching: what noise reduction made of the photo,
/// for measuring it (`rawmakase denoise --camera-dump`).
pub fn denoised_camera(
    im: &CameraImage,
    r: &Recipe,
    ai: Option<&develop::AiSource>,
    cancel: Cancel<'_>,
) -> Result<Arc<CameraImage>> {
    Ok(retouched(im, r, ai, cancel, None)?.unretouched)
}
/// The retouched photo at full resolution, and the image it was retouched from.
#[derive(Clone)]
pub(crate) struct Retouched {
    /// Recovered, with Color and luminance noise reduction, red eye corrections and spot removal.
    pub(crate) image: Arc<CameraImage>,
    /// `image` without red eye corrections and spot removal, which the photo's darkest
    /// level is measured on (`PhotoMeasures::dark`): a local repair does not move the
    /// whole photo's black. The same image when the recipe has none.
    pub(crate) unretouched: Arc<CameraImage>,
    /// Highlight-recovered image before noise reduction and retouching, keeping signed
    /// below-black demosaiced noise intact for Contrast pivot measurement.
    pub(crate) recovered: Arc<CameraImage>,
    /// Whether lateral CA was already applied before Color noise reduction on `image`.
    pub(crate) ca_applied: bool,
}
/// The recovered image with Color and luminance noise reduction, then the recipe's red
/// eye corrections and spot removal, so those stay within their shapes: from the
/// preview's cache, updated where the operations changed, or built at once (exports).
pub(crate) fn retouched(
    im: &CameraImage,
    r: &Recipe,
    ai: Option<&develop::AiSource>,
    cancel: Cancel<'_>,
    cache: Option<&mut develop::retouch::RetouchCache>,
) -> Result<Retouched> {
    retouched_with_backend(im, r, ai, cancel, cache, None, false)
}
/// As [`retouched`], using `backend`'s shared GPU pyramid runner for Color and luminance
/// noise reduction when available and within device limits.
pub(crate) fn retouched_with_backend(
    im: &CameraImage,
    r: &Recipe,
    ai: Option<&develop::AiSource>,
    cancel: Cancel<'_>,
    cache: Option<&mut develop::retouch::RetouchCache>,
    backend: Option<&mut develop::preview_renderer::Backend>,
    keep_resident: bool,
) -> Result<Retouched> {
    let (im, ai) = crate::develop::effective_base(im, r, ai);
    if r.lens_ca {
        crate::lens::auto_ca::prime(im);
    }
    let recovered = source_recovered(im, r, cancel)?;
    let ops = develop::retouch::Retouching::of(r);
    let denoise = r.denoise_for(&recovered, ai_source(im, r, ai, cancel)?.as_ref());
    let ca_applied = denoise
        .as_ref()
        .is_some_and(develop::recipe::Denoise::applies_ca);
    let (base, image) = match cache {
        Some(cache) => {
            let base = cache.denoised_with(
                &recovered,
                denoise,
                keep_resident && ops.is_empty(),
                cancel,
                backend,
            )?;
            let image = cache.get(&base, ops, cancel)?;
            (base, image)
        }
        None => {
            let base = match denoise {
                Some(d) => {
                    d.apply_with(&recovered, cancel, |base, chroma, chromatic, luminance| {
                        let b = backend?;
                        if !b.gpu.as_ref().is_some_and(|gpu| gpu.fits_pyramid(base)) {
                            return None;
                        }
                        b.run_pyramid(cancel, |gpu| {
                            gpu.denoise(base, chroma, chromatic, luminance, cancel)
                        })
                    })?
                }
                None => recovered.clone(),
            };
            let image = match ops.is_empty() {
                true => base.clone(),
                false => Arc::new(develop::retouch::apply(&base, ops)?),
            };
            (base, image)
        }
    };
    Ok(Retouched {
        image,
        unretouched: base,
        recovered,
        ca_applied,
    })
}
/// Point Color's dropper at (`u`, `v`) of the shown photo: the color Point Color sees
/// there, averaged over 5×5 output pixels, rendered as the photo is (lens corrections,
/// retouching, masks and the swatches already there included), as a swatch's
/// `source`: HSV of linear ProPhoto RGB with the hue in sixths of a turn.
pub fn point_color_pick(
    im: &CameraImage,
    r: &Recipe,
    u: f32,
    v: f32,
    cancel: Cancel<'_>,
) -> Result<[f32; 3]> {
    let output = develop::pipeline::PixelOutput::PointColor;
    let [mean] = stage_means(im, r, u, v, [output], false, cancel)?;
    Ok(swatch_source(mean))
}
/// As [`point_color_pick`], for the dropper of mask `index`'s own Point Color: the color
/// a new swatch of that mask sees there, after the photo's swatches, the masks' before
/// it and the ones it already has. Those count in full wherever it is taken, as the
/// mask's weight blends their result in afterwards.
pub fn mask_point_color_pick(
    im: &CameraImage,
    r: &Recipe,
    index: usize,
    u: f32,
    v: f32,
    cancel: Cancel<'_>,
) -> Result<[f32; 3]> {
    let mut before = r.clone();
    for mask in before.masks.iter_mut().skip(index) {
        mask.point_colors.clear();
    }
    let output = develop::pipeline::PixelOutput::MaskPointColor;
    let [mean] = stage_means(im, &before, u, v, [output], false, cancel)?;
    let own = r
        .masks
        .get(index)
        .and_then(develop::point_color::PointColors::for_mask);
    Ok(swatch_source(own.map_or(mean, |p| p.apply_prophoto(mean))))
}
/// Linear ProPhoto RGB as a swatch's `source`.
fn swatch_source(pro: [f32; 3]) -> [f32; 3] {
    let [h, s, v] = crate::color::hsv::rgb_to_hsv(pro.map(|v| v.max(0.)));
    [
        (h / std::f32::consts::TAU * 6.).rem_euclid(6.),
        s.clamp(0., 1.),
        v.clamp(0., 1.),
    ]
}
/// The Targeted Adjustment Tool at (`u`, `v`) of the shown photo: what the tone
/// curve, the color mixer and the black & white mix see there, averaged over 5×5
/// output pixels and rendered as the photo is.
pub fn targeted_sample(
    im: &CameraImage,
    r: &Recipe,
    u: f32,
    v: f32,
    cancel: Cancel<'_>,
) -> Result<develop::targeted::TargetSample> {
    use develop::pipeline::PixelOutput;
    let color = [PixelOutput::MixerInput, PixelOutput::ColorInput];
    let top = r.curve_top(Some(&im.metadata));
    let (tone, [mixer, color]) = if top > 1. {
        // The curves' own input in HDR; the others are sampled in its SDR rendition.
        let (tone, color) = rayon::join(
            || stage_means(im, r, u, v, [PixelOutput::CurveInput], true, cancel),
            || stage_means(im, r, u, v, color, false, cancel),
        );
        (tone?[0], color?)
    } else {
        let all = [PixelOutput::CurveInput, color[0], color[1]];
        let [tone, mixer, color] = stage_means(im, r, u, v, all, false, cancel)?;
        (tone, [mixer, color])
    };
    // The luma of the three channels the curves take in (Rec. 601 weights, as
    // Refine Saturation's): the mean's luma is the pixels' mean luma.
    Ok(develop::targeted::TargetSample {
        tone: develop::targeted::curve_input_value(
            tone,
            develop::targeted::CurveMode::Parametric,
            r,
            top,
        ),
        curve_input: tone,
        curve_top: top,
        mixer,
        color,
    })
}
/// A stage between the per-pixel pipeline's stages (docs/scene-tone-stage.md).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// White-balanced camera RGB as the decoder made it, before highlight
    /// reconstruction, noise reduction and retouching, and before the profile, its
    /// matrix and the camera's baseline exposure: the sample times `Recipe::wb`.
    /// Divided by that and the photo's as-shot multipliers (`Metadata::wb`) it is
    /// the channel's fraction of the sensor's white. Pixels outside the photo are
    /// NaN.
    CameraInput,
    /// Linear ProPhoto RGB entering the scene tone stage.
    SceneInput,
    /// Linear ProPhoto RGB leaving it, before the profile's look and tone curve: where
    /// Camera Raw's renders of a linear-profile DNG compare.
    SceneOutput,
    /// The encoded color Auto tone measures (`PixelOutput::AutoBasis`).
    AutoBasis,
}
/// The whole photo at full size, as linear ProPhoto RGB at `stage`, through the same
/// sampling, lens correction, retouching and masks as the render: for comparing a
/// stage with Camera Raw.
pub fn render_stage(
    im: &CameraImage,
    r: &Recipe,
    stage: Stage,
    cancel: Cancel<'_>,
) -> Result<crate::rendered::Rendered> {
    render_stage_sized(im, r, stage, 0, cancel)
}
/// [`render_stage`], with the global tone rule's diagnostics written under
/// `dump` as it renders (`rawmakase render --tap … --rule-dump`): the
/// developer's, for `scripts/corpus/scene-tone-rule.py`. One such render runs at
/// a time; another waits for it.
pub fn render_stage_dumping_rule(
    im: &CameraImage,
    r: &Recipe,
    stage: Stage,
    dump: &std::path::Path,
    cancel: Cancel<'_>,
) -> Result<crate::rendered::Rendered> {
    develop::rule_dump::dumping(dump, || render_stage(im, r, stage, cancel))
}
/// [`render_stage`] at most `max_edge` pixels on the long edge (0 for full size),
/// sampled from the full-size photo as a preview is.
pub fn render_stage_sized(
    im: &CameraImage,
    r: &Recipe,
    stage: Stage,
    max_edge: u32,
    cancel: Cancel<'_>,
) -> Result<crate::rendered::Rendered> {
    use develop::pipeline::PixelOutput;
    let shown = r.as_rendered();
    shown.validate()?;
    let effective = shown.resolved(&im.metadata);
    let r = effective.as_ref();
    if r.lens_ca {
        crate::lens::auto_ca::prime(im);
    }
    if stage == Stage::CameraInput {
        let g = Geometry::new(im, r, max_edge);
        return develop::pipeline::camera_samples(im, r, &g, [0, 0, g.width, g.height], cancel);
    }
    let source = retouched(im, r, None, cancel, None)?;
    let g = Geometry::new(&source.image, r, max_edge);
    if stage == Stage::AutoBasis
        && develop::texture::measured(r) == 0.
        && develop::masks::active_masks(&r.masks, &develop::filters::ResolvedFilters::none())
            .next()
            .is_none()
        && !develop::pipeline::measures_contrast_pivot(r)
        && develop::rule_dump::path().is_none()
    {
        return develop::pipeline::auto_basis_samples(
            develop::pipeline::Source::new(&source.image).with_ca_applied(source.ca_applied),
            r,
            &g,
            [0, 0, g.width, g.height],
            cancel,
        );
    }
    let (toned, tonal) = local_stage(&source.image, &source, r, 1., cancel, None, None)?;
    let output = match stage {
        Stage::SceneInput => PixelOutput::SceneInput,
        Stage::SceneOutput => PixelOutput::SceneOutput,
        Stage::AutoBasis => PixelOutput::AutoBasis,
        Stage::CameraInput => unreachable!("sampled above"),
    };
    develop::pipeline::stage_samples(
        &toned,
        &tonal,
        &g,
        [0, 0, g.width, g.height],
        output,
        cancel,
    )
}
/// The whole photo within `max_edge` at [`PixelOutput::CurveInput`], for the
/// Tone Curve panel's histogram and hover indicator: reduced to twice that edge
/// first as [`render_hdr_preview`] reduces it (from the image Infrared Dust
/// Removal healed, [`healed_preview`]), with lens corrections, retouching and
/// masks as the render applies them. An HDR edit's is its HDR master's, which goes on
/// above 1 for light above white ([`crate::color::hdr_curve::encode`]). The tone curves
/// themselves change nothing here, so their settings may be left out of a cache's key.
///
/// [`PixelOutput::CurveInput`]: develop::pipeline::PixelOutput::CurveInput
/// [`render_hdr_preview`]: super::render_hdr_preview
pub fn curve_input_frame(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&develop::AiSource>,
    max_edge: u32,
    cancel: Cancel<'_>,
) -> Result<crate::rendered::Rendered> {
    curve_input_frame_at(
        im,
        r,
        ai,
        max_edge,
        develop::pipeline::PixelOutput::CurveInput,
        cancel,
    )
}
/// The whole photo within `max_edge` at [`PixelOutput::LocalCurveInput`], for a
/// mask's point curve histogram and hover indicator: encoded ProPhoto RGB (`[0, 1]`)
/// after global tone, global curves, color mixer, grading, B&W, local Hue/Saturation,
/// and any active local mask curves kept on `r`.
///
/// [`PixelOutput::LocalCurveInput`]: develop::pipeline::PixelOutput::LocalCurveInput
pub fn local_curve_input_frame(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&develop::AiSource>,
    max_edge: u32,
    cancel: Cancel<'_>,
) -> Result<crate::rendered::Rendered> {
    curve_input_frame_at(
        im,
        r,
        ai,
        max_edge,
        develop::pipeline::PixelOutput::LocalCurveInput,
        cancel,
    )
}
/// As [`local_curve_input_frame`], also returning 8-bit coverage weights (`0..=255`)
/// for `mask_index` at the exact same pixel dimensions, for computing a mask's
/// weighted curve histogram without risking a 1-pixel rounding mismatch between
/// reduced and full-size geometries.
///
/// Range sub-masks evaluate on a pre-mask, pre-vignette `OutputSpace::Srgb` render
/// (never on the post-mask ProPhoto `LocalCurveInput` buffer); non-range masks skip
/// that render entirely. Returns `None` for weights when `mask_index` is absent or
/// has no components (including when `Panel::Masks` is off).
pub fn local_curve_input_with_weights(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&develop::AiSource>,
    mask_index: usize,
    max_edge: u32,
    cancel: Cancel<'_>,
) -> Result<(crate::rendered::Rendered, Option<Vec<u8>>)> {
    let (im, ai) = develop::effective_base(im, r, ai);
    let reduce = max_edge.saturating_mul(2);
    let reduced = healed_preview(im, r, reduce, cancel)?;
    let ai = ai_source(im, r, ai, cancel)?.map(|a| a.reduced(reduce));
    let mut recipe_reduced = (**r).clone();
    recipe_reduced.film_dust.enabled = false;
    let valid_reduced = recipe_reduced.checked()?;
    let resolved = resolve(&reduced, &valid_reduced);
    let source = resolved.source(&reduced, ai.as_ref(), cancel, None)?;
    let resolved_r = resolved.recipe.as_ref();
    let g = Geometry::new(&source.image, resolved_r, max_edge);
    let scale = reduced.photo_scale();
    let (toned, tonal) = local_stage(
        &source.image,
        &source,
        resolved_r,
        scale,
        cancel,
        None,
        None,
    )?;
    let frame = develop::pipeline::stage_samples(
        &toned,
        &tonal,
        &g,
        [0, 0, g.width, g.height],
        develop::pipeline::PixelOutput::LocalCurveInput,
        cancel,
    )?;
    let Some(mask) = resolved_r
        .masks
        .get(mask_index)
        .filter(|m| !m.components.is_empty())
    else {
        return Ok((frame, None));
    };
    let range_frame = if mask.components.iter().any(|c| c.shape.is_range()) {
        let mut plain = resolved_r.clone();
        plain.masks.clear();
        plain.filters.clear();
        plain.sharpening = 0.;
        plain.effects.vignette = 0.;
        plain.effects.grain = 0.;
        plain.without_visualization();
        plain.hdr.enabled = false;
        plain.hdr.sdr = Default::default();
        let (plain_toned, plain_tonal) =
            local_stage(&source.image, &source, &plain, scale, cancel, None, None)?;
        Some(develop::pipeline::stage_samples(
            &plain_toned,
            &plain_tonal,
            &g,
            [0, 0, g.width, g.height],
            develop::pipeline::PixelOutput::Display,
            cancel,
        )?)
    } else {
        None
    };
    let weigher = develop::masks::Weigher::new(
        &toned.image,
        &resolved_r.masks,
        develop::masks::Selection::One(mask_index),
    )?;
    let w = weigher.weights(
        &toned.image,
        resolved_r,
        &g,
        [0, 0, g.width, g.height],
        range_frame.as_ref(),
    );
    Ok((frame, Some(std::sync::Arc::unwrap_or_clone(w.data))))
}
fn curve_input_frame_at(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&develop::AiSource>,
    max_edge: u32,
    output: develop::pipeline::PixelOutput,
    cancel: Cancel<'_>,
) -> Result<crate::rendered::Rendered> {
    let (im, ai) = develop::effective_base(im, r, ai);
    let reduce = max_edge.saturating_mul(2);
    let reduced = healed_preview(im, r, reduce, cancel)?;
    let ai = ai_source(im, r, ai, cancel)?.map(|a| a.reduced(reduce));
    // `healed_preview` already healed any active film dust on `im`; leaving it
    // enabled here would double-heal small photos (<= `reduce`) or redundantly
    // decode the dust map on large ones.
    let mut recipe_reduced = (**r).clone();
    recipe_reduced.film_dust.enabled = false;
    let valid_reduced = recipe_reduced.checked()?;
    let global = output == develop::pipeline::PixelOutput::CurveInput;
    // An HDR file's light has stages of its own before the curves: its SDR rendition's stand in.
    let resolved = if global && valid_reduced.curve_top(Some(&im.metadata)) > 1. {
        super::resolve_hdr(&reduced, &valid_reduced)
    } else {
        resolve(&reduced, &valid_reduced)
    };
    let source = resolved.source(&reduced, ai.as_ref(), cancel, None)?;
    let r = resolved.recipe.as_ref();
    let g = Geometry::new(&source.image, r, max_edge);
    let scale = reduced.photo_scale();
    let (toned, tonal) = local_stage(&source.image, &source, r, scale, cancel, None, None)?;
    develop::pipeline::stage_samples(
        &toned,
        &tonal,
        &g,
        [0, 0, g.width, g.height],
        output,
        cancel,
    )
}
/// The histogram of what the tone curves take in ([`PixelOutput::CurveInput`]), for
/// the Tone Curve panel, over the curves' axis ([`Recipe::curve_top`]); see
/// [`curve_input_frame`].
///
/// [`PixelOutput::CurveInput`]: develop::pipeline::PixelOutput::CurveInput
pub fn curve_input_histogram(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&develop::AiSource>,
    max_edge: u32,
    cancel: Cancel<'_>,
) -> Result<crate::rendered::Histogram> {
    let frame = curve_input_frame(im, r, ai, max_edge, cancel)?;
    Ok(frame.histogram_to(r.curve_top(Some(&im.metadata))))
}
/// The mean of 5×5 output pixels around (`u`, `v`) at each of `outputs`' stages, of the
/// HDR master with `hdr`.
fn stage_means<const N: usize>(
    im: &CameraImage,
    r: &Recipe,
    u: f32,
    v: f32,
    outputs: [develop::pipeline::PixelOutput; N],
    hdr: bool,
    cancel: Cancel<'_>,
) -> Result<[[f32; 3]; N]> {
    let shown = r.as_rendered();
    shown.validate()?;
    let effective = if hdr {
        shown.resolved_hdr(&im.metadata)
    } else {
        shown.resolved(&im.metadata)
    };
    let r = effective.as_ref();
    if r.lens_ca {
        crate::lens::auto_ca::prime(im);
    }
    // Through a fresh retouch cache, which checks `cancel` between operations.
    let mut retouch = develop::retouch::RetouchCache::default();
    let source = retouched(im, r, None, cancel, Some(&mut retouch))?;
    let g = Geometry::new(&source.image, r, 0);
    let (toned, tonal) = local_stage(&source.image, &source, r, 1., cancel, None, None)?;
    let at = |t: f32, size: u32| {
        let c = (t.clamp(0., 1.) * size as f32) as u32;
        c.saturating_sub(2).min(size.saturating_sub(5))
    };
    let region = [
        at(u, g.width),
        at(v, g.height),
        g.width.min(5),
        g.height.min(5),
    ];
    let mut means = [[0.; 3]; N];
    for (mean, output) in means.iter_mut().zip(outputs) {
        use develop::pipeline::PixelOutput;
        let out = develop::pipeline::stage_samples(&toned, &tonal, &g, region, output, cancel)?;
        let n = out.pixels.len() as f32;
        // ProPhoto RGB without negative channels, as Point Color and the mixer see it.
        let floor = if matches!(
            output,
            PixelOutput::PointColor | PixelOutput::MaskPointColor | PixelOutput::MixerInput
        ) {
            0.
        } else {
            f32::NEG_INFINITY
        };
        *mean =
            std::array::from_fn(|c| out.pixels.iter().map(|p| p[c].max(floor)).sum::<f32>() / n);
    }
    Ok(means)
}
