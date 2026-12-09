//! AI Film Dust Removal healing in the engine: resolves a photo's persisted
//! sparse [`DustMap`] from the
//! content-addressed bitmap store, applies the Sensitivity threshold and local
//! grain contrast filter, skips any component containing a user-excluded point,
//! and heals active regions on the highlight-recovered image with the shared
//! membrane/donor healer (`infrared::repair`).
//!
//! This module depends on no inference crate or model pack: saved edits render
//! everywhere without the model installed.
use super::infrared::{mask, repair};
use crate::camera_data::CameraImage;
use crate::model::film_dust::FilmDust;
use crate::model::image_frame::ImageFrame;
use anyhow::Result;
use rawmakase_cancel::Cancel;
use rawmakase_model::storage::dust_maps::DustMap;
use rawmakase_model::storage::mask_assets;
use std::collections::HashMap;
use std::sync::Arc;

/// Steps of cross-shaped dilation applied around active detections before healing,
/// matching Infrared Dust Removal and the validated `film-dust heal` path.
const DILATION: u32 = 2;

/// How AI Film Dust Removal renders, for preview cache identity.
pub fn rendered() -> &'static str {
    "rawmakase-film-dust 1"
}

/// Cache key identifying one AI film dust healing result on a decoded photo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApplyKey {
    pub asset_id: String,
    pub sensitivity_bits: u32,
    pub excluded_bits: Vec<[u32; 2]>,
}

impl ApplyKey {
    fn from_setting(dust: &FilmDust) -> Option<Self> {
        if !dust.enabled {
            return None;
        }
        let asset = dust.asset.as_ref()?;
        Some(Self {
            asset_id: asset.id.clone(),
            sensitivity_bits: dust.sensitivity.to_bits(),
            excluded_bits: dust
                .excluded
                .iter()
                .map(|p| [p[0].to_bits(), p[1].to_bits()])
                .collect(),
        })
    }
}

/// Why nothing was healed even though AI Film Dust Removal is on with an asset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Refusal {
    /// The persisted dust map was computed on a different frame size.
    SizeMismatch,
    /// Active detections cover more than 2% of the frame, which healing would smear.
    TooMuch(f32),
}

/// One detected dust region in image space, for the Remove drawer overlay and
/// click-to-exclude hit testing.
#[derive(Clone, Debug, PartialEq)]
pub struct Region {
    /// Centre in normalised upright image space (`0..=1`).
    pub centre: [f32; 2],
    /// Radius in long-edge units.
    pub radius: f32,
    /// True when the user excluded this region from healing.
    pub excluded: bool,
    /// Image-space exclusion points in `FilmDust::excluded` that matched this
    /// region (used to re-include elongated regions accurately on click).
    pub excluded_points: Vec<[f32; 2]>,
}

/// Summary of what AI Film Dust Removal found and healed on one photo.
#[derive(Debug, Default)]
pub struct Found {
    /// All kept regions at the current Sensitivity (active and excluded).
    pub regions: Vec<Region>,
    /// Number of active (non-excluded) regions healed.
    pub healed_regions: usize,
    /// Number of regions excluded by the user.
    pub excluded_regions: usize,
    /// Healed pixels.
    pub pixels: usize,
    pub from_donor: usize,
    pub diffused: usize,
    /// Why nothing was healed, when refused.
    pub refused: Option<Refusal>,
    pub seconds: f32,
}

struct Cleaned {
    key: ApplyKey,
    ir_key: Option<u32>,
    /// Healed image, or `None` when nothing changed (no active regions or refused).
    image: Option<Arc<CameraImage>>,
    found: Arc<Found>,
}

/// Cache key when `dust` applies to `image` (enabled, has a persisted asset, and
/// `image` is full-resolution matching the asset's size); else `None`.
pub fn applies(image: &CameraImage, dust: &FilmDust) -> Option<ApplyKey> {
    if image.fast {
        return None;
    }
    let asset = dust.asset.as_ref()?;
    if !dust.enabled {
        return None;
    }
    // Still return a key on size mismatch so `cleaned` can record `Refusal::SizeMismatch`
    // cleanly when invoked; reduced drafts (`image.fast`) skip healing.
    let _ = asset;
    ApplyKey::from_setting(dust)
}

/// `source` with AI-detected dust healed according to `dust`, cached on `recovered`'s
/// slot: returns `source` unchanged when off, when there is no asset, when no active
/// regions remain, or when refused. Missing or corrupt assets return an error so the
/// edit is protected rather than rendered silently without healing.
pub(crate) fn cleaned(
    recovered: &Arc<CameraImage>,
    source: &Arc<CameraImage>,
    dust: &FilmDust,
    ir_key: Option<u32>,
    cancel: Cancel<'_>,
) -> Result<Arc<CameraImage>> {
    let Some(key) = applies(source, dust) else {
        return Ok(source.clone());
    };
    let mut slot = recovered.infrared.film_dust_derived();
    if let Some(cached) = slot
        .as_ref()
        .and_then(|s| s.downcast_ref::<Cleaned>())
        .filter(|c| c.key == key && c.ir_key == ir_key)
    {
        return Ok(cached.image.clone().unwrap_or_else(|| source.clone()));
    }
    let map = mask_assets::resolve_dust_map(&key.asset_id)?;
    let made = heal(source, &map, dust, key, ir_key, cancel)?;
    let image = made.image.clone().unwrap_or_else(|| source.clone());
    *slot = Some(Arc::new(made));
    Ok(image)
}

/// What [`cleaned`] found on `image` for `dust` (over `ir_key`), once a render
/// or background heal has produced it; `None` before or while running.
pub fn found(image: &CameraImage, dust: &FilmDust, ir_key: Option<u32>) -> Option<Arc<Found>> {
    let key = applies(image, dust)?;
    let recovered = image.recovered.get()?.clone();
    let cached = recovered
        .infrared
        .try_film_dust_derived()?
        .downcast::<Cleaned>()
        .ok()?;
    (cached.key == key && cached.ir_key == ir_key).then(|| cached.found.clone())
}

/// Non-blocking check for the UI thread (mirrors `infrared::source_now`).
pub enum Source {
    AsIs,
    Ready(Arc<CameraImage>),
    Pending,
}

/// Non-blocking lookup of the AI-healed image for `image` (over `after_ir` /
/// `ir_key`). Returns `Source::Ready(after_ir)` when `dust` produced no active
/// edits, preserving any Infrared Dust Removal already applied to `after_ir`.
pub fn source_now(
    image: &CameraImage,
    after_ir: &Arc<CameraImage>,
    dust: &FilmDust,
    ir_key: Option<u32>,
) -> Source {
    let Some(key) = applies(image, dust) else {
        return Source::AsIs;
    };
    let Some(recovered) = image.recovered.get() else {
        return Source::Pending;
    };
    let cached = recovered
        .infrared
        .try_film_dust_derived()
        .and_then(|s| s.downcast::<Cleaned>().ok());
    match cached {
        Some(c) if c.key == key && c.ir_key == ir_key => {
            Source::Ready(c.image.clone().unwrap_or_else(|| after_ir.clone()))
        }
        _ => Source::Pending,
    }
}

fn heal(
    recovered: &Arc<CameraImage>,
    map: &DustMap,
    dust: &FilmDust,
    key: ApplyKey,
    ir_key: Option<u32>,
    cancel: Cancel<'_>,
) -> Result<Cleaned> {
    let started = std::time::Instant::now();
    if (map.width, map.height) != (recovered.width, recovered.height) {
        return Ok(Cleaned {
            key,
            ir_key,
            image: None,
            found: Arc::new(Found {
                refused: Some(Refusal::SizeMismatch),
                seconds: started.elapsed().as_secs_f32(),
                ..Found::default()
            }),
        });
    }
    let (w, h) = (recovered.width as usize, recovered.height as usize);
    let (threshold, min_contrast) = dust.operating_point();
    let min_contrast_f32 = min_contrast as f32;

    // Sparse 8-connected components matching `operating.py` / `rawmakase-dust`.
    let over: Vec<(usize, f32)> = map
        .candidates
        .iter()
        .filter(|c| c.confidence >= threshold)
        .map(|c| (c.index as usize, c.contrast))
        .collect();
    let pos_of: HashMap<usize, usize> = over
        .iter()
        .enumerate()
        .map(|(k, &(idx, _))| (idx, k))
        .collect();
    let mut seen = vec![false; over.len()];
    let mut stack = Vec::new();
    let mut members = Vec::new();
    let frame = ImageFrame::new(recovered);
    let long = frame.long_edge().max(1.);
    let excluded_px: Vec<[f32; 2]> = dust.excluded.iter().map(|p| frame.to_source(*p)).collect();

    let mut ui_regions = Vec::new();
    let mut active_pixels = Vec::new();
    let mut healed_regions = 0usize;
    let mut excluded_regions = 0usize;

    for start in 0..over.len() {
        if seen[start] {
            continue;
        }
        cancel.check("Render superseded")?;
        seen[start] = true;
        stack.push(start);
        members.clear();
        let mut max_contrast = f32::NEG_INFINITY;
        let mut bounds = [usize::MAX, usize::MAX, 0, 0];
        while let Some(k) = stack.pop() {
            let (idx, contrast) = over[k];
            members.push(idx);
            max_contrast = max_contrast.max(contrast);
            let (x, y) = (idx % w, idx / w);
            bounds = [
                bounds[0].min(x),
                bounds[1].min(y),
                bounds[2].max(x + 1),
                bounds[3].max(y + 1),
            ];
            for dy in -1isize..=1 {
                for dx in -1isize..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let (nx, ny) = (x as isize + dx, y as isize + dy);
                    if nx < 0 || ny < 0 || nx >= w as isize || ny >= h as isize {
                        continue;
                    }
                    let nidx = ny as usize * w + nx as usize;
                    if let Some(&nk) = pos_of.get(&nidx)
                        && !seen[nk]
                    {
                        seen[nk] = true;
                        stack.push(nk);
                    }
                }
            }
        }
        if max_contrast < min_contrast_f32 {
            continue;
        }
        let [x0, y0, x1, y1] = bounds;
        let cx = (x0 + x1) as f32 / 2. - 0.5;
        let cy = (y0 + y1) as f32 / 2. - 0.5;
        let centre = frame.to_image(cx, cy);
        let radius_px = ((x1 - x0).max(y1 - y0) as f32 / 2.).max(3.);
        let radius = (x1 - x0).max(y1 - y0) as f32 / 2. / long;
        let excluded_points: Vec<[f32; 2]> = dust
            .excluded
            .iter()
            .zip(&excluded_px)
            .filter_map(|(&img_pt, &[ex, ey])| {
                let hit_circle = (ex - cx).hypot(ey - cy) <= radius_px + 2.;
                let hit_member = hit_circle
                    || members.iter().any(|&idx| {
                        let (px, py) = ((idx % w) as f32, (idx / w) as f32);
                        (ex - px).abs() <= 2. && (ey - py).abs() <= 2.
                    });
                hit_member.then_some(img_pt)
            })
            .collect();
        let is_excluded = !excluded_points.is_empty();
        ui_regions.push(Region {
            centre,
            radius,
            excluded: is_excluded,
            excluded_points,
        });
        if is_excluded {
            excluded_regions += 1;
        } else {
            healed_regions += 1;
            active_pixels.extend_from_slice(&members);
        }
    }

    if active_pixels.is_empty() {
        return Ok(Cleaned {
            key,
            ir_key,
            image: None,
            found: Arc::new(Found {
                regions: ui_regions,
                healed_regions: 0,
                excluded_regions,
                seconds: started.elapsed().as_secs_f32(),
                ..Found::default()
            }),
        });
    }

    let mut active_mask = vec![false; w * h];
    for idx in active_pixels {
        active_mask[idx] = true;
    }
    for _ in 0..DILATION {
        active_mask = mask::dilate_once(&active_mask, w, h);
    }
    cancel.check("Render superseded")?;
    let covered = active_mask.iter().filter(|m| **m).count();
    if covered as f32 > mask::MAX_MASK * (w * h) as f32 {
        let percent = 100. * covered as f32 / (w * h).max(1) as f32;
        return Ok(Cleaned {
            key,
            ir_key,
            image: None,
            found: Arc::new(Found {
                regions: ui_regions,
                healed_regions: 0,
                excluded_regions,
                refused: Some(Refusal::TooMuch(percent)),
                seconds: started.elapsed().as_secs_f32(),
                ..Found::default()
            }),
        });
    }

    let repair_regions = mask::components(&active_mask, w, h);
    let film = vec![true; w * h];
    let space = match recovered.metadata.is_rendered() {
        true => repair::Space::Rendered,
        false => repair::Space::Own,
    };
    let mut pixels = recovered.pixels.to_vec();
    let counts = repair::heal(
        &mut pixels,
        w,
        &active_mask,
        &film,
        &repair_regions,
        space,
        cancel,
    )?;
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
    let healed_px = repair_regions.iter().map(|r| r.pixels.len()).sum::<usize>() - counts.unhealed;
    Ok(Cleaned {
        key,
        ir_key,
        image: Some(Arc::new(image)),
        found: Arc::new(Found {
            regions: ui_regions,
            healed_regions,
            excluded_regions,
            pixels: healed_px,
            from_donor: counts.donor,
            diffused: counts.diffused,
            refused: None,
            seconds: started.elapsed().as_secs_f32(),
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera_data::{Metadata, Source as ImageSource};
    use crate::model::film_dust::FilmDustAsset;
    use rawmakase_model::storage::dust_maps::{self, DustCandidate};

    fn synthetic_image(w: u32, h: u32) -> Arc<CameraImage> {
        let mut pixels = vec![[0.5f32; 3]; (w * h) as usize];
        // Put a dark speck at (40, 30).
        for y in 28..32 {
            for x in 38..42 {
                pixels[(y * w + x) as usize] = [0.05; 3];
            }
        }
        let img = CameraImage {
            width: w,
            height: h,
            recovered: Default::default(),
            pixels: pixels.into(),
            metadata: Metadata {
                width: w,
                height: h,
                source: ImageSource::Raw,
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        };
        let arc = Arc::new(img);
        let _ = arc.recovered.set(arc.clone());
        arc
    }

    #[test]
    fn heals_speck_and_honours_exclusion_and_sensitivity() {
        let (w, h) = (96u32, 80u32);
        let img = synthetic_image(w, h);
        let mut candidates = Vec::new();
        for y in 28..32 {
            for x in 38..42 {
                candidates.push(DustCandidate {
                    index: y * w + x,
                    confidence: 0.9,
                    contrast: 8.0,
                });
            }
        }
        // Low-contrast speck at (10, 10): dropped at sensitivity 50 (min_contrast 4.0), kept at 100 (1.5).
        candidates.push(DustCandidate {
            index: 10 * w + 10,
            confidence: 0.6,
            contrast: 2.0,
        });
        candidates.sort_by_key(|c| c.index);
        let bmp = dust_maps::encode(&DustMap {
            width: w,
            height: h,
            candidates,
        })
        .unwrap();
        let id = mask_assets::register(bmp).unwrap();
        let asset = FilmDustAsset {
            id,
            width: w,
            height: h,
            manifest_sha256: "deadbeef".into(),
            within_contract: true,
            unknown: Default::default(),
        };

        let dust = FilmDust {
            enabled: true,
            sensitivity: 50.,
            asset: Some(asset),
            excluded: vec![],
            ..Default::default()
        };
        let healed = cleaned(&img, &img, &dust, None, Cancel::NEVER).unwrap();
        assert!((healed.pixels[(30 * w + 40) as usize][0] - 0.5).abs() < 0.1);
        let f = found(&img, &dust, None).unwrap();
        assert_eq!(f.healed_regions, 1);
        assert_eq!(f.excluded_regions, 0);
        // A different `ir_key` misses the cache instead of returning stale pixels.
        assert!(found(&img, &dust, Some(50u32)).is_none());
        assert!(matches!(
            source_now(&img, &img, &dust, Some(50u32)),
            Source::Pending
        ));

        // Exclude the healed region by its centre: pixels stay untouched.
        let excluded = FilmDust {
            excluded: vec![f.regions[0].centre],
            ..dust.clone()
        };
        let untouched = cleaned(&img, &img, &excluded, None, Cancel::NEVER).unwrap();
        assert_eq!(untouched.pixels[(30 * w + 40) as usize][0], 0.05);
        let f2 = found(&img, &excluded, None).unwrap();
        assert_eq!(f2.healed_regions, 0);
        assert_eq!(f2.excluded_regions, 1);
        assert!(f2.regions[0].excluded);
        assert_eq!(f2.regions[0].excluded_points, vec![f.regions[0].centre]);

        // At sensitivity 100, the low-contrast speck (contrast 2.0 >= 1.5) is also kept.
        let high = FilmDust {
            sensitivity: 100.,
            ..dust
        };
        let _ = cleaned(&img, &img, &high, None, Cancel::NEVER).unwrap();
        let f3 = found(&img, &high, None).unwrap();
        assert_eq!(f3.healed_regions, 2);
    }

    #[test]
    fn missing_asset_returns_error() {
        let img = synthetic_image(64, 64);
        let dust = FilmDust {
            enabled: true,
            sensitivity: 50.,
            asset: Some(FilmDustAsset {
                id: format!("sha256:{}", "f".repeat(64)),
                width: 64,
                height: 64,
                manifest_sha256: "abc".into(),
                within_contract: true,
                unknown: Default::default(),
            }),
            ..Default::default()
        };
        assert!(cleaned(&img, &img, &dust, None, Cancel::NEVER).is_err());
    }
}
