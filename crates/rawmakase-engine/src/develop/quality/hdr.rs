//! The HDR master of an edit with HDR on (docs/records/hdr-implementation-plan.md,
//! stage 3).
use super::*;
use rawmakase_cancel::Cancel;

/// Whether `r`'s HDR master of `im` renders, checked before anything renders: HDR
/// on, every adjustment measured in HDR (`model::hdr::check_for`), an HDR file's
/// light decoded, and a profile, as the master resolves it, made for the camera and
/// whose HDR rendering is measured. The master refuses what this refuses, with the
/// same reason.
pub fn check_hdr_master(im: &CameraImage, r: &ValidRecipe) -> Result<()> {
    use anyhow::Context;
    ensure!(r.hdr.is_active(), "This edit has HDR off");
    crate::model::hdr::check_for(r, &im.metadata)?;
    let mut recipe = r.resolved_hdr(&im.metadata);
    if im.metadata.hdr_source.is_some() {
        im.hdr().context("This HDR file's light was not decoded")?;
        hdr_file_recipe(recipe.to_mut(), &im.metadata);
    }
    let profile = (recipe.profile.as_ref())
        .filter(|p| p.hdr_tone().is_ok())
        .context("This photo's camera profile does not render in HDR")?;
    profile.ensure_camera(&im.metadata)
}

/// The HDR master of an edit with HDR on, on the CPU: the whole photo within
/// `max_edge`, the reference for every other render of it: its SDR rendition is
/// `Recipe::resolved`'s, and the GPU's preview of the master
/// (`PreviewRenderer::render_hdr_to`) is checked against this.
///
/// Sharpening and resizing work on the master's sRGB-curve-encoded values, the
/// encoding SDR renders sharpen and resize in, extended above white and unclipped;
/// the detail is that of ProPhoto luminance. The HDR limit applies after both.
pub fn render_hdr(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    max_edge: u32,
    cancel: Cancel<'_>,
) -> Result<crate::rendered::HdrImage> {
    let (im, ai) = develop::effective_base(im, r, ai);
    let empty = crate::develop::filters::ResolvedFilters::none();
    let mut notices = Vec::new();
    master(
        im,
        develop::filters::photo_dimensions(im),
        r,
        ai,
        Part::Whole(max_edge),
        false,
        &empty,
        &mut notices,
        cancel,
    )
}

/// [`render_hdr`] with resolved extension filters, returning both the HDR master and
/// any runtime filter notices.
pub fn render_hdr_with_filters(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    max_edge: u32,
    filters: &crate::develop::filters::ResolvedFilters,
    cancel: Cancel<'_>,
) -> Result<(
    crate::rendered::HdrImage,
    Vec<crate::develop::filters::FilterNotice>,
)> {
    let (im, ai) = develop::effective_base(im, r, ai);
    let mut notices = Vec::new();
    let out = master(
        im,
        develop::filters::photo_dimensions(im),
        r,
        ai,
        Part::Whole(max_edge),
        false,
        filters,
        &mut notices,
        cancel,
    )?;
    Ok((out, notices))
}

/// The part `[x, y, w, h]` of the HDR master at 100%, in the pixels of the photo as
/// its geometry lays it out (as a 100% region of the SDR rendition): what
/// [`render_hdr`] renders there at full size, sharpening and AI Denoise included.
pub fn render_hdr_region(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    region: [u32; 4],
    cancel: Cancel<'_>,
) -> Result<crate::rendered::HdrImage> {
    let (im, ai) = develop::effective_base(im, r, ai);
    let empty = crate::develop::filters::ResolvedFilters::none();
    let mut notices = Vec::new();
    master(
        im,
        develop::filters::photo_dimensions(im),
        r,
        ai,
        Part::Region(region),
        false,
        &empty,
        &mut notices,
        cancel,
    )
}

/// [`render_hdr_region`] with resolved extension filters.
pub fn render_hdr_region_with_filters(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    region: [u32; 4],
    filters: &crate::develop::filters::ResolvedFilters,
    cancel: Cancel<'_>,
) -> Result<(
    crate::rendered::HdrImage,
    Vec<crate::develop::filters::FilterNotice>,
)> {
    let (im, ai) = develop::effective_base(im, r, ai);
    let mut notices = Vec::new();
    let out = master(
        im,
        develop::filters::photo_dimensions(im),
        r,
        ai,
        Part::Region(region),
        false,
        filters,
        &mut notices,
        cancel,
    )?;
    Ok((out, notices))
}

/// A preview of the whole HDR master within `max_edge`, as Develop shows it before
/// a 100% view: [`render_hdr`] of the photo reduced to twice that edge (as
/// [`crate::develop::preview`] reduces it), with the AI Denoise source reduced
/// alike, so an edit with AI Denoise previews its result.
pub fn render_hdr_preview(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    max_edge: u32,
    cancel: Cancel<'_>,
) -> Result<crate::rendered::HdrImage> {
    let empty = crate::develop::filters::ResolvedFilters::none();
    let mut notices = Vec::new();
    preview_master(im, r, ai, max_edge, false, &empty, &mut notices, cancel)
}

/// [`render_hdr_preview`] with resolved extension filters.
pub fn render_hdr_preview_with_filters(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    max_edge: u32,
    filters: &crate::develop::filters::ResolvedFilters,
    cancel: Cancel<'_>,
) -> Result<(
    crate::rendered::HdrImage,
    Vec<crate::develop::filters::FilterNotice>,
)> {
    let mut notices = Vec::new();
    let out = preview_master(im, r, ai, max_edge, false, filters, &mut notices, cancel)?;
    Ok((out, notices))
}

/// [`render_hdr_preview`], marking the pixels outside the photo when `mark`.
#[allow(clippy::too_many_arguments)]
fn preview_master(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    max_edge: u32,
    mark: bool,
    filters: &crate::develop::filters::ResolvedFilters,
    runtime_notices: &mut Vec<crate::develop::filters::FilterNotice>,
    cancel: Cancel<'_>,
) -> Result<crate::rendered::HdrImage> {
    let unlimited =
        preview_master_unlimited(im, r, ai, max_edge, filters, runtime_notices, cancel)?;
    let mut out = apply_hdr_limit(unlimited.image, unlimited.peak);
    if mark && let Some(outside) = &unlimited.outside {
        for (p, &out_px) in out.pixels.iter_mut().zip(outside) {
            if out_px {
                *p = [f32::NAN; 3];
            }
        }
    }
    Ok(out)
}

/// Pre-limit HDR master of a preview copy of `im` reduced to twice `max_edge`
/// (healing film dust and reducing the AI Denoise source at full size first, as
/// [`preview_master`] does).
#[allow(clippy::too_many_arguments)]
fn preview_master_unlimited(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    max_edge: u32,
    filters: &crate::develop::filters::ResolvedFilters,
    runtime_notices: &mut Vec<crate::develop::filters::FilterNotice>,
    cancel: Cancel<'_>,
) -> Result<UnlimitedMaster> {
    let (im, ai) = develop::effective_base(im, r, ai);
    // Account for crop when reducing the source so tight crops keep available
    // detail up to the full decoded resolution (`im.width.max(im.height)`).
    let resolved = r.resolved_hdr(&im.metadata);
    let full = Geometry::new(im, &resolved, 0);
    let cropped_long = full.width.max(full.height).max(1) as u64;
    let raw_long = im.width.max(im.height).max(1) as u64;
    let reduce = (max_edge as u64)
        .saturating_mul(2)
        .saturating_mul(raw_long)
        .div_ceil(cropped_long)
        .min(raw_long) as u32;
    // A dust map fits the photo's own size, so AI Film Dust Removal heals before
    // the photo is reduced, as the full-size master heals it, and is left off for
    // the copy. An HDR file keeps its own path: its light is reduced with it.
    let heals = im.hdr().is_none()
        && crate::develop::retouch::film_dust::applies(im, &r.film_dust).is_some();
    let without = heals.then(|| {
        let mut recipe = (**r).clone();
        recipe.film_dust.enabled = false;
        recipe
    });
    let healed;
    let r_full = r;
    let (reduced, r) = match &without {
        Some(recipe) => {
            healed = recipe.checked()?;
            (healed_preview(im, r, reduce, cancel)?, &healed)
        }
        None => (crate::develop::preview(im, reduce), r),
    };
    // The AI Denoise source is healed at full size too, before it is reduced.
    let ai = match &without {
        Some(_) => ai_source(im, r_full, ai, cancel)?,
        None => ai.filter(|a| a.fits(im)).cloned(),
    }
    .map(|a| a.reduced(reduce));
    master_unlimited(
        &reduced,
        develop::filters::photo_dimensions(im),
        r,
        ai.as_ref(),
        Part::Whole(max_edge),
        filters,
        runtime_notices,
        cancel,
    )
}

/// The master a threshold view judges on the CPU, and Develop's overlays judged on
/// the master (Visualize HDR, an HDR edit's clipping warning): [`render_hdr_region`]
/// of a 100% `Ok(region)`, or the whole photo within `Err(edge)` ([`render_hdr`] at
/// full size for 0, [`render_hdr_preview`] otherwise), with the pixels outside the
/// photo marked NaN on the grid it rendered
/// ([`crate::develop::threshold::mark_outside`]).
pub fn threshold_master(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    part: std::result::Result<[u32; 4], u32>,
    cancel: Cancel<'_>,
) -> Result<crate::rendered::HdrImage> {
    let empty = crate::develop::filters::ResolvedFilters::none();
    let (img, _) = threshold_master_with_filters(im, r, ai, part, &empty, cancel)?;
    Ok(img)
}

/// [`threshold_master`] with resolved extension filters.
pub fn threshold_master_with_filters(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    part: std::result::Result<[u32; 4], u32>,
    filters: &crate::develop::filters::ResolvedFilters,
    cancel: Cancel<'_>,
) -> Result<(
    crate::rendered::HdrImage,
    Vec<crate::develop::filters::FilterNotice>,
)> {
    let (im, ai) = develop::effective_base(im, r, ai);
    let mut notices = Vec::new();
    let img = match part {
        Ok(region) => master(
            im,
            develop::filters::photo_dimensions(im),
            r,
            ai,
            Part::Region(region),
            true,
            filters,
            &mut notices,
            cancel,
        )?,
        Err(0) => master(
            im,
            develop::filters::photo_dimensions(im),
            r,
            ai,
            Part::Whole(0),
            true,
            filters,
            &mut notices,
            cancel,
        )?,
        Err(edge) => preview_master(im, r, ai, edge, true, filters, &mut notices, cancel)?,
    };
    Ok((img, notices))
}

/// Which part of the master to render: the whole photo within a long edge (0 for
/// full size), a region at 100%, or a reduced sub-rectangle of the full photo.
#[derive(Clone, Copy)]
enum Part {
    Whole(u32),
    Region([u32; 4]),
    Subrect {
        normalized: [f32; 4],
        output: (u32, u32),
    },
}
impl Part {
    /// The region `self` renders of a photo `g` lays out, checked to lie within it.
    fn region(self, g: &Geometry) -> Result<[u32; 4]> {
        let [x, y, w, h] = match self {
            Part::Whole(_) | Part::Subrect { .. } => [0, 0, g.width, g.height],
            Part::Region(region) => region,
        };
        ensure!(
            w > 0
                && h > 0
                && x.checked_add(w).is_some_and(|v| v <= g.width)
                && y.checked_add(h).is_some_and(|v| v <= g.height),
            "Invalid viewport region"
        );
        Ok([x, y, w, h])
    }
    fn max_edge(self) -> u32 {
        match self {
            Part::Whole(edge) => edge,
            Part::Region(_) | Part::Subrect { .. } => 0,
        }
    }
}

/// Result of rendering an SDR export with Camera Raw–style HDR-to-SDR tone mapping.
pub struct CameraRawSdrRender {
    /// Encoded export image in the requested [`crate::color::OutputSpace`].
    pub image: crate::develop::ExportImage,
    /// Runtime notices emitted by extension filters during rendering.
    pub notices: Vec<crate::develop::filters::FilterNotice>,
    /// Refusal reason from [`check_hdr_master`] when an HDR edit could not render its
    /// HDR master and fell back to the HDR-off SDR export. `None` when Camera Raw SDR
    /// tone mapping ran or when the edit had HDR off.
    pub fallback_reason: Option<String>,
}

/// Returns a copy of `r` with Point Color's Visualize Range view stripped, or `None`
/// if no swatch has it active (matching [`crate::develop::render_export_with_sharpening`]).
fn stripped_visualize_range(r: &ValidRecipe) -> Option<Recipe> {
    r.visualizes_range().then(|| {
        let mut recipe = (**r).clone();
        recipe.without_visualization();
        recipe
    })
}

/// Renders an SDR export in `space` using Camera Raw–style HDR-to-SDR tone mapping
/// when `r` has HDR enabled and its HDR master renders ([`check_hdr_master`]).
///
/// When `r` has HDR off, this renders the standard SDR export with
/// `fallback_reason: None`. When `r` has HDR enabled but [`check_hdr_master`]
/// refuses the HDR master, it falls back to the HDR-off SDR export and returns
/// the refusal reason in [`CameraRawSdrRender::fallback_reason`].
#[allow(clippy::too_many_arguments)]
pub fn render_camera_raw_sdr_with_filters(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    max_edge: u32,
    space: crate::color::OutputSpace,
    filters: &crate::develop::filters::ResolvedFilters,
    cancel: Cancel<'_>,
) -> Result<CameraRawSdrRender> {
    render_camera_raw_sdr_with_sharpening(im, r, ai, max_edge, space, filters, None, cancel)
}

/// [`render_camera_raw_sdr_with_filters`] with optional post-resize output sharpening
/// applied to the finished SDR pixels in `space`.
#[allow(clippy::too_many_arguments)]
pub fn render_camera_raw_sdr_with_sharpening(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    max_edge: u32,
    space: crate::color::OutputSpace,
    filters: &crate::develop::filters::ResolvedFilters,
    output_sharpening: Option<crate::model::output_sharpening::OutputSharpenParams>,
    cancel: Cancel<'_>,
) -> Result<CameraRawSdrRender> {
    if let Some(params) = &output_sharpening {
        params.validate()?;
    }
    let (im, ai) = develop::effective_base(im, r, ai);
    let stripped = stripped_visualize_range(r);
    let checked = stripped.as_ref().map(Recipe::checked).transpose()?;
    let r = checked.as_ref().unwrap_or(r);
    if !r.hdr.is_active() {
        let (image, notices) = super::render_export_with_sharpening(
            im,
            r,
            ai,
            max_edge,
            space,
            filters,
            output_sharpening,
            cancel,
        )?;
        return Ok(CameraRawSdrRender {
            image,
            notices,
            fallback_reason: None,
        });
    }
    if let Err(why) = check_hdr_master(im, r) {
        let (image, notices) = super::render_export_with_sharpening(
            im,
            r,
            ai,
            max_edge,
            space,
            filters,
            output_sharpening,
            cancel,
        )?;
        return Ok(CameraRawSdrRender {
            image,
            notices,
            fallback_reason: Some(why.to_string()),
        });
    }
    let mut notices = Vec::new();
    let unlimited = master_unlimited(
        im,
        develop::filters::photo_dimensions(im),
        r,
        ai,
        Part::Whole(max_edge),
        filters,
        &mut notices,
        cancel,
    )?;
    let mut pixels = crate::develop::sdr_tonemap::tone_map_hdr_to_sdr_rendered(
        &unlimited.image,
        &unlimited.recipe,
        space,
        unlimited.outside.as_deref(),
        cancel,
    )?;
    if let Some(params) = &output_sharpening {
        super::output_sharpen(&mut pixels, params, space, cancel)?;
    }
    Ok(CameraRawSdrRender {
        image: crate::develop::ExportImage::rendered_in(pixels, space),
        notices,
        fallback_reason: None,
    })
}

/// Renders an HDR edit's Camera Raw SDR rendition in `space` for tone and color
/// measurement, marking uncovered canvas pixels (`unlimited.outside`) as `NaN`
/// and downscaling via [`super::resize_masked`] so outside white never bleeds
/// into interior edge pixels. Returns `Ok(None)` with `fallback_reason` when
/// [`check_hdr_master`] refuses the HDR master so the caller can fall back to
/// HDR-off.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_camera_raw_sdr_for_measure(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    max_edge: u32,
    space: crate::color::OutputSpace,
    filters: &crate::develop::filters::ResolvedFilters,
    cancel: Cancel<'_>,
) -> Result<(
    Option<crate::develop::ExportImage>,
    Vec<crate::develop::filters::FilterNotice>,
    Option<String>,
)> {
    let (im, ai) = develop::effective_base(im, r, ai);
    if let Err(why) = check_hdr_master(im, r) {
        return Ok((None, Vec::new(), Some(why.to_string())));
    }
    let resolved_hdr = super::resolve_hdr(im, r);
    let may_uncover = resolved_hdr.geometry.uncovers() || im.metadata.coverage.is_some();
    let mut notices = Vec::new();
    let unlimited = master_unlimited(
        im,
        develop::filters::photo_dimensions(im),
        r,
        ai,
        Part::Whole(if may_uncover { 0 } else { max_edge }),
        filters,
        &mut notices,
        cancel,
    )?;
    let mut pixels = crate::develop::sdr_tonemap::tone_map_hdr_to_sdr_rendered(
        &unlimited.image,
        &unlimited.recipe,
        space,
        unlimited.outside.as_deref(),
        cancel,
    )?;
    if let Some(outside) = unlimited.outside.as_deref() {
        for (p, &out) in pixels.pixels.iter_mut().zip(outside) {
            if out {
                *p = [f32::NAN; 3];
            }
        }
    }
    if may_uncover {
        pixels = super::resize_masked(pixels, max_edge);
    }
    Ok((
        Some(crate::develop::ExportImage::rendered_in(pixels, space)),
        notices,
        None,
    ))
}

/// Renders a whole-photo sRGB preview of `im` within `max_edge` using Camera Raw–style
/// HDR-to-SDR tone mapping when `r` has HDR enabled and [`check_hdr_master`] passes,
/// reducing the decoded image to twice `max_edge` first (as [`render_hdr_preview`] does)
/// for fast Library thumbnails and screen previews. Falls back cleanly to HDR-off when
/// HDR is off or [`check_hdr_master`] refuses the edit.
pub fn render_camera_raw_sdr_preview_with_filters(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    max_edge: u32,
    filters: &crate::develop::filters::ResolvedFilters,
    cancel: Cancel<'_>,
) -> Result<(
    crate::rendered::Rendered,
    Vec<crate::develop::filters::FilterNotice>,
)> {
    let (im, ai) = develop::effective_base(im, r, ai);
    let stripped = stripped_visualize_range(r);
    let checked = stripped.as_ref().map(Recipe::checked).transpose()?;
    let r = checked.as_ref().unwrap_or(r);
    if !r.hdr.is_active() || check_hdr_master(im, r).is_err() {
        return super::render_with_filters(im, r, ai, max_edge, None, filters, cancel);
    }
    let mut notices = Vec::new();
    let unlimited = if max_edge > 0 {
        preview_master_unlimited(im, r, ai, max_edge, filters, &mut notices, cancel)?
    } else {
        master_unlimited(
            im,
            develop::filters::photo_dimensions(im),
            r,
            ai,
            Part::Whole(0),
            filters,
            &mut notices,
            cancel,
        )?
    };
    let rendered = crate::develop::sdr_tonemap::tone_map_hdr_to_sdr_rendered(
        &unlimited.image,
        &unlimited.recipe,
        crate::color::OutputSpace::Srgb,
        unlimited.outside.as_deref(),
        cancel,
    )?;
    Ok((rendered, notices))
}

/// Builds a reusable 512 px whole-photo [`SdrToneMapPlan`](crate::develop::sdr_tonemap::SdrToneMapPlan)
/// for seam-free 100% region and drag previews of an HDR edit under Camera Raw SDR rendition.
pub(crate) fn build_camera_raw_sdr_plan(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    filters: &crate::develop::filters::ResolvedFilters,
    cancel: Cancel<'_>,
) -> Result<crate::develop::sdr_tonemap::SdrToneMapPlan> {
    let mut notices = Vec::new();
    let unlimited = preview_master_unlimited(
        im,
        r,
        ai,
        crate::develop::local_tone::MAP_EDGE,
        filters,
        &mut notices,
        cancel,
    )?;
    crate::develop::sdr_tonemap::SdrToneMapPlan::from_master(
        &unlimited.image,
        &unlimited.recipe,
        unlimited.outside.as_deref(),
        cancel,
    )
}

/// Renders a whole-photo Fit preview (or full-size photo when `max_edge == 0`) under
/// Camera Raw SDR rendition, producing sRGB and/or ProPhoto (with outside-photo pixels
/// marked NaN for Melissa RGB judging / threshold views) in a single pre-limit HDR
/// master pass.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_camera_raw_sdr_whole_pair(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    max_edge: u32,
    need_srgb: bool,
    need_prophoto: bool,
    filters: &crate::develop::filters::ResolvedFilters,
    cancel: Cancel<'_>,
) -> Result<(
    Option<crate::rendered::Rendered>,
    Option<crate::rendered::Rendered>,
    Vec<crate::develop::filters::FilterNotice>,
)> {
    let (im, ai) = develop::effective_base(im, r, ai);
    let mut notices = Vec::new();
    let unlimited = if max_edge > 0 {
        preview_master_unlimited(im, r, ai, max_edge, filters, &mut notices, cancel)?
    } else {
        master_unlimited(
            im,
            develop::filters::photo_dimensions(im),
            r,
            ai,
            Part::Whole(0),
            filters,
            &mut notices,
            cancel,
        )?
    };
    let (srgb, pro) = crate::develop::sdr_tonemap::tone_map_hdr_to_sdr_pair(
        &unlimited.image,
        &unlimited.recipe,
        need_srgb,
        need_prophoto,
        unlimited.outside.as_deref(),
        cancel,
    )?;
    Ok((srgb, pro, notices))
}

/// Renders a 100% `region` under Camera Raw SDR rendition using a whole-photo `plan`,
/// producing sRGB and/or ProPhoto (with outside-photo pixels marked NaN) in one pass.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_camera_raw_sdr_region_pair(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    region: [u32; 4],
    plan: &crate::develop::sdr_tonemap::SdrToneMapPlan,
    need_srgb: bool,
    need_prophoto: bool,
    filters: &crate::develop::filters::ResolvedFilters,
    cancel: Cancel<'_>,
) -> Result<(
    Option<crate::rendered::Rendered>,
    Option<crate::rendered::Rendered>,
    Vec<crate::develop::filters::FilterNotice>,
)> {
    let (im, ai) = develop::effective_base(im, r, ai);
    let mut notices = Vec::new();
    let unlimited = master_unlimited(
        im,
        develop::filters::photo_dimensions(im),
        r,
        ai,
        Part::Region(region),
        filters,
        &mut notices,
        cancel,
    )?;
    let (srgb, pro) = plan.apply_subrect_pair(
        &unlimited.image,
        unlimited.region,
        [unlimited.geometry.width, unlimited.geometry.height],
        need_srgb,
        need_prophoto,
        unlimited.outside.as_deref(),
        cancel,
    )?;
    Ok((srgb, pro, notices))
}

/// Renders a reduced-resolution (at most half-size per axis, `<= max_pixels` pixels)
/// drag preview of a 100% `region` under Camera Raw SDR rendition using the whole-photo
/// `plan`, keeping 100% slider drags fast and avoiding duplicate full-resolution passes.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_camera_raw_sdr_region_preview_pair(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    region: [u32; 4],
    max_pixels: u64,
    plan: &crate::develop::sdr_tonemap::SdrToneMapPlan,
    need_srgb: bool,
    need_prophoto: bool,
    filters: &crate::develop::filters::ResolvedFilters,
    cancel: Cancel<'_>,
) -> Result<(
    Option<crate::rendered::Rendered>,
    Option<crate::rendered::Rendered>,
    Vec<crate::develop::filters::FilterNotice>,
)> {
    let (im, ai) = develop::effective_base(im, r, ai);
    let [rx, ry, rw, rh] = region;
    let resolved = r.resolved_hdr(&im.metadata);
    let full = Geometry::new(im, &resolved, 0);
    ensure!(
        rw > 0
            && rh > 0
            && rx.checked_add(rw).is_some_and(|v| v <= full.width)
            && ry.checked_add(rh).is_some_and(|v| v <= full.height),
        "Invalid viewport region"
    );
    let mut k = 1u32;
    while (rw as u64 * rh as u64) >> (2 * k) > max_pixels && k < 4 {
        k += 1;
    }
    let out_w = rw.div_ceil(1 << k).max(1);
    let out_h = rh.div_ceil(1 << k).max(1);
    if out_w >= rw && out_h >= rh {
        return render_camera_raw_sdr_region_pair(
            im,
            r,
            ai,
            region,
            plan,
            need_srgb,
            need_prophoto,
            filters,
            cancel,
        );
    }
    let reduce = im.width.max(im.height).div_ceil(1 << k);
    let heals = im.hdr().is_none()
        && crate::develop::retouch::film_dust::applies(im, &r.film_dust).is_some();
    let without = heals.then(|| {
        let mut recipe = (**r).clone();
        recipe.film_dust.enabled = false;
        recipe
    });
    let healed;
    let r_full = r;
    let (reduced, r_eff) = match &without {
        Some(recipe) => {
            healed = recipe.checked()?;
            (healed_preview(im, r, reduce, cancel)?, &healed)
        }
        None => (crate::develop::preview(im, reduce), r),
    };
    let ai_reduced = match &without {
        Some(_) => ai_source(im, r_full, ai, cancel)?,
        None => ai.filter(|a| a.fits(im)).cloned(),
    }
    .map(|a| a.reduced(reduce));
    let normalized = [
        rx as f32 / full.width as f32,
        ry as f32 / full.height as f32,
        (rx + rw) as f32 / full.width as f32,
        (ry + rh) as f32 / full.height as f32,
    ];
    let mut notices = Vec::new();
    let unlimited = master_unlimited(
        &reduced,
        develop::filters::photo_dimensions(im),
        r_eff,
        ai_reduced.as_ref(),
        Part::Subrect {
            normalized,
            output: (out_w, out_h),
        },
        filters,
        &mut notices,
        cancel,
    )?;
    let (srgb, pro) = plan.apply_subrect_pair(
        &unlimited.image,
        region,
        [full.width, full.height],
        need_srgb,
        need_prophoto,
        unlimited.outside.as_deref(),
        cancel,
    )?;
    Ok((srgb, pro, notices))
}

/// Renders both the HDR master (with `HDRMaxValue` roll-off) and its Camera Raw–style
/// sRGB SDR rendition from a single pre-limit HDR master pass.
///
/// Used by gain-map export so the HDR master and Camera Raw SDR base share one
/// develop and finishing pass.
#[allow(clippy::too_many_arguments)]
pub fn render_hdr_and_camera_raw_sdr_with_filters(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    max_edge: u32,
    filters: &crate::develop::filters::ResolvedFilters,
    cancel: Cancel<'_>,
) -> Result<(
    crate::rendered::HdrImage,
    crate::develop::ExportImage,
    Vec<crate::develop::filters::FilterNotice>,
)> {
    let (im, ai) = develop::effective_base(im, r, ai);
    let stripped = stripped_visualize_range(r);
    let checked = stripped.as_ref().map(Recipe::checked).transpose()?;
    let r = checked.as_ref().unwrap_or(r);
    let mut notices = Vec::new();
    let unlimited = master_unlimited(
        im,
        develop::filters::photo_dimensions(im),
        r,
        ai,
        Part::Whole(max_edge),
        filters,
        &mut notices,
        cancel,
    )?;
    let base = crate::develop::sdr_tonemap::tone_map_hdr_to_sdr(
        &unlimited.image,
        &unlimited.recipe,
        crate::color::OutputSpace::Srgb,
        unlimited.outside.as_deref(),
        cancel,
    )?;
    let hdr = apply_hdr_limit(unlimited.image, unlimited.peak);
    Ok((hdr, base, notices))
}

/// The pre-limit HDR master of `part` of `im` (linear ProPhoto RGB, 1 = graphics white,
/// after sharpening, effects, finish filters, crop, and resize, before `HDRMaxValue`
/// roll-off).
struct UnlimitedMaster {
    image: crate::rendered::Rendered,
    peak: f32,
    geometry: Geometry,
    region: [u32; 4],
    recipe: crate::model::recipe::Recipe,
    /// Output-grid mask of pixels outside the photo (or panorama coverage), computed
    /// against the exact `CameraImage` that built `geometry` (reduced or full-size).
    outside: Option<Vec<bool>>,
}

/// Applies the HDR limit roll-off to a pre-limit HDR master buffer in place.
fn apply_hdr_limit(mut image: crate::rendered::Rendered, peak: f32) -> crate::rendered::HdrImage {
    for p in &mut image.pixels {
        *p = p.map(|v| crate::model::hdr::roll_off(v, peak));
    }
    crate::rendered::HdrImage {
        width: image.width,
        height: image.height,
        pixels: image.pixels,
        peak,
    }
}

/// The master of `part` of `im`; with `mark`, its pixels outside the photo are NaN,
/// marked on the grid it rendered (the region, or the whole photo at its output size).
#[allow(clippy::too_many_arguments)]
fn master(
    im: &CameraImage,
    photo_size: [u32; 2],
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    part: Part,
    mark: bool,
    filters: &crate::develop::filters::ResolvedFilters,
    runtime_notices: &mut Vec<crate::develop::filters::FilterNotice>,
    cancel: Cancel<'_>,
) -> Result<crate::rendered::HdrImage> {
    let unlimited = master_unlimited(
        im,
        photo_size,
        r,
        ai,
        part,
        filters,
        runtime_notices,
        cancel,
    )?;
    let mut out = apply_hdr_limit(unlimited.image, unlimited.peak);
    if mark && let Some(outside) = &unlimited.outside {
        for (p, &out_px) in out.pixels.iter_mut().zip(outside) {
            if out_px {
                *p = [f32::NAN; 3];
            }
        }
    }
    Ok(out)
}

/// Renders the pre-limit HDR master of `part` of `im` (through sharpening, grain,
/// vignette, finish filters, crop, and resize, stopping before `HDRMaxValue` roll-off).
#[allow(clippy::too_many_arguments)]
fn master_unlimited(
    im: &CameraImage,
    photo_size: [u32; 2],
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    part: Part,
    filters: &crate::develop::filters::ResolvedFilters,
    runtime_notices: &mut Vec<crate::develop::filters::FilterNotice>,
    cancel: Cancel<'_>,
) -> Result<UnlimitedMaster> {
    use crate::color::{srgb_decode, srgb_encode};
    check_hdr_master(im, r)?;
    let max_edge = part.max_edge();
    let mut recipe = r.resolved_hdr(&im.metadata);
    // An HDR file renders through the same stages as a raw, from the pseudo-scene of
    // its light, through its profile with a linear curve; an edit without a profile
    // has the Embedded profile, as a rendered file has no camera matrix to default
    // to. Its Exposure is a gain of that light, applied before, as Camera Raw
    // renders it.
    let scene;
    let (im, ai) = if im.metadata.hdr_source.is_some() {
        let gain = hdr_file_recipe(recipe.to_mut(), &im.metadata);
        scene = hdr_file_scene(im, gain)?;
        (&scene, None)
    } else {
        (im, ai)
    };
    let mut geometry = Geometry::new(im, &recipe, 0);
    let subrect_frame = match part {
        Part::Subrect {
            normalized: [nx0, ny0, nx1, ny1],
            output: (pw, ph),
        } => {
            geometry.subrect([nx0, ny0, nx1, ny1], pw, ph);
            let span_x = (nx1 - nx0).max(f32::EPSILON) as f64;
            let span_y = (ny1 - ny0).max(f32::EPSILON) as f64;
            let full_w = (pw as f64 / span_x).round().max(pw as f64) as u32;
            let full_h = (ph as f64 / span_y).round().max(ph as f64) as u32;
            let origin_x = (nx0 as f64 * full_w as f64).round().max(0.) as u32;
            let origin_y = (ny0 as f64 * full_h as f64).round().max(0.) as u32;
            Some((
                [origin_x, origin_y],
                [full_w.max(origin_x + pw), full_h.max(origin_y + ph)],
            ))
        }
        _ => None,
    };
    let [x, y, w, h] = part.region(&geometry)?;
    let resolved = Resolved { recipe, geometry };
    let source = resolved.source(im, ai, cancel, None)?;
    let r = resolved.recipe.as_ref();
    let g = resolved.geometry;
    // A region renders with the margin sharpening reads around it, as SDR regions do,
    // and is cropped to it after. Radii are the photo's: a reduced decode sizes them by
    // its photo scale, as SDR renders do.
    let scale = im.photo_scale();
    let sigma = Sharpener::new(r).sigma * scale;
    let defringe_radius = super::hdr_defringe::radius(im);
    let defringe_halo = if r.effects.defringe != [0.; 2] {
        defringe_radius
    } else {
        0
    };
    let (halo_x, halo_y, align) = pipeline_halo(r, filters, sigma, scale, defringe_halo);
    let base = expand_region([x, y, w, h], [g.width, g.height], halo_x, halo_y, align);
    let [left, top, _, _] = base;
    let (finish_origin, finish_full) = match subrect_frame {
        Some(([ox, oy], full)) => ([ox + left, oy + top], full),
        None => ([left, top], [g.width, g.height]),
    };
    let (toned, tonal_recipe) = local_stage(&source.image, &source, r, scale, cancel, None, None)?;
    let srgb = crate::color::OutputSpace::Srgb;
    let (mut out, weights) = develop::render_base(
        &toned,
        &tonal_recipe,
        &g,
        base,
        (finish_origin, finish_full),
        photo_size,
        0.,
        scale,
        filters,
        runtime_notices,
        cancel,
        None,
        srgb,
    )?;
    if filters.has_display() {
        filters.apply_cpu_hdr_prophoto(
            crate::model::filters::FilterStage::Display,
            &mut out.pixels,
            out.width as usize,
            out.height as usize,
            finish_origin,
            finish_full,
            photo_size,
            scale,
            weights.as_deref(),
            cancel,
            runtime_notices,
        )?;
    }
    super::hdr_defringe::apply(&mut out.pixels, out.width as usize, r, defringe_radius);
    // A mask's Sharpness and Noise finish the master as they finish SDR renders, on
    // its encoded values: they change detail, not tone.
    let local_finish = weights
        .as_ref()
        .is_some_and(|w| w.uses(&[slot::SHARPNESS, slot::NOISE]));
    check_cancel(cancel)?;
    let peak = r.hdr.peak();
    let encode = |p: &mut [f32; 3]| *p = p.map(|v| srgb_encode(v.max(0.)));
    let decode = |p: &mut [f32; 3]| *p = p.map(|v| srgb_decode(v.max(0.)));
    // Spatial vignette (Paint Overlay and HDR lightening) and grain follow sharpening,
    // before the crop to the region and resizing, as in SDR renders, on linear values.
    // Highlight Priority and Color Priority darkening already ran in S3 / S4.
    let spatial_vignette =
        crate::develop::effects::PostCropVignette::is_hdr_spatial_active(&r.effects);
    let mask_grain = weights.as_ref().is_some_and(|w| w.uses(&[slot::GRAIN]));
    let effects = r.effects.grain != 0. || mask_grain || spatial_vignette;
    let finish_effects = |out: &mut crate::rendered::Rendered| -> Result<()> {
        let response = if spatial_vignette {
            let neutral = develop::pipeline::hdr_neutral_response(toned.source(), &tonal_recipe);
            let neutral = anyhow::Context::context(neutral, "This edit renders no HDR master")?;
            Some(crate::develop::effects::HdrResponse::new(neutral))
        } else {
            None
        };
        crate::develop::effects::hdr_spatial_finish(
            out,
            r,
            finish_origin,
            finish_full,
            scale,
            response.as_ref(),
            weights.as_deref(),
        );
        Ok(())
    };
    let resized = if r.sharpening > 0.
        || local_finish
        || output_size(g.width, g.height, max_edge) != (g.width, g.height)
    {
        out.pixels.par_iter_mut().for_each(encode);
        let prophoto = crate::color::OutputSpace::ProPhoto;
        sharpen_unbounded(&mut out, r, sigma, weights.as_deref(), prophoto, cancel)?;
        local_noise(&mut out, weights.as_deref(), prophoto);
        if effects || filters.has_finish() {
            out.pixels.par_iter_mut().for_each(decode);
            if effects {
                finish_effects(&mut out)?;
            }
            if filters.has_finish() {
                filters.apply_cpu_hdr_prophoto(
                    crate::model::filters::FilterStage::Finish,
                    &mut out.pixels,
                    out.width as usize,
                    out.height as usize,
                    finish_origin,
                    finish_full,
                    photo_size,
                    scale,
                    weights.as_deref(),
                    cancel,
                    runtime_notices,
                )?;
            }
            out.pixels.par_iter_mut().for_each(encode);
        }
        let out = super::render::crop(out, [x - left, y - top, w, h]);
        let mut out = resize_unbounded(out, max_edge);
        out.pixels
            .par_iter_mut()
            .for_each(|p| *p = p.map(|v| srgb_decode(v.max(0.))));
        out
    } else {
        if effects {
            finish_effects(&mut out)?;
        }
        if filters.has_finish() {
            filters.apply_cpu_hdr_prophoto(
                crate::model::filters::FilterStage::Finish,
                &mut out.pixels,
                out.width as usize,
                out.height as usize,
                finish_origin,
                finish_full,
                photo_size,
                scale,
                weights.as_deref(),
                cancel,
                runtime_notices,
            )?;
        }
        super::render::crop(out, [x - left, y - top, w, h])
    };
    check_cancel(cancel)?;
    let recipe = resolved.recipe.into_owned();
    let outside = if g.uncovers() || im.metadata.coverage.is_some() {
        let mut on = g;
        let outside_region = match part {
            Part::Region(_) => [x, y, w, h],
            Part::Whole(_) | Part::Subrect { .. } => {
                (on.width, on.height) = (resized.width, resized.height);
                [0, 0, on.width, on.height]
            }
        };
        Some(crate::develop::pipeline::outside_photo(
            im,
            &recipe,
            &on,
            outside_region,
        ))
    } else {
        None
    };
    Ok(UnlimitedMaster {
        image: resized,
        peak,
        geometry: g,
        region: [x, y, w, h],
        recipe,
        outside,
    })
}

/// The recipe an HDR file's pseudo-scene ([`hdr_file_scene`]) renders with, from its
/// own resolved with HDR on: the profile (the Embedded one when the edit has none)
/// with a linear curve, and no Exposure, whose gain of the light it returns for the
/// scene to apply.
pub(crate) fn hdr_file_recipe(
    recipe: &mut crate::model::recipe::Recipe,
    metadata: &crate::camera_data::Metadata,
) -> f32 {
    let gain = recipe.exposure.exp2();
    recipe.exposure = 0.;
    let profile = match recipe.profile.as_deref() {
        Some(p) => p.for_hdr_light(),
        None => crate::camera_profiles::CameraProfile::embedded(metadata).for_hdr_light(),
    };
    recipe.profile = Some(std::sync::Arc::new(profile));
    gain
}

/// An HDR file as the scene its HDR master renders (docs/records/hdr-stage4-design.md):
/// its light through [`crate::develop::rendered::scene_from_light`], which the master
/// at the file's own settings (`Recipe::for_rendered`, the Embedded profile with a
/// linear curve) renders as the light again. `im` is the decoded photo or its preview reduction, which hold
/// the light; a working image doesn't, and a fact in its metadata alone renders
/// nothing. The scene carries no light of its own, so no stage can reach it. `gain`
/// scales the light first.
pub(crate) fn hdr_file_scene(im: &CameraImage, gain: f32) -> Result<CameraImage> {
    use anyhow::Context;
    let light = im.hdr().context("This HDR file's light was not decoded")?;
    Ok(CameraImage {
        width: light.width(),
        height: light.height(),
        recovered: Default::default(),
        pixels: light
            .pixels()
            .par_iter()
            .map(|p| crate::develop::rendered::scene_from_light(p.map(|v| v * gain)))
            .collect(),
        metadata: im.metadata.clone(),
        fast: im.fast,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera_data::Metadata;
    use crate::camera_profiles::CameraProfile;
    use crate::model::color_grading::Region;
    use crate::model::recipe::Recipe;

    /// A `w` × `h` HDR file whose light is `light(x, y)`, paired with its SDR
    /// rendition as the decoder pairs them.
    fn hdr_file(w: u32, h: u32, light: impl Fn(u32, u32) -> [f32; 3]) -> CameraImage {
        use crate::camera_data::{HdrLight, Source};
        let pixels: Vec<[f32; 3]> = (0..w * h).map(|i| light(i % w, i / w)).collect();
        let light = HdrLight::new(
            w,
            h,
            pixels.clone(),
            crate::color::hdr_output::HdrTransfer::Pq,
        )
        .unwrap();
        let metadata = Metadata {
            width: w,
            height: h,
            raw_width: w,
            raw_height: h,
            wb: [1.; 3],
            daylight_wb: [1.; 3],
            matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            source: Source::Rendered,
            ..Default::default()
        };
        CameraImage {
            width: w,
            height: h,
            recovered: Default::default(),
            pixels: pixels.iter().map(|p| p.map(|v| v.clamp(0., 1.))).collect(),
            metadata,
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        }
        .with_hdr(std::sync::Arc::new(light))
        .unwrap()
    }

    /// A negative conversion of an HDR file: its master is refused, by name, as the
    /// master applies Exposure to the light before anything reads it, so a conversion
    /// after it would run Exposure backwards. The SDR rendition converts the file's
    /// own values, Exposure after the conversion: +1 brightens it.
    #[test]
    fn an_hdr_files_master_refuses_a_negative_conversion() -> Result<()> {
        use crate::model::negative::{FilmType, NegativeConversion};
        let im = hdr_file(6, 4, |x, _| [0.05 + 0.1 * x as f32; 3]);
        let mut r = Recipe::for_new_rendered(&im.metadata);
        r.negative = Some(NegativeConversion {
            base: [0.8; 3],
            ..NegativeConversion::new(FilmType::BlackWhite)
        });
        let error = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER).unwrap_err();
        assert!(error.to_string().contains("negative conversion"), "{error}");
        let mut brighter = r.clone();
        brighter.exposure = 1.;
        let sdr = |r: &Recipe| crate::develop::render(&im, &r.checked().unwrap(), 0, Cancel::NEVER);
        let (at_0, at_1) = (sdr(&r)?, sdr(&brighter)?);
        assert!(
            at_1.pixels[3][1] > at_0.pixels[3][1],
            "{:?} {:?}",
            at_0.pixels[3],
            at_1.pixels[3]
        );
        Ok(())
    }

    /// An HDR file's master at its own settings is its light, above white and colored
    /// alike, within the pseudo-scene's precision (0.0001 stop); a negative channel
    /// renders as 0, as an HDR master never renders one. Exposure is a gain; Rotate
    /// turns it as the SDR rendition turns.
    #[test]
    fn an_hdr_files_master_is_its_light() -> Result<()> {
        let light = |x: u32, y: u32| match (x, y) {
            (0, 0) => [6., 6., 6.],
            (1, 0) => [-0.2, 0.4, 0.9],
            _ => [0.1 * x as f32, 0.05 * y as f32, 0.3],
        };
        let im = hdr_file(6, 4, light);
        let r = Recipe::for_new_rendered(&im.metadata);
        assert!(r.hdr.enabled, "an HDR file starts as an HDR edit");
        assert_eq!(r.hdr.limit, 3., "6 is past limit 2's knee");
        let out = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        assert_eq!((out.width, out.height), (6, 4));
        for (i, p) in out.pixels.iter().enumerate() {
            let want = light(i as u32 % 6, i as u32 / 6).map(|v| v.max(0.));
            assert!(
                (0..3).all(|c| (p[c] - want[c]).abs() <= 2e-4 * want[c].max(0.05)),
                "{i}: {p:?} against {want:?}"
            );
        }
        let mut brighter = r.clone();
        brighter.exposure = 1.;
        brighter.hdr.limit = 4.;
        let out = render_hdr(&im, &brighter.checked()?, None, 0, Cancel::NEVER)?;
        assert!(
            (out.pixels[0][0] / 12. - 1.).abs() < 2e-4,
            "{:?}",
            out.pixels[0]
        );
        let mut turned = r;
        turned.rotation = 1;
        let out = render_hdr(&im, &turned.checked()?, None, 0, Cancel::NEVER)?;
        let sdr = crate::develop::render(&im, &turned.checked()?, 0, Cancel::NEVER)?;
        assert_eq!((out.width, out.height), (sdr.width, sdr.height));
        assert_eq!((out.width, out.height), (4, 6));
        // The bright corner goes where the SDR rendition's goes.
        let brightest = |pixels: &[[f32; 3]]| {
            (0..pixels.len())
                .max_by(|a, b| pixels[*a][1].total_cmp(&pixels[*b][1]))
                .unwrap()
        };
        assert_eq!(brightest(&out.pixels), brightest(&sdr.pixels));
        Ok(())
    }

    /// Saturated light renders as itself too, within the precision of the color
    /// matrices the master's stages convert through, as a raw's do (f32, and published
    /// pairs inverse to about 1e-5): 1e-5 of the pixel's brightest channel. An edit
    /// without a profile renders as one with the Embedded profile.
    #[test]
    fn saturated_light_and_an_edit_without_a_profile_render_as_the_light() -> Result<()> {
        let colours = [
            [40., 1e-4, 1e-4],
            [0., 0., 40.],
            [3., 0.02, 0.4],
            [0.001, 0.3, 0.0002],
            [12., 11., 0.],
            [0.2, 0.2, 0.2],
        ];
        let im = hdr_file(6, 1, |x, _| colours[x as usize]);
        let r = Recipe::for_new_rendered(&im.metadata);
        let mut none = r.clone();
        none.profile = None;
        for r in [r, none] {
            let out = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
            for (p, want) in out.pixels.iter().zip(colours) {
                let top = want.iter().copied().fold(0f32, f32::max);
                assert!(
                    (0..3).all(|c| (p[c] - want[c]).abs() <= 2e-4 * want[c] + 1e-5 * top),
                    "{p:?} against {want:?}"
                );
            }
        }
        Ok(())
    }

    /// The fact that a photo is an HDR file renders nothing without its light: a
    /// working copy of the image has none.
    #[test]
    // The clone is what is tested: a working copy has no light.
    #[allow(clippy::redundant_clone)]
    fn an_hdr_files_working_copy_renders_no_master() -> Result<()> {
        let im = hdr_file(2, 2, |_, _| [2.; 3]);
        let r = Recipe::for_new_rendered(&im.metadata);
        let copy = im.clone();
        assert!(copy.metadata.hdr_source.is_some() && copy.hdr().is_none());
        assert!(render_hdr(&copy, &r.checked()?, None, 0, Cancel::NEVER).is_err());
        Ok(())
    }

    /// Grays at the scene values `levels` (white-balanced camera values, which the
    /// camera matrix profile renders neutral), one per column of a strip 8 pixels
    /// high.
    fn grays(levels: &[f32]) -> CameraImage {
        patches(&levels.iter().map(|v| [*v; 3]).collect::<Vec<_>>())
    }
    /// The scene colors `colors` (white-balanced camera values), one per 8-pixel
    /// column of a strip 8 pixels high.
    fn patches(colors: &[[f32; 3]]) -> CameraImage {
        let (w, h) = (colors.len() as u32 * 8, 8);
        let metadata = Metadata {
            width: w,
            height: h,
            wb: [1.; 3],
            daylight_wb: [1.; 3],
            matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            ..Default::default()
        };
        CameraImage {
            width: w,
            height: h,
            recovered: Default::default(),
            pixels: (0..w * h).map(|i| colors[(i % w / 8) as usize]).collect(),
            metadata,
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        }
    }
    fn hdr_recipe(im: &CameraImage) -> Recipe {
        let mut r = Recipe {
            profile: CameraProfile::camera_matrix_default(&im.metadata).map(std::sync::Arc::new),
            sharpening: 0.,
            ..Default::default()
        };
        r.hdr.enabled = true;
        r.hdr.limit = 8.;
        r
    }
    fn centre(out: &crate::rendered::HdrImage, column: usize) -> f32 {
        let p = out.pixels[4 * out.width as usize + column * 8 + 4];
        crate::develop::scene_tone::luminance(p)
    }

    /// The default HDR render of a gray ramp through the ACR3 curve is Camera Raw
    /// 18.7's (measured at HDR limit 8; scene values after the S3 toe), and the SDR
    /// renders of the same edit stay SDR.
    #[test]
    fn an_hdr_master_extends_above_white_as_camera_raw_does() -> anyhow::Result<()> {
        let levels = [0.1887, 0.4789, 1.2006, 4.064];
        let measured = [0.408, 1.004, 3.571, 21.277];
        let im = grays(&levels);
        let r = hdr_recipe(&im);
        let out = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        for (i, expected) in measured.iter().enumerate() {
            let got = centre(&out, i);
            assert!(
                (got / expected).log2().abs() < 0.05,
                "{i}: {got} {expected}"
            );
        }
        let sdr = crate::develop::render(&im, &r.checked()?, 0, Cancel::NEVER)?;
        assert!(sdr.pixels.iter().flatten().all(|v| (0. ..=1.).contains(v)));
        let mut off = r;
        off.hdr.enabled = false;
        let plain = crate::develop::render(&im, &off.checked()?, 0, Cancel::NEVER)?;
        assert_eq!(
            sdr.pixels, plain.pixels,
            "the SDR rendition is the edit with HDR off"
        );
        Ok(())
    }

    /// The SDR rendition's sliders render on an HDR edit's SDR rendition, as Camera Raw
    /// 18.7 changes its own (Brightness +50 about half a stop brighter, −50 darker), and
    /// never on its master; an edit with HDR off keeps them unrendered, as Camera Raw
    /// keeps values set while HDR was off.
    #[test]
    fn the_sdr_rendition_renders_its_own_sliders() -> anyhow::Result<()> {
        let im = grays(&[0.05, 0.18, 0.4]);
        let r = hdr_recipe(&im);
        let sdr = |r: &Recipe| crate::develop::render(&im, &r.checked().unwrap(), 0, Cancel::NEVER);
        // The darkest patch's luminance, where Brightness ±50 moves about half a stop.
        let mean = |out: &crate::rendered::Rendered| {
            crate::color::luminance(
                out.pixels[4 * out.width as usize + 4].map(crate::color::srgb_decode),
            )
        };
        let plain = sdr(&r)?;
        let master = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        let mut brighter = r.clone();
        brighter.hdr.sdr.brightness = 0.5;
        let lifted = sdr(&brighter)?;
        let stops = (mean(&lifted) / mean(&plain)).log2();
        assert!((0.4..0.6).contains(&stops), "{stops}");
        assert_eq!(
            render_hdr(&im, &brighter.checked()?, None, 0, Cancel::NEVER)?.pixels,
            master.pixels
        );
        brighter.hdr.sdr.brightness = -0.5;
        let stops = (mean(&sdr(&brighter)?) / mean(&plain)).log2();
        assert!((-0.6..-0.4).contains(&stops), "{stops}");
        // Beyond the measured range none renders.
        brighter.hdr.sdr.brightness = -0.8;
        assert_eq!(sdr(&brighter)?.pixels, plain.pixels);
        // HDR off: the values are kept, not rendered.
        let mut off = r;
        off.hdr.enabled = false;
        let unedited = sdr(&off)?;
        off.hdr.sdr.brightness = 0.5;
        assert_eq!(sdr(&off)?.pixels, unedited.pixels);
        Ok(())
    }

    /// The limit bounds every channel, Exposure scales the master, and an SDR rendition
    /// control never changes it.
    #[test]
    fn the_limit_bounds_the_master_and_exposure_scales_it() -> anyhow::Result<()> {
        let im = grays(&[0.5, 2., 8., 64.]);
        let mut r = hdr_recipe(&im);
        r.hdr.limit = 2.;
        let out = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        assert_eq!(out.peak, 4.);
        assert!(out.pixels.iter().flatten().all(|v| *v <= 4. && *v >= 0.));
        assert!(centre(&out, 3) > 3.8);
        r.hdr.limit = 8.;
        let base = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        r.exposure = 1.;
        let brighter = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        assert!(centre(&brighter, 1) > centre(&base, 1) * 1.5);
        r.exposure = 0.;
        Ok(())
    }

    /// An adjustment or look without a measured HDR rendering refuses the master, not
    /// the edit: its SDR rendition renders it.
    #[test]
    fn unmeasured_adjustments_and_looks_refuse_the_hdr_master() -> anyhow::Result<()> {
        let im = grays(&[0.5]);
        let master = |r: &Recipe| render_hdr(&im, &r.checked().unwrap(), None, 0, Cancel::NEVER);
        let mut r = hdr_recipe(&im);
        r.effects.clarity = 0.6;
        let error = master(&r).unwrap_err().to_string();
        assert!(error.contains("not supported in HDR"), "{error}");
        crate::develop::render(&im, &r.checked()?, 0, Cancel::NEVER)?;
        r.effects.clarity = 0.;
        // The SDR rendition's sliders never change the master, as in Camera Raw 18.7:
        // it renders with them, bit for bit as without.
        let without = master(&r)?;
        r.hdr.sdr.brightness = 0.2;
        r.hdr.sdr.blend = -0.4;
        r.hdr.sdr.clarity = 0.6;
        assert_eq!(master(&r)?.pixels, without.pixels);
        r.hdr.sdr = Default::default();
        // A look renders its master at any Profile Amount and with an RGB table; a
        // setting of its own that the master doesn't render refuses it.
        r.profile = Some(std::sync::Arc::new(CameraProfile::creative_for_test(
            &im.metadata,
        )));
        master(&r)?;
        r.profile_amount = 0.5;
        master(&r)?;
        r.profile_amount = 1.;
        let rgb = CameraProfile::creative_for_test(&im.metadata).with_test_rgb_tables();
        r.profile = Some(std::sync::Arc::new(rgb[0].clone()));
        master(&r)?;
        // A look's Clarity +10 (Adobe Vivid's) renders; above +50 it refuses.
        let mut clarity = rgb[0].clone();
        clarity.enhanced.as_mut().unwrap().clarity = 0.1;
        r.profile = Some(std::sync::Arc::new(clarity.clone()));
        master(&r)?;
        clarity.enhanced.as_mut().unwrap().clarity = 0.6;
        r.profile = Some(std::sync::Arc::new(clarity));
        let error = master(&r).unwrap_err().to_string();
        assert!(error.contains("which the look sets"), "{error}");
        crate::develop::render(&im, &r.checked()?, 0, Cancel::NEVER)?;
        Ok(())
    }

    /// Red Eye renders in the master as in its SDR rendition: it corrects the camera's
    /// samples before tone, so a red pupil turns to the same dark neutral in both, and
    /// light above white elsewhere stays.
    #[test]
    fn red_eye_renders_in_the_master() -> anyhow::Result<()> {
        use crate::model::image_frame::ImageFrame;
        use crate::model::red_eye::{EyeKind, RedEyeOp};
        let im = patches(&[[3., 3., 3.], [0.6, 0.05, 0.04], [0.2, 0.2, 0.2]]);
        let mut r = hdr_recipe(&im);
        let plain = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        let frame = ImageFrame::new(&im);
        let side = 3. / frame.long_edge();
        r.red_eye = vec![RedEyeOp {
            kind: EyeKind::Red,
            center: frame.to_image(12., 4.),
            radius: [side, side],
            correlation: 0.,
            pupil_size: 0.5,
            darken: 0.5,
        }]
        .into();
        let fixed = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        let at = |out: &crate::rendered::HdrImage, column: usize| {
            out.pixels[4 * out.width as usize + column * 8 + 4]
        };
        let (p, q) = (at(&fixed, 1), at(&plain, 1));
        assert!(p[0] < 0.5 * q[0] && p[0] < 1.3 * p[1], "{p:?} {q:?}");
        assert_eq!(at(&fixed, 0), at(&plain, 0), "light above white stays");
        let sdr = crate::develop::render(&im, &r.checked()?, 0, Cancel::NEVER)?;
        let s = sdr.pixels[4 * sdr.width as usize + 8 + 4];
        assert!(s[0] < 1.3 * s[1], "{s:?}");
        Ok(())
    }

    /// A look's split toning renders in the master as color grading does, in its HDR
    /// domain: it tints the master's grays below and above white, and stays finite.
    #[test]
    fn a_looks_split_toning_renders_in_the_master() -> anyhow::Result<()> {
        let im = grays(&[0.05, 0.3, 1.2, 40.]);
        let mut r = hdr_recipe(&im);
        let look = CameraProfile::creative_for_test(&im.metadata);
        r.profile = Some(std::sync::Arc::new(look.clone()));
        let plain = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        let mut toned = look;
        toned.enhanced.as_mut().unwrap().settings.toning = Some(crate::camera_profiles::Toning {
            shadows: [210. / 360., 0.4],
            highlights: [50. / 360., 0.3],
            balance: 0.,
        });
        r.profile = Some(std::sync::Arc::new(toned));
        let out = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        let at =
            |o: &crate::rendered::HdrImage, k: usize| o.pixels[4 * o.width as usize + k * 8 + 4];
        let tint = |p: [f32; 3]| p[2] / p[0];
        assert!(
            tint(at(&out, 0)) > 1.05 * tint(at(&plain, 0)),
            "cool shadows"
        );
        assert!(
            tint(at(&out, 2)) < tint(at(&plain, 2)) / 1.02,
            "warm highlights"
        );
        assert!(
            out.pixels
                .iter()
                .flatten()
                .all(|v| v.is_finite() && *v >= 0.)
        );
        Ok(())
    }

    /// A `.cube` look's RGB table renders a gray ramp through the ACR3 curve as Camera
    /// Raw 18.7 renders it at HDR limit 8: on overrange-encoded values, and above 16
    /// times white with the light beyond added back (the levels' default renders are
    /// those of `an_hdr_master_extends_above_white_as_camera_raw_does`).
    #[test]
    fn an_rgb_table_renders_as_camera_raw_renders_it() -> anyhow::Result<()> {
        let im = grays(&[0.1887, 0.4789, 1.2006, 4.064]);
        // scripts/corpus/synthetic-cubes.py's 1D cube: a curve for each channel.
        let mut cube = String::from("LUT_1D_SIZE 1024\n");
        for i in 0..1024 {
            let v = i as f64 / 1023.;
            let rgb = [
                0.05 + 0.9 * v.powf(0.85),
                v + 0.06 * (std::f64::consts::TAU * v).sin(),
                0.1 + 0.75 * v,
            ];
            cube += &format!("{:.6} {:.6} {:.6}\n", rgb[0], rgb[1], rgb[2]);
        }
        let mut r = hdr_recipe(&im);
        let look = r.profile.as_deref().unwrap().with_cube_for_test(&cube)?;
        r.profile = Some(std::sync::Arc::new(look));
        let out = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        for (i, expected) in [0.3832, 0.7807, 2.5065, 17.2935].iter().enumerate() {
            let got = centre(&out, i);
            assert!(
                (got / expected).log2().abs() < 0.05,
                "{i}: {got} {expected}"
            );
        }
        Ok(())
    }

    /// A look's table and curve render a gray ramp through the ACR3 curve as Camera
    /// Raw 18.7 renders them at HDR limit 8: an S curve lifts values above white, and
    /// a table that scales value by 1 − 0.3 v over eight divisions looks it up on
    /// overrange-encoded values.
    #[test]
    fn a_looks_table_and_curve_render_as_camera_raw_renders_them() -> anyhow::Result<()> {
        let levels = [0.183, 0.5055, 0.9785, 1.9928];
        let im = grays(&levels);
        let s = [
            [0., 0.],
            [64., 44.],
            [128., 132.],
            [192., 214.],
            [255., 255.],
        ]
        .map(|p: [f32; 2]| p.map(|v| v / 255.));
        let identity = [[0., 0.], [1., 1.]];
        let base = hdr_recipe(&im).profile.unwrap().as_ref().clone();
        for (look, measured) in [
            (
                base.clone().with_test_look(1, |_| 1., &s),
                [0.4946, 1.3018, 3.2835, 10.3142],
            ),
            (
                base.with_test_look(8, |v| 1. - 0.3 * v, &identity),
                [0.3665, 0.9066, 1.6358, 3.3036],
            ),
        ] {
            let mut r = hdr_recipe(&im);
            r.profile = Some(std::sync::Arc::new(look));
            let out = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
            for (i, expected) in measured.iter().enumerate() {
                let got = centre(&out, i);
                assert!(
                    (got / expected).log2().abs() < 0.07,
                    "{i}: {got} {expected}"
                );
            }
        }
        Ok(())
    }

    /// Contrast renders the master: positive Contrast lifts the light above white and
    /// negative Contrast pulls it toward the pivot, up to four stops above white (the
    /// ACR3 curve renders scene 0.5 and 2 at about 1 and 8).
    #[test]
    fn contrast_renders_the_hdr_master() -> anyhow::Result<()> {
        let im = grays(&[0.05, 0.5, 2.]);
        let mut r = hdr_recipe(&im);
        let plain = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        r.contrast = 0.5;
        let more = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        r.contrast = -0.5;
        let less = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        for i in 1..3 {
            assert!(centre(&more, i) > centre(&plain, i) * 1.05, "{i}");
            assert!(centre(&less, i) < centre(&plain, i) * 0.95, "{i}");
        }
        assert!(centre(&less, 0) > centre(&plain, 0));
        Ok(())
    }

    /// The point and parametric curves render a gray ramp through the ACR3 curve as
    /// Camera Raw 18.7 renders them at HDR limit 8: the point curve on encoded values,
    /// continued along its end slope above white, and the parametric curve over an
    /// axis that ends four stops above white.
    #[test]
    fn tone_curves_render_as_camera_raw_renders_them() -> anyhow::Result<()> {
        let levels = [0.183, 0.5055, 0.9785, 1.9928];
        let im = grays(&levels);
        let curve = |points: &[[f32; 2]]| crate::color::curve::ToneCurve {
            points: points.iter().map(|p| p.map(|v| v / 255.)).collect(),
            ..Default::default()
        };
        type Edit = Box<dyn Fn(&mut Recipe)>;
        let cases: [(Edit, [f32; 4]); 6] = [
            (Box::new(|_| {}), [0.3874, 1.0562, 2.5542, 7.8706]),
            (
                Box::new(move |r| {
                    r.curve = curve(&[
                        [0., 0.],
                        [64., 44.],
                        [128., 132.],
                        [192., 214.],
                        [255., 255.],
                    ])
                }),
                [0.4944, 1.0277, 1.5596, 2.6163],
            ),
            (
                Box::new(move |r| r.curve = curve(&[[0., 0.], [128., 100.], [255., 255.]])),
                [0.2739, 1.0757, 3.6125, 16.8747],
            ),
            (
                Box::new(|r| r.effects.parametric[3] = 0.5),
                [0.3874, 1.0601, 3.2286, 11.704],
            ),
            (
                Box::new(|r| r.effects.parametric[1] = 0.5),
                [0.6632, 1.5458, 3.2201, 8.1988],
            ),
            (
                Box::new(|r| r.effects.parametric[2] = -0.5),
                [0.3021, 0.7113, 1.4565, 5.1187],
            ),
        ];
        for (n, (edit, measured)) in cases.into_iter().enumerate() {
            let mut r = hdr_recipe(&im);
            edit(&mut r);
            let out = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
            for (i, expected) in measured.iter().enumerate() {
                let got = centre(&out, i);
                assert!(
                    (got / expected).log2().abs() < 0.07,
                    "case {n}, {i}: {got} {expected}"
                );
            }
        }
        Ok(())
    }

    /// A curve that ends steeply extends far past every limit; the master stays finite
    /// through sharpening and resizing and rolls off to the limit, not black.
    #[test]
    fn a_steep_curve_rolls_off_to_the_limit_through_sharpening_and_resizing() -> anyhow::Result<()>
    {
        // All above white after the ACR3 curve, so on the curve's extension.
        let im = grays(&[0.5, 2., 8.]);
        let mut r = hdr_recipe(&im);
        r.hdr.limit = 4.;
        r.curve.points = vec![[0.99, 0.], [1., 1.]];
        r.sharpening = 0.5;
        for max_edge in [0, 12] {
            let out = render_hdr(&im, &r.checked()?, None, max_edge, Cancel::NEVER)?;
            // Every gray renders near the limit: none is lost to NaN.
            let darkest = out.pixels.iter().flatten().fold(f32::MAX, |a, v| a.min(*v));
            assert!(darkest > out.peak * 0.9, "{max_edge}: {darkest}");
            assert!(out.pixels.iter().flatten().all(|v| v.is_finite()));
        }
        Ok(())
    }

    /// Strong but valid Levels extend far past every limit; with sharpening the master
    /// stays finite and rolls off to the limit, not to black.
    #[test]
    fn strong_levels_roll_off_to_the_limit_through_sharpening() -> anyhow::Result<()> {
        let im = grays(&[1., 4., 16.]);
        let mut r = hdr_recipe(&im);
        (r.black_point, r.white_point, r.midtone) = (0.8, 1., 0.1);
        r.sharpening = 0.5;
        let out = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        let darkest = out.pixels.iter().flatten().fold(f32::MAX, |a, v| a.min(*v));
        assert!(darkest > out.peak * 0.9, "{darkest}");
        Ok(())
    }

    /// Levels renders in the master as a point curve of its shape: on encoded values,
    /// as in SDR up to white and along its slope at white above it.
    #[test]
    fn levels_render_in_the_master_as_a_curve_of_their_shape() -> anyhow::Result<()> {
        use crate::color::hdr_curve::{decode, encode, levels};
        let im = grays(&[0.1, 0.5, 1.2, 4.]);
        let r = hdr_recipe(&im);
        let plain = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        for (black, white, midtone) in [(0.05, 1., 1.3), (0., 0.9, 0.8)] {
            let mut edit = r.clone();
            (edit.black_point, edit.white_point, edit.midtone) = (black, white, midtone);
            let out = render_hdr(&im, &edit.checked()?, None, 0, Cancel::NEVER)?;
            for i in 0..4 {
                let want = decode(levels(encode(centre(&plain, i)), black, white, midtone));
                let got = centre(&out, i);
                assert!((got / want - 1.).abs() < 1e-3, "{i}: {got} {want}");
            }
        }
        Ok(())
    }

    /// A channel's point curve renders in the master after the master curve, on that
    /// channel of encoded ProPhoto RGB, along its end slope above white and within 16
    /// (`HdrChannelCurve`); the other channels keep the master curve's output.
    #[test]
    fn channel_curves_render_on_their_own_channel_after_the_master_curve() -> anyhow::Result<()> {
        use crate::color::curve::ToneCurve;
        use crate::color::hdr_curve::{HdrChannelCurve, decode, encode};
        let im = grays(&[0.2, 0.5, 1.2, 4., 16.]);
        let mut r = hdr_recipe(&im);
        r.curve.points = vec![[0., 0.], [0.5, 0.55], [1., 1.]];
        let plain = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        let at = |out: &crate::rendered::HdrImage, i: usize| {
            out.pixels[4 * out.width as usize + i * 8 + 4]
        };
        let red = ToneCurve {
            points: vec![[0., 0.], [0.5, 0.63], [1., 1.]],
            ..Default::default()
        };
        let blue = ToneCurve {
            points: vec![[0., 0.], [0.5, 0.39], [1., 1.]],
            ..Default::default()
        };
        r.effects.channels[0] = red.clone();
        r.effects.channels[2] = blue.clone();
        let out = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        let curves = [&red, &blue].map(HdrChannelCurve::new);
        for i in 0..5 {
            let (p, q) = (at(&plain, i), at(&out, i));
            let want = [
                decode(curves[0].evaluate(encode(p[0]))),
                p[1],
                decode(curves[1].evaluate(encode(p[2]))),
            ];
            for c in 0..3 {
                assert!(
                    (q[c] / want[c] - 1.).abs() < 1e-3,
                    "{i}, channel {c}: {} against {}",
                    q[c],
                    want[c]
                );
            }
        }
        // The darkening blue curve ends steeper than the identity, and holds at 16.
        assert!(at(&out, 3)[2] > at(&plain, 3)[2]);
        assert!((at(&out, 4)[2] - 16.).abs() < 0.01, "{:?}", at(&out, 4));
        Ok(())
    }

    /// Issue 949: a look's Red, Green and Blue curves render in the master after the
    /// user's curves, the user's channel curves included, each on its own channel by
    /// the rule of a look's curve ([`crate::camera_profiles::hdr_look::LookTone`]), as
    /// Camera Raw 18.7 renders them at HDR limit 8: a curve that ends at white holds
    /// its channel at 16, one that ends below white goes on along its slope.
    #[test]
    fn a_looks_channel_curves_render_after_the_users_curves() -> anyhow::Result<()> {
        use crate::camera_profiles::hdr_look::{LookTone, decode, encode};
        use crate::color::curve::{CurveLut, ToneCurve};
        let im = grays(&[0.02, 0.2, 0.5, 1.2, 4., 30.]);
        let at = |out: &crate::rendered::HdrImage, i: usize| {
            out.pixels[4 * out.width as usize + i * 8 + 4]
        };
        let points = |p: &[[f32; 2]]| p.iter().map(|p| p.map(|v| v / 255.)).collect::<Vec<_>>();
        // `tests/corpus/looks/synthetic-channels.xmp`'s curves.
        let channels = [
            points(&[[0., 30.], [128., 150.], [255., 255.]]),
            points(&[[0., 0.], [64., 50.], [192., 210.], [255., 255.]]),
            points(&[[0., 0.], [128., 110.], [255., 230.]]),
        ];
        let base = hdr_recipe(&im).profile.unwrap().as_ref().clone();
        let plain_look = base.with_test_look(1, |_| 1., &[[0., 0.], [1., 1.]]);
        let looked = plain_look
            .clone()
            .with_test_look_channels(channels.each_ref().map(|c| c.as_slice()));
        let mut r = hdr_recipe(&im);
        r.effects.channels[0].points = points(&[[0., 0.], [128., 100.], [255., 255.]]);
        r.profile = Some(std::sync::Arc::new(plain_look));
        let plain = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        r.profile = Some(std::sync::Arc::new(looked));
        let out = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        let curves = channels.each_ref().map(|c| {
            CurveLut::new(&ToneCurve {
                points: c.clone(),
                ..Default::default()
            })
        });
        for i in 0..6 {
            let (p, q) = (at(&plain, i), at(&out, i));
            for c in 0..3 {
                let want = decode(LookTone::of(&curves[c]).evaluate(&curves[c], encode(p[c])));
                assert!(
                    (q[c] / want - 1.).abs() < 1e-3,
                    "{i}, channel {c}: {} against {want}",
                    q[c]
                );
            }
        }
        // Red and green end at white and hold at 16; blue ends at 230 and goes on.
        let top = at(&out, 5);
        assert!(
            (top[0] - 16.).abs() < 1e-3 && (top[1] - 16.).abs() < 1e-3,
            "{top:?}"
        );
        assert!(top[2] > at(&out, 4)[2] * 1.5, "{top:?}");
        Ok(())
    }

    /// The color stage renders above white as Camera Raw 18.7 renders it in HDR
    /// (docs/hdr.md#the-color-stage): Saturation changes a color's saturation as much
    /// at 20 times white as at a quarter of it, Vibrance's brightening leaves colors
    /// above white alone, a black & white master is gray and unclipped, and
    /// Calibration and band Luminance render.
    #[test]
    fn the_colour_stage_renders_above_white_as_camera_raw_does() -> anyhow::Result<()> {
        // An orange that the ACR3 curve renders at about a quarter of white, and with
        // Exposure +5 at about 20 times white.
        let im = patches(&[[0.1, 0.08, 0.07]]);
        // The patch's color, HSV saturation and luminance (linear ProPhoto RGB).
        let colour = |out: &crate::rendered::HdrImage| {
            let p = out.pixels[4 * out.width as usize + 4];
            let max = p.into_iter().fold(0f32, f32::max);
            let min = p.into_iter().fold(f32::INFINITY, f32::min);
            (
                p,
                (max - min) / max,
                crate::develop::scene_tone::luminance(p),
            )
        };
        let at = |exposure: f32, edit: fn(&mut Recipe)| {
            let mut r = hdr_recipe(&im);
            r.exposure = exposure;
            edit(&mut r);
            render_hdr(&im, &r.checked().unwrap(), None, 0, Cancel::NEVER).map(|o| colour(&o))
        };
        let both =
            |edit: fn(&mut Recipe)| -> anyhow::Result<_> { Ok([at(0., edit)?, at(5., edit)?]) };
        let [(_, s_low, y_low), (base_high, s_high, y_high)] = both(|_| {})?;
        assert!(y_low < 0.5 && y_high > 8., "{y_low} {y_high}");

        // With Contrast, Saturation follows it, as in SDR's color stage.
        let [_, (p, _, _)] = both(|r| {
            r.contrast = 0.3;
            r.saturation = 0.3;
        })?;
        let [_, (q, _, _)] = both(|r| r.contrast = 0.3)?;
        assert!(p != q && p.iter().all(|v| v.is_finite()), "{p:?} {q:?}");
        // And the point curve, too.
        let [_, (p, _, _)] = both(|r| {
            r.curve.points = vec![[0., 0.], [0.5, 0.6], [1., 1.]];
            r.saturation = 0.3;
        })?;
        let [_, (q, _, _)] = both(|r| r.curve.points = vec![[0., 0.], [0.5, 0.6], [1., 1.]])?;
        assert!(p != q && p.iter().all(|v| v.is_finite()), "{p:?} {q:?}");

        let [(_, low, _), (_, high, _)] = both(|r| r.saturation = 1.)?;
        let [low, high] = [low / s_low, high / s_high];
        assert!(
            low > 1.2 && (high / low - 1.).abs() < 0.03,
            "{low} {high} ({s_low} {s_high})"
        );

        // Vibrance's change to HSV value, the brightest channel.
        let value = |p: [f32; 3]| p.into_iter().fold(0f32, f32::max);
        let [(base_low, _, _), _] = both(|_| {})?;
        let [(low, _, _), (high, _, _)] = both(|r| r.vibrance = 1.)?;
        let [low, high] = [value(low) / value(base_low), value(high) / value(base_high)];
        assert!(low > 1.02 && (high - 1.).abs() < 0.01, "{low} {high}");
        // Band Luminance brightens the orange at a quarter of white and leaves its
        // value alone at 20 times white, at any amount of either sign.
        let edits: [fn(&mut Recipe); 2] = [|r| r.hsl[1][2] = 0.4, |r| r.hsl[1][2] = 1.];
        for edit in edits {
            let [(low, _, _), (high, _, _)] = both(edit)?;
            assert!(value(low) > value(base_low) * 1.002, "{low:?} {base_low:?}");
            assert!(
                (value(high) / value(base_high) - 1.).abs() < 1e-3,
                "{high:?} {base_high:?}"
            );
        }
        let [(low, _, _), _] = both(|r| r.hsl[1][2] = -1.)?;
        assert!(value(low) < value(base_low) * 0.995, "{low:?} {base_low:?}");

        let [_, (p, _, y)] = both(|r| r.effects.monochrome = true)?;
        assert!(p.iter().all(|v| (v - p[0]).abs() < 1e-3 * p[0]), "{p:?}");
        assert!(y > 8., "{y}");

        let [_, (p, _, _)] = both(|r| r.effects.calibration[0] = [0.6, -0.4])?;
        assert!(
            (0..3).any(|c| (p[c] / base_high[c] - 1.).abs() > 0.1),
            "{p:?} {base_high:?}"
        );
        Ok(())
    }

    /// Color grading renders in the master as Camera Raw 18.7 renders it
    /// (docs/hdr.md#color-grading): the SDR curves in a domain that compresses the HDR
    /// range, so Highlights tint and lift most a few stops above white, every region
    /// fades out by 16 times white, and Highlights darkening keeps darkening up to it.
    #[test]
    fn colour_grading_spreads_its_regions_over_the_hdr_range() -> anyhow::Result<()> {
        // Gray scene values the ACR3 curve's HDR extension renders at about 0.05,
        // 3 and 16 times white.
        let levels = [0.03, 0.9, 3.5];
        let im = grays(&levels);
        let render = |edit: fn(&mut Recipe)| -> anyhow::Result<Vec<[f32; 3]>> {
            let mut r = hdr_recipe(&im);
            edit(&mut r);
            let out = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
            Ok((0..levels.len())
                .map(|k| out.pixels[4 * out.width as usize + k * 8 + 4])
                .collect())
        };
        let base = render(|_| {})?;
        let y = |p: [f32; 3]| crate::develop::scene_tone::luminance(p);
        assert!(
            y(base[0]) < 0.1 && (2. ..5.).contains(&y(base[1])) && y(base[2]) > 12.,
            "{base:?}"
        );
        let gain = |p: &[[f32; 3]], k: usize| y(p[k]) / y(base[k]);
        // Highlights Luminance +50: Camera Raw's ×1.60 near three times white (SDR's
        // largest gain is ×1.15, at half of white), ×1.02 in the shadows.
        let lifted = render(|r| *Region::Highlights.grade_mut(r) = [0., 0., 0.5])?;
        assert!((1.4..1.8).contains(&gain(&lifted, 1)), "{lifted:?}");
        assert!(gain(&lifted, 0) < 1.05, "{lifted:?}");
        // Highlights Luminance −50: still darkening near 16 times white.
        let darker = render(|r| *Region::Highlights.grade_mut(r) = [0., 0., -0.5])?;
        assert!(gain(&darker, 2) < 0.6, "{darker:?}");
        // A blue Highlights tint is strong above white and nothing turns negative or
        // infinite.
        let blue = render(|r| *Region::Highlights.grade_mut(r) = [210. / 360., 0.5, 0.])?;
        let ratio = |p: [f32; 3]| p[2] / p[0];
        assert!(ratio(blue[1]) > 1.5 * ratio(base[1]), "{blue:?}");
        assert!(blue.iter().flatten().all(|v| v.is_finite() && *v >= 0.));
        // Global's lift is a gain from the shadows to above white.
        let global = render(|r| *Region::Global.grade_mut(r) = [0., 0., 0.5])?;
        assert!(
            (gain(&global, 0) / gain(&global, 1) - 1.).abs() < 0.05,
            "{global:?}"
        );
        Ok(())
    }

    /// The post-crop vignette and grain render in the master (docs/hdr.md#vignette-and-grain):
    /// the vignette leaves the frame's middle alone and changes its corners, above
    /// white too, a 100% region renders them as the whole master does there, and the
    /// GPU leaves them to the CPU.
    #[test]
    fn vignette_and_grain_render_in_the_master() -> Result<()> {
        use crate::develop::pipeline::pixel_params::supported_hdr;
        let im = grays(&[2.; 8]);
        let mut r = hdr_recipe(&im);
        r.sharpening = 0.4;
        let base = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        let at =
            |o: &crate::rendered::HdrImage, x: u32, y: u32| o.pixels[(y * o.width + x) as usize][1];
        assert!(at(&base, 0, 0) > 4., "{}", at(&base, 0, 0));
        for style in [
            crate::model::effects::VignetteStyle::PaintOverlay,
            crate::model::effects::VignetteStyle::HighlightPriority,
            crate::model::effects::VignetteStyle::ColorPriority,
        ] {
            let mut v = r.clone();
            v.effects.vignette = -0.6;
            v.effects.vignette_style = style;
            assert!(
                !supported_hdr(
                    &v,
                    &im.metadata,
                    &crate::develop::filters::ResolvedFilters::none()
                ),
                "the GPU leaves it to the CPU"
            );
            let v = v.checked()?;
            let out = render_hdr(&im, &v, None, 0, Cancel::NEVER)?;
            let (w, h) = (out.width, out.height);
            assert!((at(&out, w / 2, h / 2) / at(&base, w / 2, h / 2) - 1.).abs() < 0.02);
            assert!(at(&out, 0, 0) < 0.8 * at(&base, 0, 0), "{style:?}");
            let region = render_hdr_region(&im, &v, None, [40, 1, 24, 6], Cancel::NEVER)?;
            for row in 0..6 {
                for col in 0..24 {
                    let a = out.pixels[((1 + row) * w + 40 + col) as usize];
                    let b = region.pixels[(row * 24 + col) as usize];
                    assert!(
                        (0..3).all(|c| (a[c] - b[c]).abs() <= 1e-4 * a[c].max(1.)),
                        "{a:?} {b:?}"
                    );
                }
            }
        }
        let mut grain = r;
        grain.effects.grain = 0.6;
        let out = render_hdr(&im, &grain.checked()?, None, 0, Cancel::NEVER)?;
        let spread = out
            .pixels
            .iter()
            .map(|p| (p[1] - at(&base, 0, 0)).abs())
            .fold(0f32, f32::max);
        assert!(
            spread > 0.05
                && out
                    .pixels
                    .iter()
                    .flatten()
                    .all(|v| v.is_finite() && *v >= 0.)
        );
        Ok(())
    }

    /// A mask's own Point Color and Grain render in the master what the photo's render,
    /// inside the mask only, a region's the same as the whole frame's.
    #[test]
    fn a_masks_point_color_and_grain_render_in_the_master() -> Result<()> {
        use crate::model::masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape};
        use crate::model::point_color::PointColor;
        let im = patches(&[[0.1, 0.08, 0.07], [1.5, 1.2, 1.], [0.3, 0.5, 0.8]]);
        let base = hdr_recipe(&im);
        let render =
            |r: &Recipe| render_hdr(&im, &r.checked().unwrap(), None, 0, Cancel::NEVER).unwrap();
        // Left of the middle of the photo, with a hard edge.
        let left = MaskGroup {
            components: vec![MaskComponent::new(MaskShape::Linear {
                from: [0.499, 0.5],
                to: [0.501, 0.5],
            })],
            ..Default::default()
        };
        let plain = render(&base);
        let (w, h) = (plain.width as usize, plain.height as usize);
        let swatch = |hue| PointColor {
            shift: [0.5, 0.8, 0.3],
            saturation_range: [0., 0., 1., 1.],
            luminance_range: [0., 0., 1., 1.],
            ..PointColor::sampled([hue, 0.4, 0.3])
        };
        let (mut point, mut point_mask) = (base.clone(), base.clone());
        point.point_colors = vec![swatch(0.5), swatch(3.5)];
        point_mask.masks = vec![MaskGroup {
            point_colors: point.point_colors.clone(),
            ..left.clone()
        }];
        let (mut grain, mut grain_mask) = (base.clone(), base);
        grain.effects.grain = 0.6;
        grain_mask.masks = vec![MaskGroup {
            adjust: LocalAdjust {
                grain: 0.6,
                ..Default::default()
            },
            ..left
        }];
        for (global, masked, what) in [
            (point, point_mask, "Point Color"),
            (grain, grain_mask, "Grain"),
        ] {
            let (global, out) = (render(&global), render(&masked));
            let mut changed = 0;
            for (i, p) in out.pixels.iter().enumerate() {
                let x = i % w;
                if (w / 2).abs_diff(x) < 2 {
                    continue;
                }
                let inside = x < w / 2;
                let q = if inside { &global } else { &plain }.pixels[i];
                assert!(
                    (0..3).all(|c| (p[c] - q[c]).abs() <= 2e-3 * q[c].max(0.05)),
                    "{what} at {x}: {p:?} {q:?}"
                );
                let before = plain.pixels[i];
                changed += usize::from(
                    inside && (0..3).any(|c| (p[c] - before[c]).abs() > 0.01 * before[c]),
                );
            }
            assert!(changed > w * h / 8, "{what} changed {changed} pixels");
            let region = [1, 1, w as u32 - 2, h as u32 - 2];
            let part = render_hdr_region(&im, &masked.checked()?, None, region, Cancel::NEVER)?;
            for (i, p) in part.pixels.iter().enumerate() {
                let (x, y) = (i % (w - 2) + 1, i / (w - 2) + 1);
                let q = out.pixels[y * w + x];
                assert!(
                    (0..3).all(|c| (p[c] - q[c]).abs() <= 1e-3 * q[c].max(0.05)),
                    "{what} region at {x}, {y}: {p:?} {q:?}"
                );
            }
        }
        Ok(())
    }

    /// A mask renders in the master (docs/hdr.md#masks): over the whole frame, its
    /// Exposure, Shadows, Highlights, Clarity, Dehaze and Texture render the master the
    /// global slider renders (Shadows and Highlights through Camera Raw's mask curve),
    /// above white too, and half a frame's mask changes only its half; its Contrast and
    /// Color leave light above white alone, its Whites lifts light above white too, and
    /// Sharpness and Noise leave tone alone; Blacks, Hue and Saturation render at any
    /// Amount and with overlapping masks. Mask Clarity outside −100 to +50 and Mask
    /// Dehaze above +100 (alone or combined with the photo's own) refuse the master by
    /// name, and the GPU leaves a masked master to the CPU.
    #[test]
    fn a_mask_renders_in_the_master_with_the_global_sliders_it_shares() -> Result<()> {
        use crate::develop::pipeline::pixel_params::supported_hdr;
        use crate::model::masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape};
        let im = patches(&[
            [0.02, 0.02, 0.02],
            [0.1, 0.08, 0.07],
            [0.4, 0.4, 0.4],
            [1.5, 1.2, 1.],
            [3., 3., 3.],
            [0.3, 0.5, 0.8],
        ]);
        let base = hdr_recipe(&im);
        let masked = |adjust: LocalAdjust, from: [f32; 2], to: [f32; 2], invert: bool| {
            let mut r = base.clone();
            r.masks = vec![MaskGroup {
                components: vec![MaskComponent {
                    invert,
                    ..MaskComponent::new(MaskShape::Linear { from, to })
                }],
                adjust,
                ..Default::default()
            }];
            r
        };
        // A linear gradient with no effect from above the frame, inverted, covers all
        // of it.
        let everywhere = |adjust| masked(adjust, [0., -3.], [0., -2.9], true);
        let render = |r: &Recipe| render_hdr(&im, &r.checked().unwrap(), None, 0, Cancel::NEVER);
        let close = |a: &crate::rendered::HdrImage, b: &crate::rendered::HdrImage, what: &str| {
            for (p, q) in a.pixels.iter().zip(&b.pixels) {
                for c in 0..3 {
                    assert!(
                        (p[c] - q[c]).abs() <= 2e-3 * q[c].max(0.05),
                        "{what}: {p:?} {q:?}"
                    );
                }
            }
        };
        for (adjust, global) in [
            (
                LocalAdjust {
                    exposure: 1.,
                    ..Default::default()
                },
                Recipe {
                    exposure: 1.,
                    ..base.clone()
                },
            ),
            (
                LocalAdjust {
                    shadows: 0.5,
                    highlights: -0.5,
                    ..Default::default()
                },
                // Shadows and Highlights through Camera Raw's mask curve.
                Recipe {
                    shadows: crate::develop::masks::local::mask_tone(0.5),
                    highlights: crate::develop::masks::local::mask_tone(-0.5),
                    ..base.clone()
                },
            ),
            (
                // Positive Highlights, HDR's saturating lift, at the curve's value too.
                LocalAdjust {
                    highlights: 0.5,
                    ..Default::default()
                },
                Recipe {
                    highlights: crate::develop::masks::local::mask_tone(0.5),
                    ..base.clone()
                },
            ),
            (
                LocalAdjust {
                    clarity: 0.3,
                    ..Default::default()
                },
                Recipe {
                    effects: crate::model::effects::Effects {
                        clarity: 0.3,
                        ..base.effects.clone()
                    },
                    ..base.clone()
                },
            ),
            (
                LocalAdjust {
                    dehaze: 0.3,
                    ..Default::default()
                },
                Recipe {
                    effects: crate::model::effects::Effects {
                        dehaze: 0.3,
                        ..base.effects.clone()
                    },
                    ..base.clone()
                },
            ),
            (
                LocalAdjust {
                    texture: 0.4,
                    ..Default::default()
                },
                Recipe {
                    effects: crate::model::effects::Effects {
                        texture: 0.4,
                        ..base.effects.clone()
                    },
                    ..base.clone()
                },
            ),
        ] {
            let mask = everywhere(adjust);
            assert!(
                !supported_hdr(
                    &mask,
                    &im.metadata,
                    &crate::develop::filters::ResolvedFilters::none()
                ),
                "the GPU leaves it to the CPU"
            );
            close(&render(&mask)?, &render(&global)?, &format!("{adjust:?}"));
        }
        let warm = render(&everywhere(LocalAdjust {
            temperature: 0.4,
            ..Default::default()
        }))?;
        let plain = render(&base)?;
        let p = warm.pixels[4 * warm.width as usize + 3 * 8 + 4];
        let q = plain.pixels[4 * plain.width as usize + 3 * 8 + 4];
        assert!(p[0] / p[2] > 1.05 * (q[0] / q[2]), "{p:?} {q:?}");
        // The bottom of the frame: full effect below 0.6 of its height, none above 0.4.
        let half = render(&masked(
            LocalAdjust {
                exposure: 1.,
                ..Default::default()
            },
            [0., 0.6],
            [0., 0.4],
            false,
        ))?;
        let w = half.width as usize;
        let last = (half.height as usize - 1) * w;
        let (top, bottom) = (half.pixels[2 * 8 + 4], half.pixels[last + 2 * 8 + 4]);
        let (top0, bottom0) = (plain.pixels[2 * 8 + 4], plain.pixels[last + 2 * 8 + 4]);
        assert!(
            bottom[1] > 1.5 * bottom0[1] && (top[1] / top0[1] - 1.).abs() < 1e-3,
            "{top:?} {bottom:?}"
        );
        // A mask's Contrast is SDR's below white and changes nothing above it; its
        // Color tints below white and fades out by white (Camera Raw 18.7's HDR
        // renders, docs/records/hdr-stage1-results.md#masks).
        let gray = |out: &crate::rendered::HdrImage, column: usize| centre(out, column);
        let contrast = render(&everywhere(LocalAdjust {
            contrast: 0.5,
            ..Default::default()
        }))?;
        assert!(gray(&contrast, 0) < 0.9 * gray(&plain, 0), "darker shadows");
        assert!(
            (gray(&contrast, 4) / gray(&plain, 4) - 1.).abs() < 1e-4,
            "{} {}",
            gray(&contrast, 4),
            gray(&plain, 4)
        );
        let tinted = render(&everywhere(LocalAdjust {
            color: [0.6, 0.8],
            ..Default::default()
        }))?;
        let at = |out: &crate::rendered::HdrImage, column: usize| {
            out.pixels[4 * out.width as usize + column * 8 + 4]
        };
        let (t, q) = (at(&tinted, 1), at(&plain, 1));
        assert!(t[2] / t[0] > 1.1 * q[2] / q[0], "{t:?} {q:?}");
        let (t, q) = (at(&tinted, 4), at(&plain, 4));
        assert!(
            t.iter().zip(&q).all(|(a, b)| (a / b - 1.).abs() < 1e-4),
            "{t:?} {q:?}"
        );
        // Whites follows Camera Raw's HDR mask Whites: a gain that keeps going above
        // white, where SDR's mask curve falls (docs/records/hdr-stage1-results.md#masks).
        let whites = render(&everywhere(LocalAdjust {
            whites: 0.6,
            ..Default::default()
        }))?;
        for column in [0, 3, 4] {
            let lift = (gray(&whites, column) / gray(&plain, column)).log2();
            assert!((0.15..0.8).contains(&lift), "{column}: {lift}");
        }
        assert!(
            gray(&whites, 4) / gray(&plain, 4) > gray(&whites, 0) / gray(&plain, 0),
            "lifts light above white more than the shadows"
        );
        // Sharpness and Noise change detail, not tone: flat patches keep their light,
        // above white too.
        for adjust in [
            LocalAdjust {
                sharpness: 0.8,
                ..Default::default()
            },
            LocalAdjust {
                noise: 0.8,
                ..Default::default()
            },
        ] {
            let out = render(&everywhere(adjust))?;
            for column in 0..6 {
                let (p, q) = (at(&out, column), at(&plain, column));
                assert!(
                    p.iter()
                        .zip(&q)
                        .all(|(a, b)| (a - b).abs() <= 1e-3 * b.max(0.05)),
                    "{adjust:?} {column}: {p:?} {q:?}"
                );
            }
        }
        // Negative Saturation renders, toward the color's HSL lightness
        // (`masks::local::desaturate_hdr`): the colored patch loses most of its
        // channels' spread, and the gray patches keep their light, above white too.
        let desaturated = render(&everywhere(LocalAdjust {
            saturation: -0.6,
            ..Default::default()
        }))?;
        let spread = |p: [f32; 3]| {
            p.into_iter().fold(f32::MIN, f32::max) - p.into_iter().fold(f32::MAX, f32::min)
        };
        let (p, q) = (at(&desaturated, 1), at(&plain, 1));
        assert!(spread(p) < 0.6 * spread(q), "{p:?} {q:?}");
        for column in [0, 3, 4] {
            let (p, q) = (at(&desaturated, column), at(&plain, column));
            assert!(
                p.iter()
                    .zip(&q)
                    .all(|(a, b)| (a - b).abs() <= 1e-3 * b.max(0.05)),
                "{column}: {p:?} {q:?}"
            );
        }
        // Positive Saturation renders up to +100 (Camera Raw 19.0.1's PV2012 C1-smooth
        // HSV/HSL operator in linear ProPhoto): the colored patch gains channel spread
        // while gray patches keep their light, above white too.
        let saturated = render(&everywhere(LocalAdjust {
            saturation: 0.8,
            ..Default::default()
        }))?;
        let (p, q) = (at(&saturated, 1), at(&plain, 1));
        assert!(spread(p) > 1.1 * spread(q), "{p:?} {q:?}");
        for column in [0, 3, 4] {
            let (p, q) = (at(&saturated, column), at(&plain, column));
            assert!(
                p.iter()
                    .zip(&q)
                    .all(|(a, b)| (a - b).abs() <= 1e-3 * b.max(0.05)),
                "{column}: {p:?} {q:?}"
            );
        }
        // Hue renders at any Amount (`masks::local::hue_hdr_accum`, sqrt(Rec. 2020)
        // Rodrigues rotation): the colored patch shifts hue while gray patches stay
        // neutral and unchanged, above white too.
        let shifted = render(&everywhere(LocalAdjust {
            hue: 60.,
            ..Default::default()
        }))?;
        let (p, q) = (at(&shifted, 5), at(&plain, 5));
        assert!(
            (p[0] - q[0]).abs() > 0.05 || (p[1] - q[1]).abs() > 0.05,
            "{p:?} {q:?}"
        );
        for column in [0, 3, 4] {
            let (p, q) = (at(&shifted, column), at(&plain, column));
            assert!(
                p.iter()
                    .zip(&q)
                    .all(|(a, b)| (a - b).abs() <= 1e-3 * b.max(0.05)),
                "{column}: {p:?} {q:?}"
            );
        }
        // Blacks follows Camera Raw 19.0.1's HDR mask Blacks (`masks::local::blacks_hdr`):
        // negative Blacks crushes shadows and brightens above white; positive Blacks lifts
        // shadows and pulls down above white.
        let neg_blacks = render(&everywhere(LocalAdjust {
            blacks: -0.5,
            ..Default::default()
        }))?;
        let pos_blacks = render(&everywhere(LocalAdjust {
            blacks: 0.5,
            ..Default::default()
        }))?;
        assert!(
            gray(&neg_blacks, 0) < gray(&plain, 0) * 0.6
                && gray(&neg_blacks, 4) > gray(&plain, 4) * 1.1,
            "negative HDR mask Blacks should darken shadows and brighten above white: {} vs {}, {} vs {}",
            gray(&neg_blacks, 0),
            gray(&plain, 0),
            gray(&neg_blacks, 4),
            gray(&plain, 4),
        );
        assert!(
            gray(&pos_blacks, 0) > gray(&plain, 0) * 1.3
                && gray(&pos_blacks, 4) < gray(&plain, 4) * 0.92,
            "positive HDR mask Blacks should lift shadows and pull down above white: {} vs {}, {} vs {}",
            gray(&pos_blacks, 0),
            gray(&plain, 0),
            gray(&pos_blacks, 4),
            gray(&plain, 4),
        );
        // Mask Point Curve with Refine Saturation 0% renders in HDR and applies both
        // the curve (changing above-white column 4 relative to `plain`) and the 0%
        // saturation refinement (changing colored column 5 relative to 100%).
        let mut mask_rs0 = base.clone();
        let mut mc = MaskGroup {
            components: vec![MaskComponent::new(MaskShape::Linear {
                from: [0.5, -1.],
                to: [0.5, -2.],
            })],
            ..Default::default()
        };
        mc.curves.master.points = vec![
            [0., 0.],
            [64. / 255., 50. / 255.],
            [128. / 255., 132. / 255.],
            [192. / 255., 210. / 255.],
            [1., 1.],
        ];
        mc.curves.refine_saturation = 0.;
        mask_rs0.masks = vec![mc];
        let out_rs0 = render(&mask_rs0)?;
        let mut mask_rs1 = mask_rs0;
        mask_rs1.masks[0].curves.refine_saturation = 1.;
        let out_rs1 = render(&mask_rs1)?;
        assert!(at(&out_rs0, 4).iter().all(|v| v.is_finite() && *v > 1.));
        assert!(
            (gray(&out_rs0, 4) - gray(&plain, 4)).abs() > 0.05,
            "Refine Saturation 0% mask curve must change above-white column 4: {} vs {}",
            gray(&out_rs0, 4),
            gray(&plain, 4),
        );
        let (p0, p1) = (at(&out_rs0, 5), at(&out_rs1, 5));
        assert!(
            (0..3).any(|c| (p0[c] - p1[c]).abs() > 0.005),
            "Refine Saturation 0% must differ from 100% on colored column 5: {p0:?} vs {p1:?}"
        );
        // Mask Saturation above +100 and Mask Hue at Amount > 100% render in HDR.
        for (adjust, amount) in [
            (
                LocalAdjust {
                    saturation: 0.8,
                    ..Default::default()
                },
                1.5,
            ),
            (
                LocalAdjust {
                    hue: 20.,
                    ..Default::default()
                },
                1.5,
            ),
        ] {
            let mut r = everywhere(adjust);
            r.masks[0].amount = amount;
            let out = render(&r)?;
            assert!(out.pixels.iter().flatten().all(|v| v.is_finite()));
        }
        // Mask Dehaze renders down to −100 cleanly.
        let neg_dhz = render(&everywhere(LocalAdjust {
            dehaze: -1.0,
            ..Default::default()
        }))?;
        assert!(neg_dhz.pixels.iter().flatten().all(|v| v.is_finite()));
        // Mask Clarity outside −100..+50 and positive Mask Dehaze above +100 still refuse.
        for (name, adjust, amount) in [
            (
                "Clarity",
                LocalAdjust {
                    clarity: 0.6,
                    ..Default::default()
                },
                1.0,
            ),
            (
                "Clarity",
                LocalAdjust {
                    clarity: -1.0,
                    ..Default::default()
                },
                1.05,
            ),
            (
                "Dehaze",
                LocalAdjust {
                    dehaze: 0.6,
                    ..Default::default()
                },
                2.0,
            ),
        ] {
            let mut r = everywhere(adjust);
            r.masks[0].amount = amount;
            let error = render(&r).unwrap_err().to_string();
            assert!(error.contains(&format!("A mask's {name}")), "{error}");
        }
        Ok(())
    }

    /// A range mask selects from the SDR rendition, as the mask overlay shows it, so
    /// the master adjusts the pixels its SDR rendition adjusts: Luminance Range by the
    /// display luminance of the SDR rendition, not of the master's light.
    #[test]
    fn a_range_mask_selects_in_the_master_what_it_selects_in_the_sdr_rendition() -> Result<()> {
        use crate::model::masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape};
        let levels = [0.01, 0.04, 0.1, 0.2, 0.4, 0.8, 2., 6.];
        let im = grays(&levels);
        let mut r = hdr_recipe(&im);
        r.masks = vec![MaskGroup {
            components: vec![MaskComponent::new(MaskShape::LuminanceRange {
                low: 0.45,
                high: 0.75,
                falloff: [0., 0.],
            })],
            adjust: LocalAdjust {
                exposure: 1.,
                ..Default::default()
            },
            ..Default::default()
        }];
        let mut plain = r.clone();
        plain.masks.clear();
        let gains = |sdr: bool| -> Result<Vec<f32>> {
            let render = |r: &Recipe| -> Result<Vec<f32>> {
                let mut r = r.clone();
                r.hdr.enabled = !sdr;
                Ok(if sdr {
                    let out = crate::develop::quality::render(
                        &im,
                        &r.checked()?,
                        0,
                        None,
                        Cancel::NEVER,
                    )?;
                    (0..levels.len())
                        .map(|k| {
                            let p = out.pixels[4 * out.width as usize + k * 8 + 4];
                            crate::color::srgb_decode(p[1])
                        })
                        .collect()
                } else {
                    let out = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
                    (0..levels.len()).map(|k| centre(&out, k)).collect()
                })
            };
            let (a, b) = (render(&r)?, render(&plain)?);
            Ok(a.iter().zip(&b).map(|(a, b)| a / b.max(1e-6)).collect())
        };
        let (sdr, hdr) = (gains(true)?, gains(false)?);
        let selected = |g: &[f32]| g.iter().map(|g| *g > 1.2).collect::<Vec<_>>();
        assert!(
            selected(&sdr).iter().any(|s| *s) && selected(&sdr).iter().any(|s| !*s),
            "{sdr:?}"
        );
        assert_eq!(selected(&sdr), selected(&hdr), "SDR {sdr:?} HDR {hdr:?}");
        Ok(())
    }

    /// The SDR rendition's sliders change neither what a range mask selects nor, so,
    /// the master: its selection is the edit's, without them.
    #[test]
    fn the_sdr_rendition_sliders_leave_a_masked_master_as_it_is() -> Result<()> {
        use crate::model::masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape};
        let im = grays(&[0.01, 0.04, 0.1, 0.2, 0.4, 0.8, 2., 6.]);
        let mut r = hdr_recipe(&im);
        r.masks = vec![MaskGroup {
            components: vec![MaskComponent::new(MaskShape::LuminanceRange {
                low: 0.3,
                high: 0.6,
                falloff: [0.1, 0.1],
            })],
            adjust: LocalAdjust {
                exposure: 1.,
                ..Default::default()
            },
            ..Default::default()
        }];
        let master = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        r.hdr.sdr.brightness = 1.;
        let brighter = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        assert_eq!(brighter.pixels, master.pixels);
        Ok(())
    }

    /// Point Color renders in the master as Camera Raw 18.7 renders it
    /// (docs/hdr.md#point-color): its swatches in color grading's HDR domain, so a
    /// Luminance shift lifts a color at white several times (Camera Raw's ×3.5 at
    /// Luminance +50) where SDR clips it, another hue keeps its color, and the GPU
    /// leaves the master to the CPU.
    #[test]
    fn point_color_works_in_the_hdr_domain() -> Result<()> {
        use crate::develop::pipeline::pixel_params::supported_hdr;
        use crate::model::point_color::PointColor;
        let im = patches(&[[0.12, 0.07, 0.03], [0.03, 0.05, 0.12]]);
        let pixel = |out: &crate::rendered::HdrImage, k: usize| {
            out.pixels[4 * out.width as usize + k * 8 + 4]
        };
        let mut r = hdr_recipe(&im);
        // The orange patch at about white.
        let mut base = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        let scale = 1. / pixel(&base, 0).into_iter().fold(0f32, f32::max);
        r.exposure = scale.log2();
        base = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        let orange = pixel(&base, 0);
        let max = orange.into_iter().fold(0f32, f32::max);
        let min = orange.into_iter().fold(f32::INFINITY, f32::min);
        let hue = {
            let [r, g, b] = orange;
            let d = max - min;
            if max == r {
                ((g - b) / d).rem_euclid(6.)
            } else if max == g {
                (b - r) / d + 2.
            } else {
                (r - g) / d + 4.
            }
        };
        let mut swatch = PointColor::sampled([hue, (max - min) / max, 0.5]);
        swatch.luminance_range = [0., 0., 1., 1.];
        swatch.shift = [0., 0., 0.5];
        r.point_colors = vec![swatch];
        assert!(
            !supported_hdr(
                &r,
                &im.metadata,
                &crate::develop::filters::ResolvedFilters::none()
            ),
            "the GPU leaves it to the CPU"
        );
        let out = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        let y = |p: [f32; 3]| crate::develop::scene_tone::luminance(p);
        let lifted = y(pixel(&out, 0)) / y(orange);
        assert!((2.5..4.5).contains(&lifted), "{lifted}");
        assert!((y(pixel(&out, 1)) / y(pixel(&base, 1)) - 1.).abs() < 1e-3);
        assert!(
            out.pixels
                .iter()
                .flatten()
                .all(|v| v.is_finite() && *v >= 0.)
        );
        Ok(())
    }

    /// Highlight Priority's vignette exposes through what the master renders a neutral
    /// as (`pipeline::hdr_neutral_response`): the scene tone stage's toe, Whites and
    /// Blacks and the finish at the edit's settings, so neutral patches render as the
    /// response gives them, and positive Shadows' black shift is in it as in the render.
    #[test]
    fn the_vignettes_response_is_the_masters_neutral() -> Result<()> {
        use crate::develop::quality::{Stage, render_stage};
        let levels = [0.004, 0.02, 0.1, 0.4, 1.5, 5.];
        let im = grays(&levels);
        // The response of `r` at scene values `xs`.
        let response = |r: &Recipe, xs: &[f32]| -> Vec<f32> {
            let r = r.resolved_hdr(&im.metadata).into_owned();
            let f = crate::develop::pipeline::hdr_neutral_response(
                crate::develop::pipeline::Source::new(&im),
                &r,
            )
            .expect("an HDR master");
            xs.iter().map(|x| f(*x)).collect()
        };
        let edits: [fn(&mut Recipe); 3] = [
            |_| {},
            |r| {
                r.contrast = 0.4;
                r.blacks = -0.3;
            },
            |r| r.whites = 0.3,
        ];
        for edit in edits {
            let mut r = hdr_recipe(&im);
            edit(&mut r);
            let scene = render_stage(&im, &r, Stage::SceneInput, Cancel::NEVER)?;
            let out = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
            let xs: Vec<f32> = (0..levels.len())
                .map(|k| {
                    crate::develop::scene_tone::luminance(
                        scene.pixels[4 * scene.width as usize + k * 8 + 4],
                    )
                })
                .collect();
            for (k, got) in response(&r, &xs).into_iter().enumerate() {
                let want = centre(&out, k);
                assert!(
                    (got - want).abs() <= 0.01 * want + 1e-5,
                    "{k}: {got} {want}"
                );
            }
        }
        // Positive Shadows moves the scene tone stage's black for every pixel; the
        // response follows it.
        let plain = response(&hdr_recipe(&im), &[0.002])[0];
        let mut lifted = hdr_recipe(&im);
        lifted.shadows = 0.7;
        let lifted = response(&lifted, &[0.002])[0];
        assert!((lifted / plain - 1.).abs() > 0.01, "{lifted} {plain}");
        Ok(())
    }

    /// Texture renders in the master, on the camera image before tone as in SDR, and
    /// Clarity from −100 to +50 and Dehaze across −100 to +100 by the SDR operators,
    /// unclipped; Clarity above +50 still refuses it.
    #[test]
    fn texture_clarity_and_dehaze_render_in_the_master() -> anyhow::Result<()> {
        let im = grays(&[0.2, 0.6, 1.5, 3.]);
        let mut r = hdr_recipe(&im);
        r.effects.texture = 0.5;
        render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        for clarity in [-1., -0.5, 0.5] {
            r.effects.clarity = clarity;
            render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        }
        for dehaze in [0.3, 1., -0.3, -0.5, -0.7, -1.] {
            r.effects.dehaze = dehaze;
            render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        }
        type Change = fn(&mut Recipe);
        let refused: [(Change, &str); 1] = [(|r| r.effects.clarity = 0.6, "Clarity above +50")];
        for (change, reason) in refused {
            let mut edit = r.clone();
            change(&mut edit);
            let error = render_hdr(&im, &edit.checked()?, None, 0, Cancel::NEVER).unwrap_err();
            assert!(error.to_string().contains(reason), "{error}");
        }
        Ok(())
    }

    /// Shadows renders the master as in SDR: positive Shadows lifts the dark end and
    /// leaves light above white nearly alone, as Camera Raw's does. Negative Highlights
    /// renders the SDR rule's pull: it brings light above white down and leaves the
    /// shadows.
    #[test]
    fn shadows_and_highlights_render_the_hdr_master() -> anyhow::Result<()> {
        let im = grays(&[0.01, 0.05, 4., 8.]);
        let mut r = hdr_recipe(&im);
        let plain = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        r.shadows = 0.5;
        let lifted = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        assert!(centre(&lifted, 0) > centre(&plain, 0) * 1.1);
        for i in 2..4 {
            assert!(
                (centre(&lifted, i) / centre(&plain, i)).log2().abs() < 0.1,
                "{i}"
            );
        }
        // Negative Highlights pulls the light above white and leaves the shadows.
        r.shadows = 0.;
        r.highlights = -0.5;
        let pulled = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        assert!(centre(&pulled, 3) < centre(&plain, 3) * 0.95);
        assert!((centre(&pulled, 0) / centre(&plain, 0)).log2().abs() < 0.1);
        Ok(())
    }

    /// The limit's roll-off applies once: a channel at the peak renders where
    /// `roll_off` puts it, not rolled off twice.
    #[test]
    fn the_limit_rolls_off_once() -> anyhow::Result<()> {
        let im = grays(&[40.]);
        let mut r = hdr_recipe(&im);
        r.hdr.limit = 4.;
        let out = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        let p = out.pixels[4 * out.width as usize + 4];
        let before = crate::camera_profiles::hdr_tone::HdrTone::ordinary(
            &crate::camera_profiles::default_tone(),
        )?
        .evaluate(&crate::camera_profiles::default_tone(), 40.);
        let once = crate::model::hdr::roll_off(before, 16.);
        assert!((p[1] - once).abs() < 0.01, "{} {once}", p[1]);
        Ok(())
    }

    /// The GPU port's SDR rendition has HDR off and leaves an HDR profile to the CPU;
    /// its master preview covers ordinary and HDR profiles and looks, up to the
    /// profile's finish, and an HDR file's master from its pseudo-scene.
    #[test]
    fn the_gpu_port_renders_masters_of_ordinary_profiles_only() {
        use crate::develop::pipeline::pixel_params::{supported, supported_hdr};
        let empty = crate::develop::filters::ResolvedFilters::none();
        let im = grays(&[0.5]);
        let mut r = hdr_recipe(&im);
        assert!(!supported(&r), "the SDR rendition's port has HDR off");
        assert!(supported_hdr(&r, &im.metadata, &empty));
        // Contrast, the tone curves, the color stage, color grading and Texture
        // render on the GPU.
        let on_the_gpu: [fn(&mut Recipe); 9] = [
            |r| *Region::Highlights.grade_mut(r) = [0.6, 0.4, 0.2],
            |r| r.contrast = 0.2,
            |r| r.white_point = 0.9,
            |r| r.curve.points = vec![[0., 0.], [0.5, 0.6], [1., 1.]],
            |r| r.effects.channels[0].points = vec![[0., 0.], [0.5, 0.6], [1., 1.]],
            |r| r.effects.parametric[0] = 0.3,
            |r| r.saturation = 0.2,
            |r| r.effects.monochrome = true,
            |r| r.effects.texture = 0.3,
        ];
        for (i, set) in on_the_gpu.iter().enumerate() {
            let mut edited = r.clone();
            set(&mut edited);
            assert!(supported_hdr(&edited, &im.metadata, &empty), "GPU case {i}");
        }
        r.effects.clarity = 0.6;
        assert!(
            !supported_hdr(&r, &im.metadata, &empty),
            "a master that doesn't render"
        );
        r.effects.clarity = 0.;
        // A look's Clarity is in the resolved recipe's own, and counted once: +10 with
        // the user's +35 is +45, which renders on the GPU too.
        let mut look = r.clone();
        let mut profile = CameraProfile::creative_for_test(&im.metadata);
        profile.enhanced.as_mut().unwrap().clarity = 0.1;
        look.profile = Some(std::sync::Arc::new(profile));
        look.effects.clarity = 0.35;
        let resolved = look
            .checked()
            .unwrap()
            .resolved_hdr(&im.metadata)
            .into_owned();
        assert!(supported_hdr(&resolved, &im.metadata, &empty));
        r.hdr.enabled = false;
        assert!(supported(&r) && !supported_hdr(&r, &im.metadata, &empty));
        let hdr = r.profile.as_deref().unwrap().clone().as_hdr_for_test();
        r.profile = Some(std::sync::Arc::new(hdr));
        assert!(
            !supported(&r),
            "an HDR profile's SDR rendition renders on the CPU"
        );
        r.hdr.enabled = true;
        assert!(
            supported_hdr(&r, &im.metadata, &empty),
            "an HDR profile's master renders on the GPU"
        );
        let mut looked = hdr_recipe(&im);
        let profile = looked.profile.as_deref().unwrap().clone();
        looked.profile = Some(std::sync::Arc::new(profile.with_test_look(
            2,
            |_| 1.,
            &[[0., 0.], [1., 1.]],
        )));
        assert!(
            supported_hdr(&looked, &im.metadata, &empty),
            "a look's master renders on the GPU"
        );
        // Defringe reads the luminance around each pixel: the CPU renders it.
        let mut defringed = hdr_recipe(&im);
        defringed.effects.defringe = [0.4, 0.];
        assert!(!supported_hdr(&defringed, &im.metadata, &empty), "Defringe");
        // An HDR file's master renders on the GPU from its pseudo-scene, with the
        // recipe the scene renders with; an SDR rendered file has no master.
        let file = hdr_file(2, 2, |_, _| [2.; 3]);
        let mut r = Recipe::for_new_rendered(&file.metadata);
        assert!(r.hdr.is_active());
        hdr_file_recipe(&mut r, &file.metadata);
        assert!(
            supported_hdr(&r, &file.metadata, &empty),
            "an HDR file's master renders on the GPU"
        );
        let mut sdr_file = file.metadata.clone();
        sdr_file.hdr_source = None;
        assert!(
            !supported_hdr(&r, &sdr_file, &empty),
            "an SDR file has no master"
        );
    }

    /// A switched-off panel's adjustments don't refuse the master.
    #[test]
    fn a_switched_off_panel_does_not_refuse_the_master() -> anyhow::Result<()> {
        use crate::model::masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape};
        use crate::model::panels::{Panel, PanelState};
        let im = grays(&[0.5]);
        let mut r = hdr_recipe(&im);
        // A mask whose combined Dehaze exceeds +100, which the master refuses.
        r.masks = vec![MaskGroup {
            components: vec![MaskComponent::new(MaskShape::Linear {
                from: [0., 0.],
                to: [0., 1.],
            })],
            amount: 2.0,
            adjust: LocalAdjust {
                dehaze: 0.8,
                ..Default::default()
            },
            ..Default::default()
        }];
        assert!(render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER).is_err());
        r.panels.set(Panel::Masks, PanelState::Off);
        render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        Ok(())
    }

    /// A resized master keeps its highlights: `image`'s resize clips float samples to
    /// 0–1, which an HDR master's encoded values exceed.
    #[test]
    fn a_resized_master_keeps_light_above_white() -> anyhow::Result<()> {
        let im = grays(&[0.2, 4.064, 4.064, 4.064]);
        let r = hdr_recipe(&im);
        let full = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
        let small = render_hdr(&im, &r.checked()?, None, 16, Cancel::NEVER)?;
        assert_eq!(small.width, 16);
        let peak =
            |o: &crate::rendered::HdrImage| o.pixels.iter().flatten().copied().fold(0f32, f32::max);
        assert!(peak(&full) > 16.);
        assert!(
            (peak(&small) / peak(&full) - 1.).abs() < 0.05,
            "{} {}",
            peak(&small),
            peak(&full)
        );
        Ok(())
    }

    /// A region of the master at 100% is that part of the whole master, sharpening
    /// included, for a photo and for an HDR file's light; an invalid region is refused.
    #[test]
    fn a_region_of_the_master_is_that_part_of_the_whole() -> Result<()> {
        let same = |whole: &crate::rendered::HdrImage,
                    part: &crate::rendered::HdrImage,
                    [x, y, w, h]: [u32; 4]| {
            assert_eq!((part.width, part.height), (w, h));
            for row in 0..h {
                for col in 0..w {
                    let a = whole.pixels[((y + row) * whole.width + x + col) as usize];
                    let b = part.pixels[(row * w + col) as usize];
                    for c in 0..3 {
                        assert!(
                            (a[c] - b[c]).abs() <= 1e-4 * a[c].abs().max(1.),
                            "{a:?} {b:?}"
                        );
                    }
                }
            }
        };
        let im = grays(&[0.05, 0.2, 1.2, 4.064, 0.4, 2.]);
        let mut r = hdr_recipe(&im);
        r.sharpening = 0.6;
        let r = r.checked()?;
        let whole = render_hdr(&im, &r, None, 0, Cancel::NEVER)?;
        for region in [[0, 0, 48, 8], [8, 1, 9, 5], [31, 2, 17, 6]] {
            same(
                &whole,
                &render_hdr_region(&im, &r, None, region, Cancel::NEVER)?,
                region,
            );
        }
        assert!(render_hdr_region(&im, &r, None, [40, 0, 9, 8], Cancel::NEVER).is_err());
        assert!(render_hdr_region(&im, &r, None, [0, 0, 0, 8], Cancel::NEVER).is_err());
        // A mask's Sharpness and Noise read the same neighbours in a region as in the
        // whole, without global sharpening too.
        use crate::model::masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape};
        for adjust in [
            LocalAdjust {
                sharpness: -1.,
                ..Default::default()
            },
            LocalAdjust {
                noise: 1.,
                ..Default::default()
            },
            LocalAdjust {
                sharpness: 1.,
                noise: 1.,
                ..Default::default()
            },
        ] {
            let mut masked = hdr_recipe(&im);
            masked.masks = vec![MaskGroup {
                components: vec![MaskComponent {
                    invert: true,
                    ..MaskComponent::new(MaskShape::Linear {
                        from: [0., -3.],
                        to: [0., -2.9],
                    })
                }],
                adjust,
                ..Default::default()
            }];
            let masked = masked.checked()?;
            let whole = render_hdr(&im, &masked, None, 0, Cancel::NEVER)?;
            for region in [[8, 1, 9, 5], [31, 2, 17, 6]] {
                same(
                    &whole,
                    &render_hdr_region(&im, &masked, None, region, Cancel::NEVER)?,
                    region,
                );
            }
        }

        // Defringe reads the luminance around each pixel, as far in a region as in the
        // whole.
        let fringes = patches(&[
            [0.004; 3],
            [0.12, 0.02, 0.16],
            [0.004; 3],
            [0.2, 0.03, 0.26],
        ]);
        let mut defringed = hdr_recipe(&fringes);
        defringed.effects.defringe = [0.6, 0.];
        let defringed = defringed.checked()?;
        let whole = render_hdr(&fringes, &defringed, None, 0, Cancel::NEVER)?;
        let plain = render_hdr(
            &fringes,
            &hdr_recipe(&fringes).checked()?,
            None,
            0,
            Cancel::NEVER,
        )?;
        assert_ne!(
            whole.pixels, plain.pixels,
            "Defringe changes the fringe colors"
        );
        for region in [[5, 1, 9, 5], [12, 0, 14, 8], [27, 2, 5, 3]] {
            same(
                &whole,
                &render_hdr_region(&fringes, &defringed, None, region, Cancel::NEVER)?,
                region,
            );
        }

        let file = hdr_file(6, 4, |x, y| [0.5 * x as f32, 0.1 * y as f32, 3.]);
        let r = Recipe::for_new_rendered(&file.metadata);
        let r = r.checked()?;
        let whole = render_hdr(&file, &r, None, 0, Cancel::NEVER)?;
        same(
            &whole,
            &render_hdr_region(&file, &r, None, [2, 1, 3, 2], Cancel::NEVER)?,
            [2, 1, 3, 2],
        );
        Ok(())
    }

    /// AI Denoise renders in the master as in the SDR rendition: the whole master, a
    /// 100% region of it and a reduced preview each show the AI source blended in by
    /// Amount, and a region is still that part of the whole.
    #[test]
    fn the_master_renders_ai_denoise() -> Result<()> {
        let im = grays(&[0.05, 0.2, 1.2, 4.064, 0.4, 2.]);
        let brighter = CameraImage {
            pixels: im.pixels.iter().map(|p| p.map(|v| v * 1.5)).collect(),
            ..im.clone()
        };
        let ai = crate::develop::AiSource::recover(brighter, Cancel::NEVER)?;
        let mut r = hdr_recipe(&im);
        r.ai_denoise.enabled = true;
        r.ai_denoise.amount = 1.;
        let r = r.checked()?;
        let plain = render_hdr(&im, &r, None, 0, Cancel::NEVER)?;
        let whole = render_hdr(&im, &r, Some(&ai), 0, Cancel::NEVER)?;
        // Column 1 (0.2) is below white in both; the source's is 1.5 times brighter.
        let ratio = centre(&whole, 1) / centre(&plain, 1);
        assert!(ratio > 1.2, "AI Denoise's source shows: {ratio}");
        let region = [8, 1, 17, 6];
        let part = render_hdr_region(&im, &r, Some(&ai), region, Cancel::NEVER)?;
        for row in 0..6 {
            for col in 0..17 {
                let a = whole.pixels[((1 + row) * whole.width + 8 + col) as usize];
                let b = part.pixels[(row * 17 + col) as usize];
                for c in 0..3 {
                    assert!((a[c] - b[c]).abs() <= 1e-4 * a[c].abs().max(1.));
                }
            }
        }
        // A preview reduced to 24 pixels reduces the source with the photo.
        let reduced = render_hdr_preview(&im, &r, Some(&ai), 12, Cancel::NEVER)?;
        let reduced_plain = render_hdr_preview(&im, &r, None, 12, Cancel::NEVER)?;
        assert_eq!((reduced.width, reduced.height), (12, 2));
        let luma = |o: &crate::rendered::HdrImage, x: usize| {
            crate::develop::scene_tone::luminance(o.pixels[o.width as usize + x])
        };
        let ratio = luma(&reduced, 2) / luma(&reduced_plain, 2);
        assert!(ratio > 1.2, "the reduced preview shows the source: {ratio}");
        Ok(())
    }

    #[test]
    fn the_master_and_preview_render_ai_upscale_at_2x() -> Result<()> {
        let im = grays(&[0.05, 0.2, 1.2, 4.064, 0.4, 2.]);
        let (w2, h2) = (im.width * 2, im.height * 2);
        let mut pixels_2x = vec![[0.0; 3]; (w2 * h2) as usize];
        for y in 0..h2 {
            for x in 0..w2 {
                pixels_2x[(y * w2 + x) as usize] =
                    im.pixels[((y / 2) * im.width + (x / 2)) as usize].map(|v| v * 1.5);
            }
        }
        let mut up = CameraImage {
            width: w2,
            height: h2,
            pixels: pixels_2x.into(),
            metadata: im.metadata.scaled_2x(),
            recovered: Default::default(),
            ..im.clone()
        };
        up.pixels.share();
        let _ = up.recovered.set(Arc::new(up.clone()));
        let ai = crate::develop::AiSource::upscale(Arc::new(up));
        let mut r = hdr_recipe(&im);
        r.switch_ai_upscale(true);
        assert_eq!(
            crate::develop::quality::rendered_size_with_ai(&im, &r, Some(&ai), 0)?,
            (w2, h2)
        );
        let r = r.checked()?;
        let plain = render_hdr(&im, &r, None, 0, Cancel::NEVER)?;
        let whole = render_hdr(&im, &r, Some(&ai), 0, Cancel::NEVER)?;
        assert_eq!((whole.width, whole.height), (w2, h2));
        let whole_col1 =
            crate::develop::scene_tone::luminance(whole.pixels[8 * whole.width as usize + 16 + 8]);
        let ratio = whole_col1 / centre(&plain, 1);
        assert!(
            ratio > 1.2,
            "AI Upscale master should use 2× source: {ratio}"
        );
        let reduced = render_hdr_preview(&im, &r, Some(&ai), 12, Cancel::NEVER)?;
        let reduced_plain = render_hdr_preview(&im, &r, None, 12, Cancel::NEVER)?;
        let luma = |o: &crate::rendered::HdrImage, x: usize| {
            crate::develop::scene_tone::luminance(o.pixels[o.width as usize + x])
        };
        assert!(
            luma(&reduced, 2) / luma(&reduced_plain, 2) > 1.2,
            "HDR preview must preserve AI Upscale source"
        );
        // Camera Raw SDR rendition paths (whole, preview, 100% region, drag preview,
        // and gain-map paired render) must also swap to the 2× upscaled base.
        let empty = crate::develop::filters::ResolvedFilters::none();
        let (cr_preview, _) = render_camera_raw_sdr_preview_with_filters(
            &im,
            &r,
            Some(&ai),
            0,
            &empty,
            Cancel::NEVER,
        )?;
        assert_eq!((cr_preview.width, cr_preview.height), (w2, h2));
        let (cr_whole, _, _) = render_camera_raw_sdr_whole_pair(
            &im,
            &r,
            Some(&ai),
            0,
            true,
            false,
            &empty,
            Cancel::NEVER,
        )?;
        let cr_whole = cr_whole.expect("sRGB requested");
        assert_eq!((cr_whole.width, cr_whole.height), (w2, h2));
        let plan = build_camera_raw_sdr_plan(&im, &r, Some(&ai), &empty, Cancel::NEVER)?;
        // A 2× region extending past the 1× bounds (`im.width`, `im.height`) proves
        // `effective_base` runs before `Geometry::new` region validation.
        let region_2x = [im.width, im.height, im.width, im.height];
        let (cr_reg, _, _) = render_camera_raw_sdr_region_pair(
            &im,
            &r,
            Some(&ai),
            region_2x,
            &plan,
            true,
            false,
            &empty,
            Cancel::NEVER,
        )?;
        let cr_reg = cr_reg.expect("sRGB region requested");
        assert_eq!((cr_reg.width, cr_reg.height), (im.width, im.height));
        let (cr_drag, _, _) = render_camera_raw_sdr_region_preview_pair(
            &im,
            &r,
            Some(&ai),
            region_2x,
            16,
            &plan,
            true,
            false,
            &empty,
            Cancel::NEVER,
        )?;
        assert!(cr_drag.is_some());
        let (paired_hdr, paired_sdr, _) = render_hdr_and_camera_raw_sdr_with_filters(
            &im,
            &r,
            Some(&ai),
            0,
            &empty,
            Cancel::NEVER,
        )?;
        assert_eq!((paired_hdr.width, paired_hdr.height), (w2, h2));
        assert_eq!((paired_sdr.width(), paired_sdr.height()), (w2, h2));
        Ok(())
    }

    /// A dust map fits the photo's own size, so the preview heals the photo before
    /// reducing it, as the full-size master does, and the reduced copy counts as
    /// recovered already.
    #[test]
    fn the_preview_heals_film_dust_before_reducing() -> Result<()> {
        use crate::model::film_dust::{FilmDust, FilmDustAsset};
        use rawmakase_model::storage::dust_maps::{self, DustCandidate, DustMap};
        let strip = grays(&[0.4; 8]);
        let (w, h) = (64u32, 64u32);
        let square = |pixels: Vec<[f32; 3]>| CameraImage {
            height: h,
            pixels: pixels.into(),
            metadata: Metadata {
                height: h,
                ..strip.metadata.clone()
            },
            ..strip.clone()
        };
        let clean = square(vec![[0.4; 3]; (w * h) as usize]);
        let mut pixels = vec![[0.4; 3]; (w * h) as usize];
        let mut candidates = Vec::new();
        for y in 28..32 {
            for x in 28..32 {
                pixels[(y * w + x) as usize] = [0.02; 3];
                candidates.push(DustCandidate {
                    index: y * w + x,
                    confidence: 0.9,
                    contrast: 8.,
                });
            }
        }
        let dusty = square(pixels);
        let map = dust_maps::encode(&DustMap {
            width: w,
            height: h,
            candidates,
        })?;
        let mut r = hdr_recipe(&dusty);
        r.film_dust = FilmDust {
            enabled: true,
            sensitivity: 50.,
            asset: Some(FilmDustAsset {
                id: rawmakase_model::storage::mask_assets::register(map)?,
                width: w,
                height: h,
                manifest_sha256: "deadbeef".into(),
                within_contract: true,
                unknown: Default::default(),
            }),
            ..Default::default()
        };
        let mut off = r.clone();
        off.film_dust.enabled = false;
        // The speck is the preview's pixel (7, 7).
        let speck = |o: &crate::rendered::HdrImage| {
            assert_eq!((o.width, o.height), (16, 16));
            crate::develop::scene_tone::luminance(o.pixels[7 * 16 + 7])
        };
        let reference = speck(&render_hdr_preview(
            &clean,
            &off.checked()?,
            None,
            16,
            Cancel::NEVER,
        )?);
        let unhealed = speck(&render_hdr_preview(
            &dusty,
            &off.checked()?,
            None,
            16,
            Cancel::NEVER,
        )?);
        let healed = speck(&render_hdr_preview(
            &dusty,
            &r.checked()?,
            None,
            16,
            Cancel::NEVER,
        )?);
        assert!(unhealed < 0.5 * reference, "{unhealed} {reference}");
        assert!(
            (healed / reference - 1.).abs() < 0.05,
            "{healed} {reference}"
        );

        let small = healed_preview(&dusty, &r, 32, Cancel::NEVER)?;
        let recovered = small
            .recovered
            .get()
            .expect("the copy is recovered already");
        assert_eq!(recovered.pixels[..], small.pixels[..]);
        Ok(())
    }

    #[test]
    fn an_sdr_edit_has_no_hdr_master() {
        let im = grays(&[0.5]);
        let mut r = hdr_recipe(&im);
        r.hdr.enabled = false;
        assert!(render_hdr(&im, &r.checked().unwrap(), None, 0, Cancel::NEVER).is_err());
    }

    /// Camera Raw SDR rendition runs before `HDRMaxValue` roll-off (so different
    /// limits give bit-identical SDR output), differs from HDR-off, falls back to
    /// bit-identical HDR-off with a reason when the HDR master is refused, and shares
    /// its pre-limit master with gain-map export.
    #[test]
    fn camera_raw_sdr_rendition_is_limit_invariant_and_falls_back_cleanly() -> Result<()> {
        let empty = crate::develop::filters::ResolvedFilters::none();
        let srgb = crate::color::OutputSpace::Srgb;

        // 1. Active HDR edit: limit-invariant and distinct from HDR-off.
        let im = hdr_file(16, 16, |x, y| {
            let v = if x < 4 && y < 4 { 6.0 } else { 0.18 };
            [v; 3]
        });
        let mut r_low = Recipe::for_new_rendered(&im.metadata);
        r_low.hdr.enabled = true;
        r_low.hdr.limit = 1.0;
        let mut r_high = r_low.clone();
        r_high.hdr.limit = 8.0;

        let out_low = render_camera_raw_sdr_with_filters(
            &im,
            &r_low.checked()?,
            None,
            0,
            srgb,
            &empty,
            Cancel::NEVER,
        )?;
        let out_high = render_camera_raw_sdr_with_filters(
            &im,
            &r_high.checked()?,
            None,
            0,
            srgb,
            &empty,
            Cancel::NEVER,
        )?;
        assert!(out_low.fallback_reason.is_none());
        assert!(out_high.fallback_reason.is_none());
        assert_eq!(out_low.image.storage(), out_high.image.storage());

        let hdr_off = super::render_export_with_filters(
            &im,
            &r_low.checked()?,
            None,
            0,
            srgb,
            &empty,
            Cancel::NEVER,
        )?
        .0;
        assert_ne!(out_low.image.storage(), hdr_off.storage());

        // 2. Combined gain-map pass matches separate HDR master and Camera Raw SDR.
        let (combo_hdr, combo_sdr, _) = render_hdr_and_camera_raw_sdr_with_filters(
            &im,
            &r_low.checked()?,
            None,
            0,
            &empty,
            Cancel::NEVER,
        )?;
        let solo_hdr = render_hdr(&im, &r_low.checked()?, None, 0, Cancel::NEVER)?;
        assert_eq!(combo_hdr.pixels, solo_hdr.pixels);
        assert_eq!(combo_hdr.peak, solo_hdr.peak);
        assert_eq!(combo_sdr.storage(), out_low.image.storage());

        // 3. HDR-off edit matches render_export bit-identically with no fallback notice.
        let mut off_recipe = r_low.clone();
        off_recipe.hdr.enabled = false;
        let out_off = render_camera_raw_sdr_with_filters(
            &im,
            &off_recipe.checked()?,
            None,
            0,
            srgb,
            &empty,
            Cancel::NEVER,
        )?;
        let expected_off = super::render_export_with_filters(
            &im,
            &off_recipe.checked()?,
            None,
            0,
            srgb,
            &empty,
            Cancel::NEVER,
        )?
        .0;
        assert!(out_off.fallback_reason.is_none());
        assert_eq!(out_off.image.storage(), expected_off.storage());

        // 4. Master-refused HDR edit falls back cleanly to HDR-off with the refusal reason.
        use crate::model::negative::{FilmType, NegativeConversion};
        let mut refused = r_low;
        refused.negative = Some(NegativeConversion {
            base: [0.8; 3],
            ..NegativeConversion::new(FilmType::BlackWhite)
        });
        let out_refused = render_camera_raw_sdr_with_filters(
            &im,
            &refused.checked()?,
            None,
            0,
            srgb,
            &empty,
            Cancel::NEVER,
        )?;
        let expected_refused = super::render_export_with_filters(
            &im,
            &refused.checked()?,
            None,
            0,
            srgb,
            &empty,
            Cancel::NEVER,
        )?
        .0;
        assert!(
            out_refused
                .fallback_reason
                .as_deref()
                .is_some_and(|s| s.contains("negative conversion")),
            "{:?}",
            out_refused.fallback_reason
        );
        assert_eq!(out_refused.image.storage(), expected_refused.storage());

        // 5. Uncovered canvas corners stay white (not tone-mapped to gray) in both paths.
        let raw = grays(&[0.18, 0.18]);
        let mut scaled = hdr_recipe(&raw);
        scaled.transform.scale = 0.7;
        scaled.constrain_crop = false;
        let scaled_sdr = render_camera_raw_sdr_with_filters(
            &raw,
            &scaled.checked()?,
            None,
            0,
            srgb,
            &empty,
            Cancel::NEVER,
        )?;
        assert!(scaled_sdr.fallback_reason.is_none());
        let (_, scaled_gm_base, _) = render_hdr_and_camera_raw_sdr_with_filters(
            &raw,
            &scaled.checked()?,
            None,
            0,
            &empty,
            Cancel::NEVER,
        )?;
        assert_eq!(scaled_sdr.image.pixels()[0], [1.0; 3]);
        assert_eq!(scaled_gm_base.pixels()[0], [1.0; 3]);
        let center = (raw.height as usize / 2) * raw.width as usize + raw.width as usize / 2;
        assert!(scaled_sdr.image.pixels()[center][1] < 0.8);
        Ok(())
    }

    #[test]
    fn camera_raw_sdr_preview_renderer_and_sharpening() -> Result<()> {
        use crate::develop::PreviewRenderer;
        use crate::model::hdr::SdrRenditionMode;
        use crate::model::output_sharpening::{OutputSharpening, SharpenAmount, SharpenMedia};
        use crate::model::recipe::Recipe;

        // Build a 64x48 synthetic high-contrast raw with HDR headroom and a sharp edge.
        let mut im = grays(&[0.05, 0.25, 1.5, 4.0]);
        for y in 0..im.height {
            for x in 0..im.width {
                let edge = if x < im.width / 2 { 0.12 } else { 2.8 };
                let stripe = if (x + y) % 4 == 0 { 0.4 } else { 0.0 };
                let v = edge + stripe;
                im.pixels[(y * im.width + x) as usize] = [v, v, v];
            }
        }
        let mut r = hdr_recipe(&im);
        r.exposure = 1.0;
        r.hdr.sdr.blend = 0.7;
        let checked = r.checked()?;
        let empty = crate::develop::filters::ResolvedFilters::default();
        let srgb = crate::color::OutputSpace::Srgb;

        // 1. Output sharpening changes pixels in render_camera_raw_sdr_with_sharpening.
        let unsharpened = render_camera_raw_sdr_with_sharpening(
            &im,
            &checked,
            None,
            0,
            srgb,
            &empty,
            None,
            Cancel::NEVER,
        )?;
        assert!(unsharpened.fallback_reason.is_none());
        let sharpen = OutputSharpening {
            enabled: true,
            media: SharpenMedia::Screen,
            amount: SharpenAmount::High,
            ..Default::default()
        };
        let sharpened = render_camera_raw_sdr_with_sharpening(
            &im,
            &checked,
            None,
            0,
            srgb,
            &empty,
            sharpen.resolve(240),
            Cancel::NEVER,
        )?;
        assert!(sharpened.fallback_reason.is_none());
        assert_ne!(
            unsharpened.image.storage(),
            sharpened.image.storage(),
            "output sharpening must be applied to Camera Raw SDR exports"
        );

        // 2. PreviewRenderer honours SdrRenditionMode in Fit, 100% region, and histogram.
        let mut renderer = PreviewRenderer::default();
        renderer.set_sdr_rendition(SdrRenditionMode::HdrOff);
        let off_fit = renderer.render(&im, &checked, 0, None, Cancel::NEVER)?;
        let off_hist = renderer.judge_histogram(&im, &checked, 0, Cancel::NEVER)?;

        renderer.set_sdr_rendition(SdrRenditionMode::CameraRaw);
        let cr_fit = renderer.render(&im, &checked, 0, None, Cancel::NEVER)?;
        let cr_hist = renderer.judge_histogram(&im, &checked, 0, Cancel::NEVER)?;
        assert_ne!(off_fit.pixels, cr_fit.pixels);
        assert_ne!(off_hist, cr_hist);

        // 3. 100% region render uses the whole-photo tone-map plan so the crop matches the whole fit.
        let region = [4, 2, 16, 4];
        let cr_region = renderer.render(&im, &checked, 0, Some(region), Cancel::NEVER)?;
        assert_eq!((cr_region.width, cr_region.height), (16, 4));
        let mut max_diff = 0.0f32;
        for ry in 0..4 {
            for rx in 0..16 {
                let a = cr_region.pixels[(ry * 16 + rx) as usize];
                let b = cr_fit.pixels[((ry + 2) * cr_fit.width + (rx + 4)) as usize];
                for c in 0..3 {
                    max_diff = max_diff.max((a[c] - b[c]).abs());
                }
            }
        }
        assert!(
            max_diff <= 0.01,
            "100% region Camera Raw SDR preview must match full frame without seams (max diff {max_diff})"
        );

        // 4. Switching back to HdrOff returns exact HdrOff pixels (no stale Camera Raw cache).
        renderer.set_sdr_rendition(SdrRenditionMode::HdrOff);
        let off_again = renderer.render(&im, &checked, 0, None, Cancel::NEVER)?;
        assert_eq!(off_again.pixels, off_fit.pixels);

        // 5. Refused HDR edit falls back cleanly to HdrOff in PreviewRenderer.
        let mut refused = Recipe {
            negative: Some(crate::model::negative::NegativeConversion::new(
                crate::model::negative::FilmType::Colour,
            )),
            ..r.clone()
        };
        refused.hdr.enabled = true;
        let checked_refused = refused.checked()?;
        renderer.set_sdr_rendition(SdrRenditionMode::HdrOff);
        let refused_off = renderer.render(&im, &checked_refused, 0, None, Cancel::NEVER)?;
        renderer.set_sdr_rendition(SdrRenditionMode::CameraRaw);
        let refused_cr = renderer.render(&im, &checked_refused, 0, None, Cancel::NEVER)?;
        assert_eq!(refused_cr.pixels, refused_off.pixels);

        // 6. judge / judge_histogram preserve last_filter_notices under Camera Raw.
        renderer.set_sdr_rendition(SdrRenditionMode::CameraRaw);
        let _ = renderer.render(&im, &checked, 0, None, Cancel::NEVER)?;
        let _ = renderer.judge(&im, &checked, 0, Cancel::NEVER)?;
        let _ = renderer.judge_histogram(&im, &checked, 0, Cancel::NEVER)?;
        Ok(())
    }

    /// Panorama `Metadata::coverage` at reduced `max_edge` (`preview_master_unlimited`)
    /// must evaluate `outside_photo` on the reduced image matching `unlimited.geometry`,
    /// not the full-size `im`, and `render_region_preview` must return a reduced preview.
    #[test]
    fn panorama_coverage_outside_mask_and_region_preview_match_reduced_grid() -> Result<()> {
        use crate::camera_data::Coverage;
        use crate::develop::PreviewRenderer;
        use crate::model::hdr::SdrRenditionMode;

        // 200×120 synthetic panorama where the left 10% and right 10% of the canvas
        // are empty (uncovered), and the middle 80% is valid photo content.
        let (w, h) = (200u32, 120u32);
        let mask_w = 20u32;
        let mask_h = 12u32;
        let mut mask = vec![0u8; (mask_w * mask_h) as usize];
        for my in 0..mask_h {
            for mx in 0..mask_w {
                // Columns 2..18 are covered; columns 0..2 and 18..20 are empty.
                if (2..18).contains(&mx) {
                    mask[(my * mask_w + mx) as usize] = 255;
                }
            }
        }
        let coverage = Coverage::new(mask_w, mask_h, mask).expect("valid coverage");
        let metadata = Metadata {
            width: w,
            height: h,
            wb: [1.; 3],
            daylight_wb: [1.; 3],
            matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            coverage: Some(std::sync::Arc::new(coverage)),
            ..Default::default()
        };
        let pixels = (0..w * h)
            .map(|i| {
                let x = i % w;
                let v = if x < w / 2 { 0.1 } else { 0.7 };
                [v, v * 0.9, v * 0.8]
            })
            .collect();
        let im = CameraImage {
            width: w,
            height: h,
            recovered: Default::default(),
            pixels,
            metadata,
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        };
        let mut r = hdr_recipe(&im);
        r.exposure = 2.0;
        let checked = r.checked()?;
        let empty = crate::develop::filters::ResolvedFilters::default();

        // Reduced preview (`max_edge = 40` -> reduced `80×48` < full `200×120`).
        let (preview, _) = render_camera_raw_sdr_preview_with_filters(
            &im,
            &checked,
            None,
            40,
            &empty,
            Cancel::NEVER,
        )?;
        assert_eq!(preview.width, 40);
        // Interior dark pixel (x = width / 4, y = mid_y) is inside coverage -> must NOT be painted white.
        let mid_y = preview.height / 2;
        let interior_px = preview.pixels[(mid_y * preview.width + preview.width / 4) as usize];
        assert!(
            interior_px[1] < 0.9,
            "interior panorama pixel was falsely marked outside: {interior_px:?}"
        );
        // Far-left and far-right pixels (x = 0 and x = width - 1) are outside coverage -> white.
        let left_px = preview.pixels[(mid_y * preview.width) as usize];
        let right_px = preview.pixels[(mid_y * preview.width + preview.width - 1) as usize];
        assert_eq!(left_px, [1.0; 3], "left uncovered edge must stay white");
        assert_eq!(right_px, [1.0; 3], "right uncovered edge must stay white");

        // Same check on `threshold_master` at reduced `max_edge = 40`: interior is finite,
        // right uncovered edge is NaN (previously right edge mapped onto interior!).
        let marked = threshold_master(&im, &checked, None, Err(40), Cancel::NEVER)?;
        let marked_center = marked.pixels[(mid_y * marked.width + marked.width / 2) as usize];
        let marked_right = marked.pixels[(mid_y * marked.width + marked.width - 1) as usize];
        assert!(
            marked_center.iter().all(|v| v.is_finite()),
            "interior panorama pixel in threshold_master must stay finite: {marked_center:?}"
        );
        assert!(
            marked_right.iter().all(|v| v.is_nan()),
            "right uncovered panorama edge in threshold_master must be NaN: {marked_right:?}"
        );

        // `PreviewRenderer::render_region_preview` produces a reduced (<= half per axis)
        // preview under Camera Raw SDR rather than rendering full resolution twice,
        // rejects invalid region bounds, and preserves sub-pixel edge alignment even on
        // odd region origins.
        let mut renderer = PreviewRenderer::default();
        renderer.set_sdr_rendition(SdrRenditionMode::CameraRaw);
        let region = [40, 20, 80, 60];
        let draft = renderer.render_region_preview(&im, &checked, region, Cancel::NEVER)?;
        assert!(
            draft.width < region[2] && draft.height < region[3],
            "render_region_preview must render reduced dimensions, got {}x{} for {}x{}",
            draft.width,
            draft.height,
            region[2],
            region[3]
        );
        for bad in [
            [0, 0, 0, 20],
            [0, 0, 20, 0],
            [180, 0, 40, 20],
            [0, 110, 20, 20],
        ] {
            assert!(
                renderer
                    .render_region_preview(&im, &checked, bad, Cancel::NEVER)
                    .is_err(),
                "invalid region {bad:?} must be rejected"
            );
        }

        // Odd-origin region straddling the sharp vertical edge at x = w / 2 (100):
        // edge transition in the reduced preview must map within 0.5 preview px of
        // the full-resolution region's edge.
        let odd_region = [53, 31, 90, 50];
        let full_region = renderer.render(&im, &checked, 0, Some(odd_region), Cancel::NEVER)?;
        let odd_draft = renderer.render_region_preview(&im, &checked, odd_region, Cancel::NEVER)?;
        let find_edge = |img: &crate::rendered::Rendered| -> f32 {
            let row = (img.height / 2) as usize;
            let mut best_x = 0usize;
            let mut best_d = -1.0f32;
            for x in 1..img.width as usize {
                let a = img.pixels[row * img.width as usize + x - 1][1];
                let b = img.pixels[row * img.width as usize + x][1];
                let d = (b - a).abs();
                if d > best_d {
                    best_d = d;
                    best_x = x;
                }
            }
            best_x as f32 / img.width as f32
        };
        let full_edge = find_edge(&full_region);
        let draft_edge = find_edge(&odd_draft);
        let shift_px = (full_edge - draft_edge).abs() * odd_draft.width as f32;
        assert!(
            shift_px < 1.0,
            "Camera Raw region preview shifted sharp edge by {shift_px:.2} preview px \
             (full={full_edge:.4}, draft={draft_edge:.4})"
        );

        // Tight crop on a larger image must keep detail up to cropped dimensions rather
        // than reducing before cropping and losing resolution.
        let mut cropped_r = hdr_recipe(&im);
        cropped_r.exposure = 1.5;
        cropped_r.crop = [0.25, 0.25, 0.5, 0.5]; // 50x30 cropped region out of 200x120
        let cropped_checked = cropped_r.checked()?;
        let (cropped_prev, _) = render_camera_raw_sdr_preview_with_filters(
            &im,
            &cropped_checked,
            None,
            40,
            &empty,
            Cancel::NEVER,
        )?;
        assert_eq!(
            cropped_prev.width, 40,
            "tightly cropped Camera Raw preview must reach requested max_edge"
        );

        // Region draft preserves whole-photo vignette geometry: on the top-left
        // quadrant of a uniform gray image with strong negative vignette, the outer
        // photo corner (0, 0) must be noticeably darker than the photo-center corner
        // (w-1, h-1), rather than centering the vignette on the subrect itself.
        let uniform = CameraImage {
            width: 160,
            height: 160,
            recovered: Default::default(),
            pixels: vec![[0.35, 0.35, 0.35]; 160 * 160].into(),
            metadata: Metadata {
                width: 160,
                height: 160,
                wb: [1.; 3],
                daylight_wb: [1.; 3],
                matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        };
        let mut vig_r = hdr_recipe(&uniform);
        vig_r.effects.vignette = -1.0;
        let vig_checked = vig_r.checked()?;
        let corner_draft = renderer.render_region_preview(
            &uniform,
            &vig_checked,
            [0, 0, 80, 80],
            Cancel::NEVER,
        )?;
        let outer_corner = corner_draft.pixels[0][1];
        let photo_center =
            corner_draft.pixels[(corner_draft.height * corner_draft.width - 1) as usize][1];
        assert!(
            outer_corner < photo_center - 0.1,
            "region draft vignette must darken outer photo corner ({outer_corner:.3}) relative to photo center ({photo_center:.3})"
        );

        // ProPhoto-only `judge` / `judge_histogram` under Camera Raw strips Point Color
        // `Visualize Range` rather than falling back to HDR-off.
        let mut vis_r = r.clone();
        let mut swatch = crate::model::point_color::PointColor::sampled([1.0, 0.5, 0.4]);
        swatch.view = crate::model::point_color::SwatchView::VisualizeRange;
        vis_r.point_colors.push(swatch);
        let plain_hist = renderer.judge_histogram(&im, &r, 50, Cancel::NEVER)?;
        let vis_hist = renderer.judge_histogram(&im, &vis_r, 50, Cancel::NEVER)?;
        assert_eq!(
            plain_hist, vis_hist,
            "Visualize Range must not change Camera Raw histogram"
        );
        // `render_to` must also judge in Camera Raw under `Visualize Range` so Fit
        // histograms and clipping warnings agree with `judge` / `judge_histogram`
        // (and differ from HDR-off), while aligning `Judged` to `srgb` dimensions
        // even on aspect-ratio rounding boundaries (`max_edge = 64`: 64×38 vs 64×39).
        let vis_judged = renderer.judge(&im, &vis_r, 50, Cancel::NEVER)?;
        let crate::develop::quality::Output::Pixels(vis_srgb, render_to_judged) =
            renderer.render_to(&im, &vis_r, 50, None, Cancel::NEVER, None)?
        else {
            panic!("CPU Visualize Range render should return Pixels");
        };
        assert_eq!(render_to_judged.histogram, vis_judged.histogram);
        renderer.set_sdr_rendition(SdrRenditionMode::HdrOff);
        let hdr_off_judged = renderer.judge(&im, &vis_r, 50, Cancel::NEVER)?;
        assert_ne!(
            render_to_judged.histogram, hdr_off_judged.histogram,
            "Visualize Range render_to must judge in Camera Raw rather than HDR-off"
        );
        renderer.set_sdr_rendition(SdrRenditionMode::CameraRaw);
        // On a fully covered 200×120 photo at `max_edge = 64` (rounding boundary
        // 64×38 vs 64×39), `match_dimensions` aligns `round_judged` to `round_srgb`
        // so the judged pixel count equals `round_srgb.pixels.len()` (2432, not 2496).
        let mut full_im = im.clone();
        full_im.metadata.coverage = None;
        let crate::develop::quality::Output::Pixels(round_srgb, round_judged) =
            renderer.render_to(&full_im, &vis_r, 64, None, Cancel::NEVER, None)?
        else {
            panic!("CPU Visualize Range render should return Pixels");
        };
        let judged_pixels: u32 = round_judged.histogram.bins[0].iter().sum();
        assert_eq!(
            judged_pixels as usize,
            round_srgb.pixels.len(),
            "match_dimensions must align Camera Raw judged pixels to sRGB buffer size"
        );
        // When Panel::ColorMixer is turned off, `vis_r` is no longer visualizing a
        // range swatch once `as_rendered()` applies, so `render_to` stays in Camera Raw SDR.
        let mut mixer_off_vis = vis_r.clone();
        mixer_off_vis.panels.set(
            crate::model::panels::Panel::ColorMixer,
            crate::model::panels::PanelState::Off,
        );
        let crate::develop::quality::Output::Pixels(mixer_off_srgb, _) =
            renderer.render_to(&full_im, &mixer_off_vis, 50, None, Cancel::NEVER, None)?
        else {
            panic!("Camera Raw render with ColorMixer off should return Pixels");
        };
        let mut mixer_off_plain = r.clone();
        mixer_off_plain.panels.set(
            crate::model::panels::Panel::ColorMixer,
            crate::model::panels::PanelState::Off,
        );
        let crate::develop::quality::Output::Pixels(plain_srgb, _) =
            renderer.render_to(&full_im, &mixer_off_plain, 50, None, Cancel::NEVER, None)?
        else {
            panic!("Camera Raw render should return Pixels");
        };
        assert_eq!(
            mixer_off_srgb.pixels, plain_srgb.pixels,
            "ColorMixer Off must keep render_to in Camera Raw SDR even if swatch view is VisualizeRange"
        );
        let _ = vis_srgb;
        Ok(())
    }

    /// Darkening vignettes with Highlights in HDR: Highlight Priority (S3) and Color
    /// Priority (S4) protect bright corners as `vignette_highlights` rises, match
    /// across whole-frame and region renders without seams, preserve grain + vignette
    /// and lightening / Paint Overlay behavior.
    #[test]
    fn hdr_darkening_vignette_highlights_protects_bright_corners_and_matches_regions() -> Result<()>
    {
        use crate::model::effects::VignetteStyle;
        let im = grays(&[2.; 8]);
        let base_r = hdr_recipe(&im);
        let base = render_hdr(&im, &base_r.checked()?, None, 0, Cancel::NEVER)?;
        let at =
            |o: &crate::rendered::HdrImage, x: u32, y: u32| o.pixels[(y * o.width + x) as usize][1];

        for style in [
            VignetteStyle::HighlightPriority,
            VignetteStyle::ColorPriority,
        ] {
            let mut r0 = base_r.clone();
            r0.effects.vignette = -0.6;
            r0.effects.vignette_style = style;
            r0.effects.vignette_highlights = 0.0;
            let out0 = render_hdr(&im, &r0.checked()?, None, 0, Cancel::NEVER)?;

            let mut r50 = r0.clone();
            r50.effects.vignette_highlights = 0.5;
            let out50 = render_hdr(&im, &r50.checked()?, None, 0, Cancel::NEVER)?;

            let mut r100 = r0;
            r100.effects.vignette_highlights = 1.0;
            let r100_checked = r100.checked()?;
            let out100 = render_hdr(&im, &r100_checked, None, 0, Cancel::NEVER)?;

            let (c_base, c0, c50, c100) = (
                at(&base, 0, 0),
                at(&out0, 0, 0),
                at(&out50, 0, 0),
                at(&out100, 0, 0),
            );
            assert!(
                c0 < c50 && c50 < c100 && c100 <= c_base * 1.01,
                "{style:?}: corner should brighten monotonically with Highlights: base={c_base}, hl0={c0}, hl50={c50}, hl100={c100}"
            );
            // Color Priority S4 white = 1.0 protects light above white completely at hl = 100.
            if style == VignetteStyle::ColorPriority {
                assert!(
                    (c100 / c_base - 1.).abs() < 1e-3,
                    "ColorPriority hl=100 must fully protect above-white corner: {c100} vs {c_base}"
                );
            }
            // Region render matches whole frame with no seam.
            let region = render_hdr_region(&im, &r100_checked, None, [0, 0, 16, 6], Cancel::NEVER)?;
            for row in 0..6 {
                for col in 0..16 {
                    let a = out100.pixels[(row * out100.width + col) as usize];
                    let b = region.pixels[(row * 16 + col) as usize];
                    for ch in 0..3 {
                        assert!(
                            (a[ch] - b[ch]).abs() <= 1e-4 * a[ch].max(1.),
                            "{style:?} region mismatch at ({col},{row}): {a:?} vs {b:?}"
                        );
                    }
                }
            }
            // Grain still applies alongside S3/S4 darkening vignette.
            let mut with_grain = r50;
            with_grain.effects.grain = 0.6;
            let grained = render_hdr(&im, &with_grain.checked()?, None, 0, Cancel::NEVER)?;
            let max_diff = grained
                .pixels
                .iter()
                .zip(&out50.pixels)
                .map(|(a, b)| (a[1] - b[1]).abs())
                .fold(0f32, f32::max);
            assert!(
                max_diff > 0.05,
                "{style:?}: grain must apply with darkening vignette"
            );
        }
        // Lightening vignette and Paint Overlay stay active in HDR spatial finish.
        for (vig, style) in [
            (0.6, VignetteStyle::HighlightPriority),
            (0.6, VignetteStyle::ColorPriority),
            (-0.6, VignetteStyle::PaintOverlay),
        ] {
            let mut r = base_r.clone();
            r.effects.vignette = vig;
            r.effects.vignette_style = style;
            r.effects.vignette_highlights = 0.5;
            let out = render_hdr(&im, &r.checked()?, None, 0, Cancel::NEVER)?;
            assert!(
                (at(&out, 0, 0) - at(&base, 0, 0)).abs() > 0.05,
                "{style:?} vig={vig} must still affect corner"
            );
        }
        Ok(())
    }

    /// Mask Color Grading, Mask Point Tone Curves, and negative Mask Dehaze render in
    /// the HDR master above and below white, respect spatial mask weights, Curve -> Grade
    /// ordering, B&W toning, and refuse unmeasured bounds.
    #[test]
    fn hdr_mask_color_grading_point_curves_and_negative_dehaze_render() -> Result<()> {
        use crate::color::curve::ToneCurve;
        use crate::model::color_grading::ColorGrading;
        use crate::model::masks::{LocalAdjust, LocalCurves, MaskComponent, MaskGroup, MaskShape};

        let im = patches(&[
            [0.03, 0.03, 0.03],
            [0.2, 0.2, 0.2],
            [0.8, 0.8, 0.8],
            [2.0, 2.0, 2.0],
            [4.0, 4.0, 4.0],
            [2.0, 1.0, 0.5],
        ]);
        let base = hdr_recipe(&im);
        let base_out = render_hdr(&im, &base.checked()?, None, 0, Cancel::NEVER)?;

        let full_mask = |adjust: LocalAdjust, curves: LocalCurves, amount: f32| {
            let mut r = base.clone();
            r.masks = vec![MaskGroup {
                components: vec![MaskComponent {
                    invert: true,
                    ..MaskComponent::new(MaskShape::Linear {
                        from: [0., -3.],
                        to: [0., -2.9],
                    })
                }],
                adjust,
                curves,
                amount,
                ..Default::default()
            }];
            r
        };

        // 1. Mask Color Grading: warm highlights tint + lift above white, scales with Amount.
        let grading = ColorGrading {
            highlights: [35. / 360., 0.6, 0.25],
            shadows: [215. / 360., 0.5, -0.2],
            blending: 0.7,
            balance: 0.25,
            ..Default::default()
        };
        let mg_half = render_hdr(
            &im,
            &full_mask(
                LocalAdjust {
                    grading,
                    ..Default::default()
                },
                LocalCurves::default(),
                0.5,
            )
            .checked()?,
            None,
            0,
            Cancel::NEVER,
        )?;
        let mg_full = render_hdr(
            &im,
            &full_mask(
                LocalAdjust {
                    grading,
                    ..Default::default()
                },
                LocalCurves::default(),
                1.0,
            )
            .checked()?,
            None,
            0,
            Cancel::NEVER,
        )?;
        // Patch 3 is neutral above white (scene 2.0 -> master > 2.0): warm highlight tint
        // lifts R over B and grows from Amount 0.5 to 1.0.
        let p3_base = base_out.pixels[4 * base_out.width as usize + 3 * 8 + 4];
        let p3_half = mg_half.pixels[4 * mg_half.width as usize + 3 * 8 + 4];
        let p3_full = mg_full.pixels[4 * mg_full.width as usize + 3 * 8 + 4];
        assert!(
            p3_half[0] > p3_base[0] && p3_full[0] > p3_half[0] && p3_full[0] > p3_full[2] * 1.15,
            "base={p3_base:?} half={p3_half:?} full={p3_full:?}"
        );

        // 2. Mask Point Tone Curves: full-frame master S-curve matches global master S-curve
        // at Amount 1.0 (including above white and at Refine Saturation 50%).
        let s_curve = ToneCurve {
            points: vec![
                [0., 0.],
                [64. / 255., 44. / 255.],
                [128. / 255., 132. / 255.],
                [192. / 255., 214. / 255.],
                [1., 1.],
            ],
            ..Default::default()
        };
        let mut global_s = base.clone();
        global_s.curve = s_curve.clone();
        global_s.curve_saturation = 0.5;
        let global_s_out = render_hdr(&im, &global_s.checked()?, None, 0, Cancel::NEVER)?;
        let mask_s_out = render_hdr(
            &im,
            &full_mask(
                LocalAdjust::default(),
                LocalCurves {
                    master: s_curve.clone(),
                    refine_saturation: 0.5,
                    ..Default::default()
                },
                1.0,
            )
            .checked()?,
            None,
            0,
            Cancel::NEVER,
        )?;
        for (a, b) in global_s_out.pixels.iter().zip(&mask_s_out.pixels) {
            for ch in 0..3 {
                assert!(
                    (a[ch] - b[ch]).abs() <= 1e-3 * b[ch].max(0.05),
                    "full-frame mask S-curve must match global S-curve: {a:?} vs {b:?}"
                );
            }
        }

        // Channel curves work above white and tone Black & White just like SDR.
        let mut bw_curves = full_mask(
            LocalAdjust::default(),
            LocalCurves {
                channels: [
                    ToneCurve {
                        points: vec![[0., 0.], [0.5, 0.65], [1., 1.]],
                        ..Default::default()
                    },
                    ToneCurve::default(),
                    ToneCurve::default(),
                ],
                ..Default::default()
            },
            1.0,
        );
        bw_curves.effects.monochrome = true;
        let bw_out = render_hdr(&im, &bw_curves.checked()?, None, 0, Cancel::NEVER)?;
        let p1_bw = bw_out.pixels[4 * bw_out.width as usize + 8 + 4];
        assert!(
            p1_bw[0] > p1_bw[1] * 1.1,
            "mask red curve must tone B&W: {p1_bw:?}"
        );

        // 3. Negative Mask Dehaze renders down to −100 cleanly.
        for dehaze in [-0.5, -0.7, -1.0] {
            let dhz = full_mask(
                LocalAdjust {
                    dehaze,
                    ..Default::default()
                },
                LocalCurves::default(),
                1.0,
            );
            render_hdr(&im, &dhz.checked()?, None, 0, Cancel::NEVER)?;
        }
        // Mask Color Grading renders through Amount 200%, scaling linearly in u-space.
        let mg_150 = render_hdr(
            &im,
            &full_mask(
                LocalAdjust {
                    grading,
                    ..Default::default()
                },
                LocalCurves::default(),
                1.5,
            )
            .checked()?,
            None,
            0,
            Cancel::NEVER,
        )?;
        let mg_200 = render_hdr(
            &im,
            &full_mask(
                LocalAdjust {
                    grading,
                    ..Default::default()
                },
                LocalCurves::default(),
                2.0,
            )
            .checked()?,
            None,
            0,
            Cancel::NEVER,
        )?;
        let p3_150 = mg_150.pixels[4 * mg_150.width as usize + 3 * 8 + 4];
        let p3_200 = mg_200.pixels[4 * mg_200.width as usize + 3 * 8 + 4];
        assert!(
            p3_150[0] > p3_full[0] && p3_200[0] > p3_150[0],
            "full={p3_full:?} a150={p3_150:?} a200={p3_200:?}"
        );

        // Mask Curve ending left of white at Amount > 100% still refuses, while standard
        // [0, 1] mask point tone curves render in HDR above Amount 100%.
        let err = render_hdr(
            &im,
            &full_mask(
                LocalAdjust::default(),
                LocalCurves {
                    master: crate::color::curve::ToneCurve {
                        points: vec![
                            [0., 0.],
                            [128. / 255., 128. / 255.],
                            [230. / 255., 240. / 255.],
                        ],
                        ..Default::default()
                    },
                    ..Default::default()
                },
                1.5,
            )
            .checked()?,
            None,
            0,
            Cancel::NEVER,
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("Curve that ends left of white at Amount above 100%"),
            "{err}"
        );
        assert!(
            render_hdr(
                &im,
                &full_mask(
                    LocalAdjust::default(),
                    LocalCurves {
                        master: s_curve,
                        ..Default::default()
                    },
                    1.5,
                )
                .checked()?,
                None,
                0,
                Cancel::NEVER,
            )
            .is_ok()
        );

        // 4. Wave 3 + negative-Clarity HDR mask operators: Mask Hue at Amount > 100% and
        // overlapping masks, Mask Saturation above +100, and negative Mask Clarity (−100..0).
        let hue_100 = render_hdr(
            &im,
            &full_mask(
                LocalAdjust {
                    hue: 30.,
                    ..Default::default()
                },
                LocalCurves::default(),
                1.0,
            )
            .checked()?,
            None,
            0,
            Cancel::NEVER,
        )?;
        let hue_200 = render_hdr(
            &im,
            &full_mask(
                LocalAdjust {
                    hue: 30.,
                    ..Default::default()
                },
                LocalCurves::default(),
                2.0,
            )
            .checked()?,
            None,
            0,
            Cancel::NEVER,
        )?;
        for (a, b) in hue_100.pixels.iter().zip(&hue_200.pixels) {
            for ch in 0..3 {
                assert!(
                    (a[ch] - b[ch]).abs() < 1e-5,
                    "HDR Mask Hue caps at Amount 100%: {a:?} vs {b:?}"
                );
            }
        }
        // Overlapping Mask Hue masks are order-independent and render cleanly.
        let mut hue_ab = full_mask(
            LocalAdjust {
                hue: 30.,
                ..Default::default()
            },
            LocalCurves::default(),
            1.0,
        );
        let mut second_hue = hue_ab.masks[0].clone();
        second_hue.adjust.hue = 60.;
        hue_ab.masks.push(second_hue);
        let mut hue_ba = hue_ab.clone();
        hue_ba.masks.reverse();
        let out_ab = render_hdr(&im, &hue_ab.checked()?, None, 0, Cancel::NEVER)?;
        let out_ba = render_hdr(&im, &hue_ba.checked()?, None, 0, Cancel::NEVER)?;
        assert_eq!(out_ab.pixels, out_ba.pixels);

        // Mask Saturation > +100: +100 at Amount 150% matches overlapping +75 + +75.
        let sat_150 = render_hdr(
            &im,
            &full_mask(
                LocalAdjust {
                    saturation: 1.0,
                    ..Default::default()
                },
                LocalCurves::default(),
                1.5,
            )
            .checked()?,
            None,
            0,
            Cancel::NEVER,
        )?;
        let mut sat_75x2 = full_mask(
            LocalAdjust {
                saturation: 0.75,
                ..Default::default()
            },
            LocalCurves::default(),
            1.0,
        );
        sat_75x2.masks.push(sat_75x2.masks[0].clone());
        let out_75x2 = render_hdr(&im, &sat_75x2.checked()?, None, 0, Cancel::NEVER)?;
        for (a, b) in sat_150.pixels.iter().zip(&out_75x2.pixels) {
            for ch in 0..3 {
                assert!(
                    (a[ch] - b[ch]).abs() < 1e-5,
                    "overlapping +75 + +75 must match +100 at Amount 150%: {a:?} vs {b:?}"
                );
            }
        }

        // Negative Mask Clarity (−100..0) renders in HDR with 0.75× multiplicative mask
        // attenuation (`clarity::combined_neg_alpha`) and refuses below −100.
        let mask_cla100 = render_hdr(
            &im,
            &full_mask(
                LocalAdjust {
                    clarity: -1.0,
                    ..Default::default()
                },
                LocalCurves::default(),
                1.0,
            )
            .checked()?,
            None,
            0,
            Cancel::NEVER,
        )?;
        let mut global_cla100 = base.clone();
        global_cla100.effects.clarity = -1.0;
        let out_g100 = render_hdr(&im, &global_cla100.checked()?, None, 0, Cancel::NEVER)?;
        let out_base = render_hdr(&im, &base.checked()?, None, 0, Cancel::NEVER)?;
        // On the dark-patch edge adjacent to the brighter patch (x = 7, next to x = 8),
        // mask Clarity -100 lifts strictly between base and global Clarity -100 (0.75x).
        let idx = 4 * out_base.width as usize + 7;
        let base_y = out_base.pixels[idx][1];
        let mask_y = mask_cla100.pixels[idx][1];
        let glob_y = out_g100.pixels[idx][1];
        assert!(
            mask_y > base_y && mask_y < glob_y,
            "expected base_y < mask_y < glob_y: base={base_y} mask={mask_y} glob={glob_y}"
        );
        let err_cla = render_hdr(
            &im,
            &full_mask(
                LocalAdjust {
                    clarity: -1.0,
                    ..Default::default()
                },
                LocalCurves::default(),
                1.05,
            )
            .checked()?,
            None,
            0,
            Cancel::NEVER,
        )
        .unwrap_err()
        .to_string();
        assert!(err_cla.contains("A mask's Clarity"), "{err_cla}");
        Ok(())
    }
}
