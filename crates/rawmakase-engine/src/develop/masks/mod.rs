//! Lightroom's Masking panel: masks built from brush, gradient and range components,
//! each with its own local adjustment.
//!
//! Positions are in image space (see [`crate::model::image_frame::ImageFrame`]): normalised to the
//! oriented photo before lens correction, Transform, crop and straightening, so masks
//! stay on the photo when those change. Sizes are fractions of the long edge. The masks
//! themselves are [`crate::model::masks`]'s; this module renders their weights.
use rawmakase_cancel::Cancel;
mod brush;
mod eval;
pub(crate) mod light;
pub(crate) mod local;
mod range;

pub use brush::LiveStroke;
pub(crate) use eval::{MaskWeights, RasterCache, Selection, Weigher};
pub(crate) use local::{LocalCurveLut, LocalDelta, LocalMath};
pub use range::{area_depth, area_luminance, area_sample, depth_histogram, oklab};

/// Bilinear normalized depth (`0` = Near, `1` = Far) at image-space `p` (`[0, 1]²`).
pub fn depth_at(bitmap: &rawmakase_model::storage::bitmaps::Bitmap, p: [f32; 2]) -> Option<f32> {
    eval::raster_depth(bitmap, p)
}

/// Renders a depth map preview (`1.0` = Near / white, `0.0` = Far / black) aligned
/// with the photo's geometry and lens corrections, for the "Show Depth Map" viewport
/// overlay. Without a `region`, `out_w × out_h` covers the whole output. With one
/// (`[x, y, width, height]` in full-size output pixels), `out_w × out_h` must be the
/// region's own size, as for [`overlay_weights`]; any other size returns no weights.
pub fn depth_overlay_weights(
    image: &crate::camera_data::CameraImage,
    recipe: &crate::model::recipe::Recipe,
    bitmap: &rawmakase_model::storage::bitmaps::Bitmap,
    out_w: u32,
    out_h: u32,
    region: Option<[u32; 4]>,
) -> Vec<f32> {
    use crate::develop::image_space::LensMap;
    use crate::model::image_frame::ImageFrame;
    use rayon::prelude::*;

    let mut g = crate::develop::Geometry::new(image, recipe, 0);
    let [x0, y0, w, h] = match region {
        Some(r) if r[2] == out_w && r[3] == out_h => r,
        Some(_) => return Vec::new(),
        None => {
            (g.width, g.height) = (out_w, out_h);
            [0, 0, out_w, out_h]
        }
    };
    if w == 0 || h == 0 || g.width == 0 || g.height == 0 {
        return Vec::new();
    }
    let frame = ImageFrame::new(image);
    let lens = LensMap::new(image, recipe);
    let mut out = vec![0f32; w as usize * h as usize];
    out.par_chunks_mut(w as usize)
        .enumerate()
        .for_each(|(row, dst)| {
            let y = y0 + row as u32;
            for x in 0..w {
                let [sx, sy] = g.source(
                    (x0 + x) as f32 / g.width as f32 + 0.5 / g.width as f32,
                    (y as f32 + 0.5) / g.height as f32,
                );
                if g.outside(sx, sy) {
                    continue;
                }
                let [sx, sy] = lens.as_ref().map_or([sx, sy], |l| l.forward(sx, sy));
                let p = frame.to_image(sx, sy);
                if let Some(d) = eval::raster_depth(bitmap, p) {
                    // Near = bright (1.0), Far = dark (0.0).
                    dst[x as usize] = (1. - d).clamp(0., 1.);
                }
            }
        });
    out
}

/// Single authoritative selector for masks that contribute to a render: visible,
/// non-empty, positive amount, and either non-neutral built-in adjustments,
/// non-identity local curves, or at least one runnable extension filter attached
/// to that mask.
pub(crate) fn active_masks<'a>(
    masks: &'a [crate::model::masks::MaskGroup],
    filters: &'a crate::develop::filters::ResolvedFilters,
) -> impl Iterator<Item = (usize, &'a crate::model::masks::MaskGroup)> {
    masks.iter().enumerate().filter(|(idx, m)| {
        m.is_active()
            || (!m.hidden
                && !m.components.is_empty()
                && m.amount > 0.
                && filters.has_runnable_for_mask(*idx))
    })
}

/// Weights (0–1) of mask `index` over a rendered preview, for the mask overlay. `out`
/// is the render: the whole photo at its own size, or `region` of the full-size
/// output. Range components read pre-filter developed colors (matching `mask_weights_for_key`)
/// when `recipe` has active extension filters, or `out` directly otherwise. `None` when the
/// mask does not exist, has no components or has a raster that cannot be provided.
pub fn overlay_weights(
    image: &crate::camera_data::CameraImage,
    recipe: &crate::model::recipe::Recipe,
    index: usize,
    out: &crate::rendered::Rendered,
    region: Option<[u32; 4]>,
) -> Option<Vec<f32>> {
    let mask = recipe
        .masks
        .get(index)
        .filter(|m| !m.components.is_empty())?;
    let mut g = crate::develop::Geometry::new(image, recipe, 0);
    let region = match region {
        Some(r) if r[2] == out.width && r[3] == out.height => r,
        Some(_) => return None,
        None => {
            // The Fit render's pixels cover the whole output at its own size.
            (g.width, g.height) = (out.width, out.height);
            [0, 0, out.width, out.height]
        }
    };
    let weigher = Weigher::new(image, &recipe.masks, Selection::One(index)).ok()?;
    let pre_filter =
        if mask.components.iter().any(|c| c.shape.is_range()) && recipe.has_active_filters() {
            let mut plain = recipe.as_rendered().into_owned();
            plain.masks.clear();
            plain.filters.clear();
            plain.sharpening = 0.;
            crate::model::point_color::without_visualization(&mut plain.point_colors);
            plain.hdr.enabled = false;
            plain.hdr.sdr = Default::default();
            // Resolve before clearing vignette and grain so enhanced-profile looks cannot
            // re-introduce a Highlight/Color Priority vignette before range evaluation.
            let mut plain = plain.resolved(&image.metadata).into_owned();
            plain.effects.vignette = 0.;
            plain.effects.grain = 0.;
            let plain = &plain;
            crate::develop::pipeline::render_region_inner(
                crate::develop::pipeline::Source::new(image),
                plain,
                &g,
                region,
                0.,
                Cancel::NEVER,
                crate::color::OutputSpace::Srgb,
            )
            .ok()
        } else {
            None
        };
    let range_source = pre_filter.as_ref().unwrap_or(out);
    let w = weigher.weights(image, recipe, &g, region, Some(range_source));
    Some(w.data.iter().map(|v| *v as f32 / 255.).collect())
}

/// Overlay alpha (`0..=255`) of mask `index` over the whole output fitted within
/// `max_edge` (`0` for full resolution), resolving `recipe` against `image.metadata`
/// using the same panel policy as rendering. Range components render the pre-mask
/// developed image at the overlay dimensions so they evaluate actual photo pixels;
/// non-range masks skip that render and allocate no pixel buffer. Returns `Ok(None)`
/// when mask `index` does not exist or has no components (including when the Masks
/// panel is switched off).
pub fn overlay_weights_at(
    image: &crate::camera_data::CameraImage,
    recipe: &crate::model::valid::ValidRecipe<'_>,
    index: usize,
    max_edge: u32,
) -> anyhow::Result<Option<(u32, u32, Vec<u8>)>> {
    let resolved_state = crate::develop::quality::resolve(image, recipe);
    let resolved = resolved_state.recipe.as_ref();
    let Some(mask) = resolved
        .masks
        .get(index)
        .filter(|m| !m.components.is_empty())
    else {
        return Ok(None);
    };
    if let Some(profile) = &resolved.profile {
        profile.ensure_camera(&image.metadata)?;
    }
    rawmakase_model::storage::mask_assets::ensure_shaped(crate::model::masks::bitmap_refs(
        std::slice::from_ref(mask),
    ))?;
    rawmakase_model::storage::mask_assets::ensure_depths(crate::model::masks::depth_refs(
        std::slice::from_ref(mask),
    ))?;
    let mut g = resolved_state.geometry;
    let (pw, ph) = crate::develop::quality::output_size(g.width, g.height, max_edge);
    (g.width, g.height) = (pw, ph);
    let region = [0, 0, pw, ph];
    let range_frame = if mask.components.iter().any(|c| c.shape.is_range()) {
        // Clone the already-resolved recipe so enhanced-profile looks apply once
        // and both user and profile post-crop vignette stay suppressed before range evaluation.
        let mut plain = resolved.clone();
        plain.masks.clear();
        plain.filters.clear();
        plain.sharpening = 0.;
        plain.effects.vignette = 0.;
        plain.effects.grain = 0.;
        crate::model::point_color::without_visualization(&mut plain.point_colors);
        plain.hdr.enabled = false;
        plain.hdr.sdr = Default::default();
        let plain_resolved = crate::develop::quality::Resolved {
            recipe: std::borrow::Cow::Owned(plain),
            geometry: resolved_state.geometry,
        };
        let mut notices = Vec::new();
        let rendered = crate::develop::quality::render_preview(
            image,
            &plain_resolved,
            None,
            max_edge,
            None,
            crate::color::OutputSpace::Srgb,
            &crate::develop::filters::ResolvedFilters::default(),
            &mut notices,
            Cancel::NEVER,
            None,
        )?
        .into_pixels()?;
        Some(rendered)
    } else {
        None
    };
    let weigher = Weigher::new(image, &resolved.masks, Selection::One(index))?;
    let w = weigher.weights(image, resolved, &g, region, range_frame.as_ref());
    Ok(Some((pw, ph, std::sync::Arc::unwrap_or_clone(w.data))))
}

/// Version of [`selection_input`]'s policy; part of what a generated selection records.
pub const SELECTION_INPUT_VERSION: u32 = 1;

/// The longest side, in pixels, of the image [`selection_input`] gives a
/// selection model. The networks look at about 1024; more only makes the
/// stored raster larger. Two programs record the same identity for one
/// request only when they render the photo alike, at this size and
/// [`SELECTION_INPUT_VERSION`].
pub const SELECTION_INPUT_EDGE: u32 = 1280;

/// What a selection was asked to find, part of its raster's identity
/// ([`selection_input_identity`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SelectionAsked<'a> {
    /// Found from the photo alone, as Select Subject and Select Sky do.
    Auto,
    /// A prompt: clicks in the order they were made, and a box
    /// (`[left, top, right, bottom]`), as fractions of the image frame.
    Prompt {
        clicks: &'a [PromptClick],
        bounds: Option<[f32; 4]>,
    },
}

/// One click of a [`SelectionAsked::Prompt`]: where, as fractions of the
/// image frame's width and height, and whether it adds what is under it
/// (`true`) or takes it away.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PromptClick {
    pub x: f32,
    pub y: f32,
    pub positive: bool,
}

/// What a selection was asked, as the text its raster's identity is made
/// from: `auto`, or `prompt` and each click and the box, each value rounded
/// to four places (`-0.0` reads `-0.0000`). Saved masks record identities made
/// from it, so it never changes form.
fn selection_input_text(asked: SelectionAsked<'_>) -> String {
    match asked {
        SelectionAsked::Auto => "auto".to_owned(),
        SelectionAsked::Prompt { clicks, bounds } => {
            let mut text = "prompt".to_owned();
            for c in clicks {
                text.push_str(&format!("|{:.4},{:.4},{}", c.x, c.y, c.positive));
            }
            if let Some([left, top, right, bottom]) = bounds {
                text.push_str(&format!("|[{left:.4}, {top:.4}, {right:.4}, {bottom:.4}]"));
            }
            text
        }
    }
}

/// The digest a selection's input image is known by: its size, its pixels
/// (8-bit RGB, rows packed, as [`selection_input_recipe`] renders them) and
/// [`SELECTION_INPUT_VERSION`]; 32 hex digits. Saved masks record it.
pub fn selection_image_key(width: u32, height: u32, rgb: &[u8]) -> String {
    use rawmakase_model::storage::{FNV_OFFSET, fnv1a};
    let header = [
        width.to_le_bytes(),
        height.to_le_bytes(),
        SELECTION_INPUT_VERSION.to_le_bytes(),
    ]
    .concat();
    let hash = |seed| fnv1a(fnv1a(seed, &header), rgb);
    format!("{:016x}{:016x}", hash(FNV_OFFSET), hash(0x84222325cbf29ce4))
}

/// What a selection's raster records as made from, so its provenance names
/// exactly what made it: the image ([`selection_image_key`]), what the
/// answer depends on besides the pixels (`model_key`, the model's and its
/// processing's identity), the `generator` asked (for the built-in
/// selections, [`FEATURE_SUBJECT`](crate::model::masks::FEATURE_SUBJECT) and
/// [`FEATURE_SKY`](crate::model::masks::FEATURE_SKY)), and what it was
/// `asked`; 16 hex digits. Saved values are only read, never computed again.
pub fn selection_input_identity(
    image_key: &str,
    model_key: &str,
    generator: &str,
    asked: SelectionAsked<'_>,
) -> String {
    let input = selection_input_text(asked);
    use rawmakase_model::storage::{FNV_OFFSET, fnv1a};
    let source = fnv1a(
        fnv1a(FNV_OFFSET, image_key.as_bytes()),
        model_key.as_bytes(),
    );
    let text = format!("{source:016x}|{generator}|{input}");
    format!("{:016x}", fnv1a(FNV_OFFSET, text.as_bytes()))
}

/// The settings a selection model sees the photo with: the camera's rendering
/// without the user's tone, color, profile or geometry, so one photo gives one input
/// however it is edited. Spot removal, red eye and Infrared Dust Removal stay, since
/// they change the content to select; lens distortion, crop, rotation and finishing do not, so the result
/// registers exactly with the image frame.
pub fn selection_input_recipe(user: &crate::model::recipe::Recipe) -> crate::model::recipe::Recipe {
    let mut r = crate::model::recipe::Recipe {
        lens_builtin: false,
        sharpening: 0.,
        camera_exposure: user.camera_exposure,
        retouch: user.retouch.clone(),
        red_eye: user.red_eye.clone(),
        infrared_dust: user.infrared_dust.clone(),
        film_dust: user.film_dust.clone(),
        ..Default::default()
    };
    // A switched-off Spot Removal or Red Eye renders nothing, here as in the edit.
    for panel in [
        crate::model::panels::Panel::SpotRemoval,
        crate::model::panels::Panel::RedEye,
    ] {
        r.panels.set(panel, user.panels.state(panel));
    }
    r
}

/// The photo as a selection model takes it: sRGB, oriented, over the camera's default
/// crop (the image frame), at most [`SELECTION_INPUT_EDGE`] pixels on the long side.
pub fn selection_input(
    image: &crate::camera_data::CameraImage,
    user: &crate::model::recipe::Recipe,
    cancel: Cancel<'_>,
) -> anyhow::Result<crate::rendered::Rendered> {
    let max_edge = SELECTION_INPUT_EDGE;
    let mut recipe = selection_input_recipe(user);
    // The model looks at about a megapixel: reduce the sensor image first, as Fit
    // does, instead of developing every pixel only to throw most of them away (a
    // scan's dust healed first, which the reduced copy can't be).
    let reduced = crate::develop::quality::healed_preview(image, &recipe, max_edge, cancel)?;
    recipe.film_dust.enabled = false;
    crate::develop::render(&reduced, &recipe.checked()?, max_edge, cancel)
}

/// How many times a small prompt box's long side the crop window spans, so the
/// model keeps enough surrounding scene context (e.g. the whole face around
/// lips, or the coat around a button) to recognise what is inside the box.
const CROP_CONTEXT_SCALE: f64 = 6.0;
/// Smallest crop window side in native photo pixels. Half of SAM 2's 1024 px
/// encoder input gives tiny objects (coat buttons, stud earrings) twice the
/// decoder grid resolution while still keeping real surrounding context.
const MIN_CROP_SIDE: f64 = 512.0;
/// Cropping only runs when the padded window covers at most this fraction of the
/// photo's area; larger objects stay on the cached full-photo input.
const MAX_CROP_AREA_FRACTION: f64 = 0.5;

/// Why a selection input is cropped to a sub-region of the photo.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SelectionFocus {
    /// A dragged prompt box (`[x0, y0, x1, y1]` in `[0, 1]²`): padded by
    /// [`CROP_CONTEXT_SCALE`] so the model sees surrounding context.
    Box([f32; 4]),
    /// The visible viewport (`[x0, y0, x1, y1]` in `[0, 1]²`) for a zoomed-in
    /// click: used directly (expanded to at least [`MIN_CROP_SIDE`]) so
    /// consecutive clicks in the same zoomed view share one cached embedding.
    Viewport([f32; 4]),
}

/// A cropped sub-region of the image frame rendered for a small selection prompt.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SelectionCrop {
    /// Exact `[x0, y0, x1, y1]` of the rendered pixels in the normalised `[0, 1]²`
    /// image frame.
    pub rect: [f32; 4],
    /// Full oriented image-frame dimensions, in pixels.
    pub full_width: u32,
    pub full_height: u32,
}

/// The padded crop window in `[0, 1]²` image-frame space for a prompt `bounds`
/// (`[x0, y0, x1, y1]`) on a photo of `full_width` × `full_height` pixels, or
/// `None` when the box is large enough that the full photo should be used.
pub fn selection_crop_rect(
    full_width: u32,
    full_height: u32,
    bounds: [f32; 4],
) -> Option<[f32; 4]> {
    selection_focus_crop_rect(full_width, full_height, SelectionFocus::Box(bounds))
}

/// The crop window in `[0, 1]²` image-frame space for `focus` on a photo of
/// `full_width` × `full_height` pixels, or `None` when the region is large
/// enough that the full photo should be used.
pub fn selection_focus_crop_rect(
    full_width: u32,
    full_height: u32,
    focus: SelectionFocus,
) -> Option<[f32; 4]> {
    if full_width == 0 || full_height == 0 {
        return None;
    }
    let bounds = match focus {
        SelectionFocus::Box(b) | SelectionFocus::Viewport(b) => b,
    };
    if !bounds.iter().all(|v| v.is_finite()) || bounds[2] <= bounds[0] || bounds[3] <= bounds[1] {
        return None;
    }
    let bx0 = f64::from(bounds[0].clamp(0.0, 1.0));
    let by0 = f64::from(bounds[1].clamp(0.0, 1.0));
    let bx1 = f64::from(bounds[2].clamp(0.0, 1.0));
    let by1 = f64::from(bounds[3].clamp(0.0, 1.0));
    if bx1 <= bx0 || by1 <= by0 {
        return None;
    }
    let w = f64::from(full_width);
    let h = f64::from(full_height);
    let pbw = (bx1 - bx0) * w;
    let pbh = (by1 - by0) * h;
    let cx = (bx0 + bx1) * 0.5 * w;
    let cy = (by0 + by1) * 0.5 * h;
    let (cw, ch) = match focus {
        SelectionFocus::Box(_) => {
            let side = (pbw.max(pbh) * CROP_CONTEXT_SCALE).max(MIN_CROP_SIDE);
            (side.max(pbw).min(w), side.max(pbh).min(h))
        }
        SelectionFocus::Viewport(_) => {
            (pbw.max(MIN_CROP_SIDE).min(w), pbh.max(MIN_CROP_SIDE).min(h))
        }
    };
    if cw * ch > w * h * MAX_CROP_AREA_FRACTION {
        return None;
    }
    let x0 = (cx - cw * 0.5).clamp(0.0, (w - cw).max(0.0));
    let x1 = (x0 + cw).min(w);
    let y0 = (cy - ch * 0.5).clamp(0.0, (h - ch).max(0.0));
    let y1 = (y0 + ch).min(h);
    Some([
        (x0 / w) as f32,
        (y0 / h) as f32,
        (x1 / w) as f32,
        (y1 / h) as f32,
    ])
}

/// Renders the selection input for `focus`: when `focus` is small enough
/// ([`selection_focus_crop_rect`]), renders only a crop around it from the
/// full-resolution photo (capped at [`SELECTION_INPUT_EDGE`] on the crop's long
/// side) and returns the exact [`SelectionCrop`] that was rendered; otherwise
/// renders the full photo as [`selection_input`] does.
pub fn selection_input_region(
    image: &crate::camera_data::CameraImage,
    user: &crate::model::recipe::Recipe,
    focus: SelectionFocus,
    cancel: Cancel<'_>,
) -> anyhow::Result<(crate::rendered::Rendered, Option<SelectionCrop>)> {
    let recipe = selection_input_recipe(user);
    let full_g = crate::develop::Geometry::new(image, &recipe, 0);
    let Some([x0, y0, x1, y1]) = selection_focus_crop_rect(full_g.width, full_g.height, focus)
    else {
        return Ok((selection_input(image, user, cancel)?, None));
    };
    let checked = recipe.checked()?;
    let rx0 = ((f64::from(x0) * f64::from(full_g.width)).floor() as u32)
        .min(full_g.width.saturating_sub(1));
    let ry0 = ((f64::from(y0) * f64::from(full_g.height)).floor() as u32)
        .min(full_g.height.saturating_sub(1));
    let rx1 =
        ((f64::from(x1) * f64::from(full_g.width)).ceil() as u32).clamp(rx0 + 1, full_g.width);
    let ry1 =
        ((f64::from(y1) * f64::from(full_g.height)).ceil() as u32).clamp(ry0 + 1, full_g.height);
    let crop_w = rx1 - rx0;
    let crop_h = ry1 - ry0;
    let long = crop_w.max(crop_h);
    let rendered = if long > SELECTION_INPUT_EDGE {
        let scale = f64::from(SELECTION_INPUT_EDGE) / f64::from(long);
        let w = ((f64::from(crop_w) * scale).round() as u32).max(1);
        let h = ((f64::from(crop_h) * scale).round() as u32).max(1);
        // Cap each rendered strip to ~4 MP (~48 MiB of RGB f32) so large crops
        // on high-megapixel photos never allocate hundreds of MiB at once.
        const MAX_STRIP_PIXELS: u64 = 4 * 1024 * 1024;
        if u64::from(crop_w) * u64::from(crop_h) <= MAX_STRIP_PIXELS {
            let full = crate::develop::quality::render(
                image,
                &checked,
                0,
                Some([rx0, ry0, crop_w, crop_h]),
                cancel,
            )?;
            let pixels =
                super::pipeline::box_reduce_slice(&full.pixels, full.width, full.height, w, h);
            crate::rendered::Rendered {
                width: w,
                height: h,
                pixels,
            }
        } else {
            let max_src_rows = (MAX_STRIP_PIXELS / u64::from(crop_w).max(1)).max(1) as u32;
            let band_out_rows =
                ((u64::from(max_src_rows) * u64::from(h)) / u64::from(crop_h).max(1)).max(1) as u32;
            let x_bounds: Vec<(u32, u32)> = (0..w)
                .map(|x| {
                    let bx0 = (u64::from(x) * u64::from(crop_w) / u64::from(w)) as u32;
                    let bx1 =
                        ((u64::from(x + 1) * u64::from(crop_w) / u64::from(w)) as u32).max(bx0 + 1);
                    (bx0, bx1)
                })
                .collect();
            let mut renderer = crate::develop::PreviewRenderer::default();
            let mut pixels = vec![[0.; 3]; w as usize * h as usize];
            let mut out_y0 = 0u32;
            while out_y0 < h {
                cancel.check("Selection cancelled")?;
                let out_y1 = (out_y0 + band_out_rows).min(h);
                let strip_sy0 = (u64::from(out_y0) * u64::from(crop_h) / u64::from(h)) as u32;
                let last_y0 = (u64::from(out_y1 - 1) * u64::from(crop_h) / u64::from(h)) as u32;
                let strip_sy1 = ((u64::from(out_y1) * u64::from(crop_h) / u64::from(h)) as u32)
                    .max(last_y0 + 1)
                    .min(crop_h);
                let strip = renderer.render(
                    image,
                    &recipe,
                    0,
                    Some([rx0, ry0 + strip_sy0, crop_w, strip_sy1 - strip_sy0]),
                    cancel,
                )?;
                renderer.clear_region_samples();
                for y in out_y0..out_y1 {
                    let y0 = (u64::from(y) * u64::from(crop_h) / u64::from(h)) as u32 - strip_sy0;
                    let y1 = ((u64::from(y + 1) * u64::from(crop_h) / u64::from(h)) as u32)
                        .max(y0 + strip_sy0 + 1)
                        .min(crop_h)
                        - strip_sy0;
                    let rows = y1 - y0;
                    let row = &mut pixels[y as usize * w as usize..(y as usize + 1) * w as usize];
                    for yy in y0..y1 {
                        let base = yy as usize * strip.width as usize;
                        for (out, &(bx0, bx1)) in row.iter_mut().zip(&x_bounds) {
                            for xx in bx0..bx1 {
                                let p = strip.pixels[base + xx as usize];
                                out[0] += p[0];
                                out[1] += p[1];
                                out[2] += p[2];
                            }
                        }
                    }
                    for (out, &(bx0, bx1)) in row.iter_mut().zip(&x_bounds) {
                        let n = ((bx1 - bx0) * rows) as f32;
                        out[0] /= n;
                        out[1] /= n;
                        out[2] /= n;
                    }
                }
                out_y0 = out_y1;
            }
            crate::rendered::Rendered {
                width: w,
                height: h,
                pixels,
            }
        }
    } else {
        crate::develop::quality::render(
            image,
            &checked,
            0,
            Some([rx0, ry0, crop_w, crop_h]),
            cancel,
        )?
    };
    let exact_rect = [
        rx0 as f32 / full_g.width as f32,
        ry0 as f32 / full_g.height as f32,
        rx1 as f32 / full_g.width as f32,
        ry1 as f32 / full_g.height as f32,
    ];
    Ok((
        rendered,
        Some(SelectionCrop {
            rect: exact_rect,
            full_width: full_g.width,
            full_height: full_g.height,
        }),
    ))
}

/// Bilinearly samples an 8-bit coverage image at continuous pixel coordinates
/// `(fx, fy)` where integer coordinates sit at pixel centres.
fn sample_coverage_bilinear(w: u32, h: u32, data: &[u8], fx: f64, fy: f64) -> u8 {
    let max_x = (w - 1) as f64;
    let max_y = (h - 1) as f64;
    let x = fx.clamp(0.0, max_x);
    let y = fy.clamp(0.0, max_y);
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let x1 = (x0 + 1).min(w as usize - 1);
    let y1 = (y0 + 1).min(h as usize - 1);
    let tx = x - x0 as f64;
    let ty = y - y0 as f64;
    let row0 = y0 * w as usize;
    let row1 = y1 * w as usize;
    let top = f64::from(data[row0 + x0]) * (1.0 - tx) + f64::from(data[row0 + x1]) * tx;
    let bot = f64::from(data[row1 + x0]) * (1.0 - tx) + f64::from(data[row1 + x1]) * tx;
    let val = top * (1.0 - ty) + bot * ty;
    val.round().clamp(0.0, 255.0) as u8
}

/// Stamps a cropped coverage raster (`crop_w` × `crop_h`) from [`SelectionCrop`]
/// into a full-frame coverage raster sized to preserve the crop's detail up to
/// `max_side` (and never larger than the photo itself). Pixels outside the crop
/// are zero.
pub fn paste_cropped_coverage(
    crop_w: u32,
    crop_h: u32,
    crop_data: &[u8],
    crop: SelectionCrop,
    max_side: u32,
) -> (u32, u32, Vec<u8>) {
    let [x0, y0, x1, y1] = crop.rect;
    let span_x = f64::from(x1 - x0).max(1e-6);
    let span_y = f64::from(y1 - y0).max(1e-6);
    let needed_long = (f64::from(crop_w) / span_x)
        .max(f64::from(crop_h) / span_y)
        .round() as u32;
    let photo_long = crop.full_width.max(crop.full_height).max(1);
    let max_long = max_side.min(photo_long).max(1);
    let out_long = needed_long.clamp(SELECTION_INPUT_EDGE.min(max_long), max_long);
    let scale = f64::from(out_long) / f64::from(photo_long);
    let out_w = ((f64::from(crop.full_width) * scale).round() as u32).clamp(1, max_long);
    let out_h = ((f64::from(crop.full_height) * scale).round() as u32).clamp(1, max_long);
    let mut out = vec![0u8; out_w as usize * out_h as usize];
    if crop_w == 0 || crop_h == 0 || crop_data.len() < crop_w as usize * crop_h as usize {
        return (out_w, out_h, out);
    }
    let ox_start = ((f64::from(x0) * f64::from(out_w) - 0.5).ceil().max(0.0) as u32).min(out_w);
    let ox_end = ((f64::from(x1) * f64::from(out_w) - 0.5).floor() as i64 + 1)
        .clamp(0, i64::from(out_w)) as u32;
    let oy_start = ((f64::from(y0) * f64::from(out_h) - 0.5).ceil().max(0.0) as u32).min(out_h);
    let oy_end = ((f64::from(y1) * f64::from(out_h) - 0.5).floor() as i64 + 1)
        .clamp(0, i64::from(out_h)) as u32;
    for oy in oy_start..oy_end {
        let v = (f64::from(oy) + 0.5) / f64::from(out_h);
        let fy = (v - f64::from(y0)) / span_y * f64::from(crop_h) - 0.5;
        let row = oy as usize * out_w as usize;
        for ox in ox_start..ox_end {
            let u = (f64::from(ox) + 0.5) / f64::from(out_w);
            let fx = (u - f64::from(x0)) / span_x * f64::from(crop_w) - 0.5;
            out[row + ox as usize] = sample_coverage_bilinear(crop_w, crop_h, crop_data, fx, fy);
        }
    }
    (out_w, out_h, out)
}

/// Bilinearly resamples an 8-bit coverage raster from `src_w` × `src_h` to
/// `dst_w` × `dst_h` at pixel centres.
pub fn resample_coverage(src_w: u32, src_h: u32, src: &[u8], dst_w: u32, dst_h: u32) -> Vec<u8> {
    if src_w == dst_w && src_h == dst_h {
        return src.to_vec();
    }
    let mut out = vec![0u8; dst_w as usize * dst_h as usize];
    if src_w == 0 || src_h == 0 || src.len() < src_w as usize * src_h as usize {
        return out;
    }
    let sx = f64::from(src_w) / f64::from(dst_w.max(1));
    let sy = f64::from(src_h) / f64::from(dst_h.max(1));
    for dy in 0..dst_h {
        let fy = (f64::from(dy) + 0.5) * sy - 0.5;
        let row = dy as usize * dst_w as usize;
        for dx in 0..dst_w {
            let fx = (f64::from(dx) + 0.5) * sx - 0.5;
            out[row + dx as usize] = sample_coverage_bilinear(src_w, src_h, src, fx, fy);
        }
    }
    out
}

#[cfg(test)]
mod tests;
