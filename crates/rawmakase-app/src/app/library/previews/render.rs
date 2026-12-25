//! Rendering an edited preview: the recipe resolved for the photo, quickly from a reduced
//! copy, with a finished AI Denoise result when there is one.
use super::source::{EditSource, PreviewAi};
use crate::model::recipe::Recipe;
use rawmakase_cancel::Cancel;
use rawmakase_decode::ai::cache::AiCache;
use rawmakase_decode::ai::upscale_cache::UpscaleCache;
use std::path::Path;

/// A 640 px preview of `path` developed with `source`, as Develop's Fit draws it
/// (`develop::render_fitted`): from a reduced copy of the photo, several times
/// faster than rendering it whole and reducing the result.
pub fn render_edited(
    path: &Path,
    libraries: &crate::libraries::Libraries,
    source: &EditSource,
    cancel: Cancel<'_>,
) -> anyhow::Result<image::RgbImage> {
    let (image, recipe) = open_quickly(path, libraries, Some(source), cancel)?;
    let filters = source
        .resolved_filters()
        .cloned()
        .unwrap_or_else(|| std::sync::Arc::new(crate::develop::filters::ResolvedFilters::none()));
    let rendered = if source.sdr_rendition() == crate::model::hdr::SdrRenditionMode::CameraRaw
        && recipe.as_rendered().hdr.is_active()
    {
        let (rendered, _notices) = crate::develop::render_camera_raw_sdr_preview_with_filters(
            &image,
            &recipe.checked()?,
            None,
            640,
            &filters,
            cancel,
        )?;
        rendered
    } else {
        let (rendered, _notices) =
            crate::develop::render_fitted_with_filters(&image, &recipe, 640, filters, cancel)?;
        rendered
    };
    rgb(rendered)
}
/// [`develop_with_ai`] at the Library's preview size.
pub fn render_edited_with_ai(
    path: &Path,
    libraries: &crate::libraries::Libraries,
    file: &crate::storage::Identity,
    source: &EditSource,
    entry: &rawmakase_decode::ai::cache::AiEntry,
    cancel: Cancel<'_>,
) -> anyhow::Result<image::RgbImage> {
    develop_with_ai(
        path,
        libraries,
        file,
        source,
        entry,
        Within::Edge(640),
        cancel,
    )
}
/// [`develop_with_upscale`] at the Library's preview size. Returns `Ok(None)`
/// if the cached AI Upscale entry is missing or unreadable so the caller can
/// fall back to a plain preview.
pub(crate) fn render_edited_with_upscale(
    path: &Path,
    libraries: &crate::libraries::Libraries,
    file: &crate::storage::Identity,
    source: &EditSource,
    cache: &UpscaleCache,
    key: &str,
    cancel: Cancel<'_>,
) -> anyhow::Result<Option<image::RgbImage>> {
    develop_with_upscale(
        path,
        libraries,
        file,
        source,
        cache,
        key,
        Within::Edge(640),
        cancel,
    )
}

/// How large a preview is made.
#[derive(Clone, Copy, Debug)]
pub enum Within {
    /// Its long edge at most this many pixels.
    Edge(u32),
    /// Fitted in a view this many pixels in size, as a Fit render is
    /// ([`crate::develop::quality::fit_edge`]): the photo's size once cropped
    /// decides which side of the view it fills.
    View([u32; 2]),
}
impl Within {
    /// The long edge a render of `image` with `recipe` is made within.
    fn edge(
        self,
        image: &crate::camera_data::CameraImage,
        recipe: &Recipe,
        ai: Option<&crate::develop::AiSource>,
    ) -> anyhow::Result<u32> {
        match self {
            Self::Edge(edge) => Ok(edge),
            Self::View(view) => {
                let (width, height) =
                    crate::develop::quality::rendered_size_with_ai(image, recipe, ai, 0)?;
                Ok(crate::develop::quality::fit_edge(width, height, view))
            }
        }
    }
}
/// What a render of `source` without an AI result shows.
pub(crate) fn plain_of(source: &EditSource) -> PreviewAi {
    if source.renders_ai() {
        PreviewAi::Plain
    } else {
        PreviewAi::Off
    }
}
/// A finished AI cache entry ready for a Library preview.
pub(crate) enum FinishedAi {
    Denoise(rawmakase_decode::ai::cache::AiEntry),
    Upscale { cache: UpscaleCache, key: String },
}
/// The file at `path` as it is now and the finished AI Denoise or AI Upscale
/// result for it in `ai` / `ai_upscale`, when `source` renders one and it exists.
pub(crate) fn finished_entry(
    path: &Path,
    source: &EditSource,
    ai: Option<&AiCache>,
    ai_upscale: Option<&UpscaleCache>,
) -> Option<(crate::storage::Identity, FinishedAi)> {
    if source.renders_ai_upscale() {
        let cache = ai_upscale?;
        let file = crate::storage::Identity::read(path).ok()?;
        let key = crate::ai_upscale::finished(cache, &file)?;
        return Some((
            file,
            FinishedAi::Upscale {
                cache: cache.clone(),
                key,
            },
        ));
    }
    if source.renders_ai_denoise() {
        let (file, key) = finished_ai(path, ai)?;
        return Some((file, FinishedAi::Denoise(ai?.load(&key)?)));
    }
    None
}
/// The tags a preview of `source` at `path` may be kept under, in the order it is
/// looked for: the plain render of an edit with AI Denoise or AI Upscale only
/// while no finished result is there to render from instead. An offline photo
/// shows whichever it has.
pub(crate) fn preview_tags(
    path: &Path,
    source: &EditSource,
    ai: Option<&AiCache>,
    ai_upscale: Option<&UpscaleCache>,
) -> Vec<String> {
    if !source.renders_ai() {
        return vec![source.preview_tag(PreviewAi::Off)];
    }
    let has_finished = if source.renders_ai_upscale() {
        finished_upscale(path, ai_upscale).is_some()
    } else {
        finished_ai(path, ai).is_some()
    };
    let mut tags = vec![source.preview_tag(PreviewAi::Finished)];
    if !has_finished {
        tags.push(source.preview_tag(PreviewAi::Plain));
    }
    tags
}
/// The file at `path` as it is now and the key of a finished AI Denoise result
/// for it in `cache`, if there is one.
fn finished_ai(path: &Path, ai: Option<&AiCache>) -> Option<(crate::storage::Identity, String)> {
    let ai = ai?;
    let file = crate::storage::Identity::read(path).ok()?;
    let key = crate::ai_denoise::finished(ai, &file)?;
    Some((file, key))
}
/// The file at `path` as it is now and the key of a finished AI Upscale result
/// for it in `cache`, if there is one.
fn finished_upscale(
    path: &Path,
    ai_upscale: Option<&UpscaleCache>,
) -> Option<(crate::storage::Identity, String)> {
    let cache = ai_upscale?;
    let file = crate::storage::Identity::read(path).ok()?;
    let key = crate::ai_upscale::finished(cache, &file)?;
    Some((file, key))
}
/// `path` developed with `source` for a preview, as large as `within` allows, and what it
/// shows of AI Denoise: an edit with it on renders from a finished result of the
/// installed model when `ai` has one for the file, decoding the photo at full size;
/// otherwise from the half-size decode, without it, as [`develop_quickly`] does.
pub fn develop_for_preview(
    path: &Path,
    libraries: &crate::libraries::Libraries,
    source: &EditSource,
    within: Within,
    ai: Option<&AiCache>,
    cancel: Cancel<'_>,
) -> anyhow::Result<(image::RgbImage, PreviewAi)> {
    develop_for_preview_with_ai(path, libraries, source, within, ai, None, cancel)
}
/// Like [`develop_for_preview`], checking both the AI Denoise cache and the AI
/// Upscale cache when `source` renders either feature.
pub(crate) fn develop_for_preview_with_ai(
    path: &Path,
    libraries: &crate::libraries::Libraries,
    source: &EditSource,
    within: Within,
    ai: Option<&AiCache>,
    ai_upscale: Option<&UpscaleCache>,
    cancel: Cancel<'_>,
) -> anyhow::Result<(image::RgbImage, PreviewAi)> {
    if let Some((file, finished)) = finished_entry(path, source, ai, ai_upscale) {
        let image = match finished {
            FinishedAi::Denoise(entry) => Some(develop_with_ai(
                path, libraries, &file, source, &entry, within, cancel,
            )?),
            FinishedAi::Upscale { cache, key } => {
                develop_with_upscale(path, libraries, &file, source, &cache, &key, within, cancel)?
            }
        };
        if let Some(image) = image {
            return Ok((image, PreviewAi::Finished));
        }
    }
    Ok((
        develop_quickly(path, libraries, Some(source), within, cancel)?,
        plain_of(source),
    ))
}
/// The RAW at `path`, the version `file` names, decoded at full size and rendered
/// with `source` and AI Denoise's finished result `entry`, as large as `within` allows. A
/// file changed meanwhile fails: the result is of the version it was made for.
fn develop_with_ai(
    path: &Path,
    libraries: &crate::libraries::Libraries,
    file: &crate::storage::Identity,
    source: &EditSource,
    entry: &rawmakase_decode::ai::cache::AiEntry,
    within: Within,
    cancel: Cancel<'_>,
) -> anyhow::Result<image::RgbImage> {
    use rawmakase_decode::ai::denoise::{ModelOutput, assemble};
    let raw = crate::photo::open(path, &libraries.lenses)?;
    let recipe = EditSource::recipe(Some(source), &raw.metadata, path, libraries, cancel)?;
    let plain = raw.develop(crate::camera_data::Decode::Full(Default::default()), cancel)?;
    let denoised = assemble(
        &ModelOutput {
            layout: entry.layout,
            rgb: &entry.rgb,
            done: None,
            clipped: &entry.clipped,
        },
        &plain,
        cancel,
    )?;
    let ai = crate::develop::AiSource::recover(denoised, cancel)?;
    let mut renderer = crate::develop::PreviewRenderer::default();
    let edge = within.edge(&plain, &recipe, Some(&ai))?;
    renderer.set_ai(Some(ai));
    renderer.set_sdr_rendition(source.sdr_rendition());
    if let Some(filters) = source.resolved_filters() {
        renderer.set_filters(filters.clone());
    }
    let rendered = renderer.render(&plain, &recipe, edge, None, cancel)?;
    anyhow::ensure!(
        crate::storage::Identity::read(path)? == *file,
        "The photo's file changed while its preview was made"
    );
    rgb(rendered)
}
/// The photo at `path` (RAW or rendered), the version `file` names, decoded at
/// full size and rendered with `source` and its finished 2× AI Upscale result
/// stored under `key` in `cache`, as large as `within` allows.
#[allow(clippy::too_many_arguments)]
fn develop_with_upscale(
    path: &Path,
    libraries: &crate::libraries::Libraries,
    file: &crate::storage::Identity,
    source: &EditSource,
    cache: &UpscaleCache,
    key: &str,
    within: Within,
    cancel: Cancel<'_>,
) -> anyhow::Result<Option<image::RgbImage>> {
    let opened = crate::photo::open_source(path, &libraries.lenses, cancel)?;
    let recipe = EditSource::recipe(Some(source), opened.metadata(), path, libraries, cancel)?;
    let plain = match opened {
        crate::photo::Opened::Raw(raw) => {
            raw.develop(crate::camera_data::Decode::Full(Default::default()), cancel)?
        }
        crate::photo::Opened::Rendered(image) => image,
    };
    let Some(pixels) = cache.load_for(key, &plain) else {
        return Ok(None);
    };
    let upscaled = rawmakase_decode::ai::upscale::assemble(&plain, pixels)?;
    let ai = crate::develop::AiSource::upscale(upscaled);
    let edge = within.edge(&plain, &recipe, Some(&ai))?;
    let mut renderer = crate::develop::PreviewRenderer::default();
    renderer.set_ai(Some(ai));
    renderer.set_sdr_rendition(source.sdr_rendition());
    if let Some(filters) = source.resolved_filters() {
        renderer.set_filters(filters.clone());
    }
    let rendered = renderer.render(&plain, &recipe, edge, None, cancel)?;
    anyhow::ensure!(
        crate::storage::Identity::read(path)? == *file,
        "The photo's file changed while its preview was made"
    );
    Ok(Some(rgb(rendered)?))
}
/// `path` developed with `edit` (see [`EditSource::recipe`]), as large as `within` allows:
/// a RAW from the fast half-size decode, a JPEG, PNG or TIFF from the file.
pub(crate) fn develop_quickly(
    path: &Path,
    libraries: &crate::libraries::Libraries,
    edit: Option<&EditSource>,
    within: Within,
    cancel: Cancel<'_>,
) -> anyhow::Result<image::RgbImage> {
    let (image, recipe) = open_quickly(path, libraries, edit, cancel)?;
    let filters = edit.and_then(EditSource::resolved_filters);
    let sdr_rendition = edit.map_or(
        crate::model::hdr::SdrRenditionMode::HdrOff,
        EditSource::sdr_rendition,
    );
    let edge = within.edge(&image, &recipe, None)?;
    finish_quickly_with_options(
        &image,
        &recipe,
        filters.map(|f| f.as_ref()),
        sdr_rendition,
        edge,
        cancel,
    )
}
/// `path` opened for a quick render, with the recipe `edit` gives it: a RAW from
/// the fast half-size decode, a JPEG, PNG or TIFF from the file. A RAW whose edit
/// heals AI-detected film dust is decoded at full size, the only size its dust map
/// fits (as `preview_build_worker::needs_full` decides for a built preview): the
/// half-size decode would render, and the Library keep, a preview with the dust.
pub fn open_quickly(
    path: &Path,
    libraries: &crate::libraries::Libraries,
    edit: Option<&EditSource>,
    cancel: Cancel<'_>,
) -> anyhow::Result<(crate::camera_data::CameraImage, Recipe)> {
    let opened = crate::photo::open_source(path, &libraries.lenses, cancel)?;
    let recipe = EditSource::recipe(edit, opened.metadata(), path, libraries, cancel)?;
    let image = match opened {
        crate::photo::Opened::Raw(raw) => raw.develop(quick_decode(&recipe), cancel)?,
        crate::photo::Opened::Rendered(image) => image,
    };
    anyhow::ensure!(!cancel.is_cancelled(), "Cancelled");
    Ok((image, recipe))
}
/// The decode a quick render of `recipe` takes a RAW at.
fn quick_decode(recipe: &Recipe) -> crate::camera_data::Decode {
    use crate::camera_data::Decode;
    if recipe.film_dust.enabled && recipe.film_dust.asset.is_some() {
        Decode::Full(Default::default())
    } else {
        Decode::Half
    }
}
pub fn rgb(out: crate::rendered::Rendered) -> anyhow::Result<image::RgbImage> {
    image::RgbImage::from_raw(out.width, out.height, out.rgb8())
        .ok_or_else(|| anyhow::anyhow!("Invalid preview size"))
}
/// `image` rendered with `recipe` within `edge` pixels, given up once `cancel`
/// is set: a render that gives way to Develop or a close stops in its stages,
/// not only between them.
pub fn finish_quickly(
    image: &crate::camera_data::CameraImage,
    recipe: &Recipe,
    edge: u32,
    cancel: Cancel<'_>,
) -> anyhow::Result<image::RgbImage> {
    finish_quickly_with_filters(image, recipe, None, edge, cancel)
}
/// Like [`finish_quickly`], applying resolved extension filters when present.
pub(crate) fn finish_quickly_with_filters(
    image: &crate::camera_data::CameraImage,
    recipe: &Recipe,
    filters: Option<&crate::develop::filters::ResolvedFilters>,
    edge: u32,
    cancel: Cancel<'_>,
) -> anyhow::Result<image::RgbImage> {
    finish_quickly_with_options(
        image,
        recipe,
        filters,
        crate::model::hdr::SdrRenditionMode::HdrOff,
        edge,
        cancel,
    )
}

/// Like [`finish_quickly_with_filters`], honoring `sdr_rendition` for HDR edits.
fn finish_quickly_with_options(
    image: &crate::camera_data::CameraImage,
    recipe: &Recipe,
    filters: Option<&crate::develop::filters::ResolvedFilters>,
    sdr_rendition: crate::model::hdr::SdrRenditionMode,
    edge: u32,
    cancel: Cancel<'_>,
) -> anyhow::Result<image::RgbImage> {
    let empty = crate::develop::filters::ResolvedFilters::none();
    let filters = filters.unwrap_or(&empty);
    let checked = recipe.checked()?;
    let (rendered, _notices) = if sdr_rendition == crate::model::hdr::SdrRenditionMode::CameraRaw
        && recipe.as_rendered().hdr.is_active()
    {
        crate::develop::render_camera_raw_sdr_preview_with_filters(
            image, &checked, None, edge, filters, cancel,
        )?
    } else {
        crate::develop::render_with_filters(image, &checked, None, edge, None, filters, cancel)?
    };
    rgb(rendered)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera_data::Decode;
    use crate::model::film_dust::FilmDustAsset;

    /// A dust map fits the full-size photo only: the half-size decode never heals.
    #[test]
    fn an_edit_healing_film_dust_is_previewed_from_the_full_decode() {
        let mut recipe = Recipe::default();
        assert_eq!(quick_decode(&recipe), Decode::Half);
        recipe.film_dust.enabled = true;
        assert_eq!(quick_decode(&recipe), Decode::Half);
        recipe.film_dust.asset = Some(FilmDustAsset {
            id: format!("sha256:{}", "0".repeat(64)),
            width: 6000,
            height: 4000,
            manifest_sha256: "0".repeat(64),
            within_contract: false,
            unknown: Default::default(),
        });
        assert!(matches!(quick_decode(&recipe), Decode::Full(_)));
        recipe.film_dust.enabled = false;
        assert_eq!(quick_decode(&recipe), Decode::Half);
    }
}
