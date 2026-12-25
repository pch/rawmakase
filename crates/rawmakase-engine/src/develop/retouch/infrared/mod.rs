//! Infrared Dust Removal: a film scan's dust, hairs and scratches, found in its
//! infrared plane ([`crate::camera_data::InfraredPlane`]) and healed on the
//! highlight-recovered image, before noise reduction and the recipe's own spots and
//! red eye corrections, so those still apply over it. Every render, preview level and
//! export reads the healed image as its source ([`crate::develop::quality`]'s
//! `source_recovered`); nothing is done per pixel later.
//!
//! The healed image is derived and kept with the recovered image it was made from
//! ([`crate::camera_data::InfraredSlot`]): the analysis that doesn't depend on the
//! sensitivity once, and the mask and the healed image for the last sensitivity
//! asked, keyed by its threshold, which is also what the mask is made with. Another
//! decode has a slot of its own, so a replaced file starts again.
//!
//! The plane is taken to lie exactly on the colour image, sample for sample: on the
//! one scan measured it lies within about half a pixel (docs/retouching.md), which
//! the mask's two-step dilation covers. A plane of another size is never used.
pub(super) mod mask;
pub(super) mod repair;

use crate::camera_data::{CameraImage, InfraredPlane};
use crate::model::image_frame::ImageFrame;
use crate::model::infrared_dust::InfraredDust;
use anyhow::Result;
use rawmakase_cancel::Cancel;
use std::sync::Arc;

/// How Infrared Dust Removal renders, for the identity of previews made with it:
/// changed whenever the mask or the healing changes, so they are made again.
///
/// 1: a 31-sample separable median level, ratio threshold, one-step opening,
/// two-step dilation, no registration offset; regions healed from donors; nothing
/// healed when the film or the mask is refused ([`Refusal`]).
pub fn rendered() -> &'static str {
    "rawmakase-infrared-dust 1"
}

/// What the engine keeps of a plane, in its image's slot.
struct State {
    analysis: Arc<mask::Analysis>,
    cleaned: Option<Arc<Cleaned>>,
}

/// The image healed at one threshold, and what was found.
struct Cleaned {
    threshold: u32,
    /// The healed image; `None` when nothing was healed ([`Refusal`]), which renders
    /// the recovered image as it is. Never the recovered image itself: this is kept
    /// in that image's own slot, and holding it would keep the photo forever.
    image: Option<Arc<CameraImage>>,
    found: Arc<Found>,
}

/// Why nothing was healed although the photo has a plane and the removal is on: the
/// film's area found in the plane, or the defects found in it, don't look like a
/// scan's ([`mask`]'s rules, measured on one scan, would smear the picture).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Refusal {
    /// The plane shows too little film: not a quarter of it passes the infrared.
    NoFilm,
    /// What looks like film encloses dark areas as large as a holder's.
    Holder,
    /// The defects cover this percentage of the film, more than dust does: the
    /// picture's ghost, or a film that blocks infrared.
    TooMuch(f32),
}

/// The defects found at one sensitivity: where they are, for the overlay.
#[derive(Debug, Default)]
pub struct Found {
    /// Each region's centre in image space and its radius in long-edge units
    /// ([`crate::model::image_frame`]).
    pub regions: Vec<([f32; 2], f32)>,
    /// Pixels healed.
    pub pixels: usize,
    /// Regions healed from a donor patch, and by diffusion alone.
    pub from_donor: usize,
    pub diffused: usize,
    /// Why nothing was healed, when nothing was; `regions` is then empty.
    pub refused: Option<Refusal>,
    /// How long the plane's analysis took (0 when an earlier sensitivity's was
    /// reused), and the mask and the healing after it.
    pub analysis_seconds: f32,
    pub seconds: f32,
}

/// `recovered` with the defects its infrared plane shows healed, as `dust` asks:
/// `recovered` itself when it is off, the image has no plane, or the plane is
/// refused ([`Refusal`]). The result is kept with `recovered`, so asking again at the
/// same sensitivity costs nothing; another render asking meanwhile waits for it.
/// Stops with an error once `cancel` is set; the analysis, once made, is kept.
pub(crate) fn cleaned(
    recovered: &Arc<CameraImage>,
    dust: &InfraredDust,
    cancel: Cancel<'_>,
) -> Result<Arc<CameraImage>> {
    if !dust.enabled {
        return Ok(recovered.clone());
    }
    let Some(plane) = plane_of(recovered) else {
        return Ok(recovered.clone());
    };
    let threshold = dust.threshold();
    let key = threshold.to_bits();
    let mut slot = recovered.infrared.derived();
    let state = slot.clone().and_then(|s| s.downcast::<State>().ok());
    if let Some(cleaned) = state.as_ref().and_then(|s| s.cleaned.as_ref())
        && cleaned.threshold == key
    {
        return Ok(cleaned.image.clone().unwrap_or_else(|| recovered.clone()));
    }
    let started = std::time::Instant::now();
    let (analysis, analysed) = match &state {
        Some(state) => (state.analysis.clone(), 0.),
        None => {
            let analysis = Arc::new(mask::analyse(plane, cancel)?);
            // Kept at once: a render cancelled while healing needn't analyse again.
            *slot = Some(Arc::new(State {
                analysis: analysis.clone(),
                cleaned: None,
            }));
            (analysis, started.elapsed().as_secs_f32())
        }
    };
    let mut made = heal(recovered, plane, &analysis, threshold, cancel)?;
    if let Some(found) = Arc::get_mut(&mut made.found) {
        found.analysis_seconds = analysed;
    }
    let image = made.image.clone().unwrap_or_else(|| recovered.clone());
    *slot = Some(Arc::new(State {
        analysis,
        cleaned: Some(Arc::new(made)),
    }));
    Ok(image)
}

/// What [`cleaned`] found in `image` at `dust`'s sensitivity, once a render has made
/// it; `None` before, while it is being made, and for an image without a plane.
/// `image` is the decoded photo, whose recovered image the result is kept with.
pub fn found(image: &CameraImage, dust: &InfraredDust) -> Option<Arc<Found>> {
    let recovered = image.recovered.get()?.clone();
    let state = recovered.infrared.try_derived()?.downcast::<State>().ok()?;
    let cleaned = state.cleaned.as_ref()?;
    (cleaned.threshold == dust.threshold().to_bits()).then(|| cleaned.found.clone())
}

/// What a render of `dust` on `image` starts from, read without waiting: for work
/// on the interface's thread, which must never heal a full-size scan itself.
pub enum Source {
    /// The removal doesn't apply (off, or no plane): `image` as it is.
    AsIs,
    /// The image a render starts from, which a render has already made: healed, or
    /// the recovered image when the plane was refused.
    Ready(Arc<CameraImage>),
    /// Not made yet at this sensitivity, or being made now.
    Pending,
}

/// [`Source`] of a render of `dust` on `image`, the decoded photo, from what a
/// render keeps with its recovered image ([`cleaned`]); never waits on, or does, the
/// healing.
pub fn source_now(image: &CameraImage, dust: &InfraredDust) -> Source {
    if applies(image, dust).is_none() {
        return Source::AsIs;
    }
    let Some(recovered) = image.recovered.get() else {
        return Source::Pending;
    };
    let state = recovered
        .infrared
        .try_derived()
        .and_then(|s| s.downcast::<State>().ok());
    match state.as_ref().and_then(|s| s.cleaned.as_ref()) {
        Some(cleaned) if cleaned.threshold == dust.threshold().to_bits() => {
            Source::Ready(cleaned.image.clone().unwrap_or_else(|| recovered.clone()))
        }
        _ => Source::Pending,
    }
}

/// What a render of `dust` on `image` heals by, for keeping what was made from
/// the healed image: the threshold's bits while the removal is on and `image` has
/// a plane on its own grid, else `None`, which renders `image` as it is.
pub fn applies(image: &CameraImage, dust: &InfraredDust) -> Option<u32> {
    (dust.enabled && plane_of(image).is_some()).then(|| dust.threshold().to_bits())
}

/// The plane of `image`, when it lies on the image 1:1 or exact 2:1 (for a non-draft
/// 2× AI Upscale base image). A reduced copy has none, and any other size is refused.
fn plane_of(image: &CameraImage) -> Option<&InfraredPlane> {
    image.infrared.plane().map(|p| p.as_ref()).filter(|p| {
        (p.width(), p.height()) == (image.width, image.height)
            || (!image.fast
                && (p.width().saturating_mul(2), p.height().saturating_mul(2))
                    == (image.width, image.height))
    })
}

/// Nearest-neighbor 2×2 upsampling of a native 1× boolean mask onto a 2× image grid.
pub(super) fn upsample_mask_2x(mask: &[bool], width: usize, height: usize) -> Vec<bool> {
    let w2 = width * 2;
    let mut out = vec![false; w2 * height * 2];
    for y in 0..height {
        let src_row = &mask[y * width..(y + 1) * width];
        let dst0 = (2 * y) * w2;
        let dst1 = (2 * y + 1) * w2;
        for (x, &v) in src_row.iter().enumerate() {
            if v {
                out[dst0 + 2 * x] = true;
                out[dst0 + 2 * x + 1] = true;
                out[dst1 + 2 * x] = true;
                out[dst1 + 2 * x + 1] = true;
            }
        }
    }
    out
}

fn heal(
    recovered: &Arc<CameraImage>,
    plane: &InfraredPlane,
    analysis: &mask::Analysis,
    threshold: f32,
    cancel: Cancel<'_>,
) -> Result<Cleaned> {
    let started = std::time::Instant::now();
    let refused = |refusal, started: std::time::Instant| Cleaned {
        threshold: threshold.to_bits(),
        image: None,
        found: Arc::new(Found {
            refused: Some(refusal),
            seconds: started.elapsed().as_secs_f32(),
            ..Found::default()
        }),
    };
    let film = match &analysis.film {
        Ok(film) => film,
        Err(refusal) => return Ok(refused(*refusal, started)),
    };
    let (width, height) = (analysis.width, analysis.height);
    let mask = mask::mask(film, plane, width, height, threshold);
    cancel.check("Render superseded")?;
    let covered = mask.iter().filter(|m| **m).count();
    if covered as f32 > mask::MAX_MASK * film.area as f32 {
        let percent = 100. * covered as f32 / film.area.max(1) as f32;
        return Ok(refused(Refusal::TooMuch(percent), started));
    }
    let scale = if (recovered.width, recovered.height) == (plane.width(), plane.height()) {
        1
    } else {
        2
    };
    let (heal_w, heal_h) = (width * scale, height * scale);
    let (mask_owned, inside_owned);
    let (heal_mask, heal_inside): (&[bool], &[bool]) = if scale == 2 {
        mask_owned = upsample_mask_2x(&mask, width, height);
        inside_owned = upsample_mask_2x(&film.inside, width, height);
        (&mask_owned, &inside_owned)
    } else {
        (&mask, &film.inside)
    };
    let regions = mask::components(heal_mask, heal_w, heal_h);
    let space = match recovered.metadata.is_rendered() {
        true => repair::Space::Rendered,
        false => repair::Space::Own,
    };
    let mut pixels = recovered.pixels.to_vec();
    let counts = repair::heal(
        &mut pixels,
        heal_w,
        heal_mask,
        heal_inside,
        &regions,
        space,
        scale,
        cancel,
    )?;
    // Built from its parts, not cloned from `recovered`, whose pixels would be copied
    // only to be replaced. Shared, as a rendered file's are (`quality::with_recovered`):
    // a render of it, a range sample's on the interface's thread among them, takes it
    // as its own recovered image without copying it. Healed already, it keeps no
    // plane to heal from again.
    let mut pixels: crate::camera_data::Pixels = pixels.into();
    pixels.share();
    let image = CameraImage {
        width: recovered.width,
        height: recovered.height,
        recovered: Default::default(),
        pixels,
        metadata: recovered.metadata.clone(),
        fast: recovered.fast,
        scale_factor: recovered.scale_factor,
        scale_clipped: recovered.scale_clipped,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let frame = ImageFrame::new(recovered);
    let long = frame.long_edge().max(1.);
    let found = Found {
        regions: regions
            .iter()
            .map(|r| {
                let [x0, y0, x1, y1] = r.bounds;
                let centre =
                    frame.to_image((x0 + x1) as f32 / 2. - 0.5, (y0 + y1) as f32 / 2. - 0.5);
                let radius = (x1 - x0).max(y1 - y0) as f32 / 2. / long;
                (centre, radius)
            })
            .collect(),
        pixels: regions.iter().map(|r| r.pixels.len()).sum::<usize>() - counts.unhealed,
        from_donor: counts.donor,
        diffused: counts.diffused,
        refused: None,
        analysis_seconds: 0.,
        seconds: started.elapsed().as_secs_f32(),
    };
    Ok(Cleaned {
        threshold: threshold.to_bits(),
        image: Some(Arc::new(image)),
        found: Arc::new(found),
    })
}

#[cfg(test)]
mod tests;
