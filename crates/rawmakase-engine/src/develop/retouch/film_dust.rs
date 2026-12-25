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
/// Maximum share of the photo allowed to be covered by the dilated AI dust mask
/// before refusing to heal. Heavily dusted negatives can legitimately reach 4–6%
/// after 2-px dilation, while broken/inverted inputs fire across much wider areas.
const MAX_MASK: f32 = 0.10;

/// How AI Film Dust Removal renders, for preview cache identity.
///
/// 1: initial AI film dust healing with Infrared's 2% mask refusal cap.
/// 2: dedicated 10% AI dust mask refusal cap (`MAX_MASK`), so heavily dusted
/// negatives in `(2%, 10%]` heal instead of being refused.
pub fn rendered() -> &'static str {
    "rawmakase-film-dust 2"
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
    /// Active detections cover more than 10% of the frame, which healing would smear.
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

/// The cache key of what `dust` makes of `image`, when it is asked to heal it:
/// enabled, with a saved dust map, and `image` not a reduced draft
/// (`image.fast`); else `None`.
///
/// This says whether healing is attempted, not that the map fits: a map of
/// another frame size still has a key, so that [`cleaned`] records
/// [`Refusal::SizeMismatch`] for the Remove drawer to show. A caller that needs
/// the sizes to match compares them itself.
pub fn applies(image: &CameraImage, dust: &FilmDust) -> Option<ApplyKey> {
    if image.fast {
        return None;
    }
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
        // A cancelled caller is told so, as when the heal runs: callers promise
        // an error once `cancel` is set, whether or not the result was kept.
        cancel.check("Render superseded")?;
        return Ok(cached.image.clone().unwrap_or_else(|| source.clone()));
    }
    cancel.check("Render superseded")?;
    let map = mask_assets::resolve_dust_map(&key.asset_id)?;
    let made = heal(source, &map, dust, key, ir_key, cancel)?;
    cancel.check("Render superseded")?;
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
    match kept(recovered, after_ir, &key, ir_key) {
        Some(healed) => Source::Ready(healed),
        None => Source::Pending,
    }
}

/// What [`cleaned`] kept with `recovered` for `key` over `ir_key`, without waiting
/// for a heal that is running: the healed image, or `source` when nothing was
/// healed. `None` when it was never made, or was made for another setting.
pub(crate) fn kept(
    recovered: &CameraImage,
    source: &Arc<CameraImage>,
    key: &ApplyKey,
    ir_key: Option<u32>,
) -> Option<Arc<CameraImage>> {
    let cached = recovered
        .infrared
        .try_film_dust_derived()?
        .downcast::<Cleaned>()
        .ok()?;
    (cached.key == *key && cached.ir_key == ir_key)
        .then(|| cached.image.clone().unwrap_or_else(|| source.clone()))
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
    let scale = if (map.width, map.height) == (recovered.width, recovered.height) {
        1usize
    } else if !recovered.fast
        && (map.width.saturating_mul(2), map.height.saturating_mul(2))
            == (recovered.width, recovered.height)
    {
        2usize
    } else {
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
    };
    let (w, h) = (map.width as usize, map.height as usize);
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
    let frame = ImageFrame::new(recovered);
    let long = frame.long_edge().max(1.);

    // Every region kept at this Sensitivity, in the order of its first pixel, with
    // its pixels side by side in `members`.
    let mut kept: Vec<Component> = Vec::new();
    let mut members: Vec<usize> = Vec::new();
    // The kept region each entry of `over` belongs to, `NONE` for a dropped one.
    const NONE: u32 = u32::MAX;
    let mut region_of = vec![NONE; over.len()];
    let mut entries: Vec<usize> = Vec::new();

    for start in 0..over.len() {
        if seen[start] {
            continue;
        }
        cancel.check("Render superseded")?;
        seen[start] = true;
        stack.push(start);
        entries.clear();
        let from = members.len();
        let mut max_contrast = f32::NEG_INFINITY;
        let mut bounds = [usize::MAX, usize::MAX, 0, 0];
        while let Some(k) = stack.pop() {
            let (idx, contrast) = over[k];
            entries.push(k);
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
            members.truncate(from);
            continue;
        }
        for &k in &entries {
            region_of[k] = kept.len() as u32;
        }
        let [x0, y0, x1, y1] = bounds;
        let span = (x1 - x0).max(y1 - y0) as f32 / 2.;
        kept.push(Component {
            cx: (x0 + x1) as f32 / 2. - 0.5,
            cy: (y0 + y1) as f32 / 2. - 0.5,
            reach: span.max(3.) + 2.,
            radius: span * scale as f32 / long,
            members: from..members.len(),
        });
    }

    let excluded_px: Vec<[f32; 2]> = dust
        .excluded
        .iter()
        .map(|p| {
            let [sx, sy] = frame.to_source(*p);
            if scale == 2 {
                [(sx + 0.5) * 0.5 - 0.5, (sy + 0.5) * 0.5 - 0.5]
            } else {
                [sx, sy]
            }
        })
        .collect();
    let owners = exclusion_owners(
        &kept,
        &excluded_px,
        |idx| {
            pos_of
                .get(&idx)
                .map(|&k| region_of[k])
                .filter(|&region| region != NONE)
        },
        (w, h),
        cancel,
    )?;
    let mut points_of: Vec<Vec<[f32; 2]>> = vec![Vec::new(); kept.len()];
    for (point, owner) in dust.excluded.iter().zip(&owners) {
        if let Some(region) = owner {
            points_of[*region].push(*point);
        }
    }

    let mut ui_regions = Vec::with_capacity(kept.len());
    let mut active_pixels = Vec::new();
    let mut excluded_pixels = Vec::new();
    let mut healed_regions = 0usize;
    let mut excluded_regions = 0usize;
    for (component, excluded_points) in kept.iter().zip(points_of) {
        let is_excluded = !excluded_points.is_empty();
        ui_regions.push(Region {
            centre: if scale == 2 {
                frame.to_image(
                    (component.cx + 0.5) * 2. - 0.5,
                    (component.cy + 0.5) * 2. - 0.5,
                )
            } else {
                frame.to_image(component.cx, component.cy)
            },
            radius: component.radius,
            excluded: is_excluded,
            excluded_points,
        });
        let pixels = &members[component.members.clone()];
        if is_excluded {
            excluded_regions += 1;
            excluded_pixels.extend_from_slice(pixels);
        } else {
            healed_regions += 1;
            active_pixels.extend_from_slice(pixels);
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
    // Dilation reaches into an excluded region that lies within its steps of an
    // active one: the pixels the overlay shows as excluded stay as they are. They
    // are no clean film either: an excluded region is a defect the user keeps, or
    // a detail taken for one, and a patch holding it is never copied over dust.
    let mut film = vec![true; w * h];
    for idx in excluded_pixels {
        active_mask[idx] = false;
        film[idx] = false;
    }
    cancel.check("Render superseded")?;
    let covered = active_mask.iter().filter(|m| **m).count();
    if covered as f32 > MAX_MASK * (w * h) as f32 {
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

    let (heal_w, heal_h) = (w * scale, h * scale);
    let (active_owned, film_owned);
    let (heal_mask, heal_film): (&[bool], &[bool]) = if scale == 2 {
        active_owned = super::infrared::upsample_mask_2x(&active_mask, w, h);
        film_owned = super::infrared::upsample_mask_2x(&film, w, h);
        (&active_owned, &film_owned)
    } else {
        (&active_mask, &film)
    };
    let repair_regions = mask::components(heal_mask, heal_w, heal_h);
    let space = match recovered.metadata.is_rendered() {
        true => repair::Space::Rendered,
        false => repair::Space::Own,
    };
    let mut pixels = recovered.pixels.to_vec();
    let counts = repair::heal(
        &mut pixels,
        heal_w,
        heal_mask,
        heal_film,
        &repair_regions,
        space,
        scale,
        cancel,
    )?;
    let mut pixels: crate::camera_data::Pixels = pixels.into();
    pixels.share();
    let mut image = CameraImage {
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
    // Healed from recovered pixels, so it is its own recovered image (a twin
    // sharing its buffer): a render or a sample handed the healed image must not
    // rebuild a RAW's highlights a second time.
    image.recovered = std::sync::OnceLock::from(Arc::new(image.clone()));
    let healed_px = repair_regions.iter().map(|r| r.pixels.len()).sum::<usize>() - counts.unhealed;
    let found = Arc::new(Found {
        regions: ui_regions,
        healed_regions,
        excluded_regions,
        pixels: healed_px,
        from_donor: counts.donor,
        diffused: counts.diffused,
        refused: None,
        seconds: started.elapsed().as_secs_f32(),
    });
    // The healed image is what this setting makes of itself: asked to heal it
    // again ([`cleaned`] with it as the image and its own slot), it is returned
    // as it is, the same image, not healed a second time into another one.
    *image.infrared.film_dust_derived() = Some(Arc::new(Cleaned {
        key: key.clone(),
        ir_key,
        image: None,
        found: found.clone(),
    }));
    Ok(Cleaned {
        key,
        ir_key,
        image: Some(Arc::new(image)),
        found,
    })
}

/// One region kept at the current Sensitivity, in source pixels.
struct Component {
    /// The centre of its bounding box.
    cx: f32,
    cy: f32,
    /// How far from the centre an exclusion point still matches it: its ring's
    /// radius (at least 3 px) and 2 px more.
    reach: f32,
    /// Its ring's radius in long-edge units.
    radius: f32,
    /// Its pixels' place in the list of every kept region's pixels.
    members: std::ops::Range<usize>,
}

/// The side of a cell of the grid exclusion points are looked up in, in pixels.
const CELL: f32 = 64.;

/// The region each exclusion point (`points`, in source pixels) excludes, if any.
///
/// A point matches a region whose ring it lies in (within [`Component::reach`] of
/// its centre) or one with a pixel within 2 px of it on both axes, which keeps a
/// long hair matched where its bounding box's centre is off the hair. It excludes
/// one region only: of those it matches, the one whose centre is nearest, the
/// earlier region on a tie. A point saved from a ring's centre is at distance 0
/// from that ring, so it never takes a neighbour with it, and it follows the ring
/// when another Sensitivity moves the centre.
///
/// `region_at` names the kept region a pixel index belongs to. The work is
/// bounded by the regions and points, not their product: a region looks only at
/// the points in the grid cells its ring touches (or at every point, when that is
/// fewer), and a point probes the 25 pixels around it.
fn exclusion_owners(
    regions: &[Component],
    points: &[[f32; 2]],
    region_at: impl Fn(usize) -> Option<u32>,
    (w, h): (usize, usize),
    cancel: Cancel<'_>,
) -> Result<Vec<Option<usize>>> {
    let mut best: Vec<Option<(f32, usize)>> = vec![None; points.len()];
    if points.is_empty() || regions.is_empty() {
        return Ok(vec![None; points.len()]);
    }
    let consider = |best: &mut [Option<(f32, usize)>], point: usize, region: usize| {
        let (c, [ex, ey]) = (&regions[region], points[point]);
        let distance = (ex - c.cx).hypot(ey - c.cy);
        let nearer = best[point].is_none_or(|(d, r)| distance < d || (distance == d && region < r));
        if nearer {
            best[point] = Some((distance, region));
        }
    };
    let cell = |v: f32| (v / CELL).floor() as i64;
    let mut grid: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    for (i, [ex, ey]) in points.iter().enumerate() {
        if ex.is_finite() && ey.is_finite() {
            grid.entry((cell(*ex), cell(*ey))).or_default().push(i);
        }
    }
    for (region, c) in regions.iter().enumerate() {
        if region % 4096 == 0 {
            cancel.check("Render superseded")?;
        }
        let in_ring = |point: usize| {
            let [ex, ey] = points[point];
            (ex - c.cx).hypot(ey - c.cy) <= c.reach
        };
        let (x0, x1) = (cell(c.cx - c.reach), cell(c.cx + c.reach));
        let (y0, y1) = (cell(c.cy - c.reach), cell(c.cy + c.reach));
        let cells = ((x1 - x0 + 1) as u64).saturating_mul((y1 - y0 + 1) as u64);
        if cells > points.len() as u64 {
            for point in (0..points.len()).filter(|&p| in_ring(p)) {
                consider(&mut best, point, region);
            }
            continue;
        }
        for gy in y0..=y1 {
            for gx in x0..=x1 {
                for &point in grid.get(&(gx, gy)).into_iter().flatten() {
                    if in_ring(point) {
                        consider(&mut best, point, region);
                    }
                }
            }
        }
    }
    for (point, [ex, ey]) in points.iter().enumerate() {
        if !ex.is_finite() || !ey.is_finite() {
            continue;
        }
        // Whole pixels `p` with `|e - p| <= 2`, inside the frame.
        let span = |e: f32, n: usize| {
            let lo = (e - 2.).ceil().max(0.);
            let hi = (e + 2.).floor().min(n as f32 - 1.);
            (lo <= hi).then_some(lo as usize..=hi as usize)
        };
        let (Some(xs), Some(ys)) = (span(*ex, w), span(*ey, h)) else {
            continue;
        };
        for y in ys {
            for x in xs.clone() {
                if let Some(region) = region_at(y * w + x) {
                    consider(&mut best, point, region as usize);
                }
            }
        }
    }
    Ok(best.into_iter().map(|b| b.map(|(_, r)| r)).collect())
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

    /// A flat grey `w` × `h` photo with a dark pixel at each of `specks`, and the
    /// setting whose dust map marks exactly those pixels.
    fn specks(w: u32, h: u32, specks: &[[u32; 2]]) -> (Arc<CameraImage>, FilmDust) {
        let mut pixels = vec![[0.5f32; 3]; (w * h) as usize];
        let mut candidates = Vec::new();
        for [x, y] in specks {
            pixels[(y * w + x) as usize] = [0.05; 3];
            candidates.push(DustCandidate {
                index: y * w + x,
                confidence: 0.9,
                contrast: 8.0,
            });
        }
        candidates.sort_by_key(|c| c.index);
        let image = Arc::new(CameraImage {
            pixels: pixels.into(),
            recovered: Default::default(),
            infrared: Default::default(),
            ..(*synthetic_image(w, h)).clone()
        });
        let _ = image.recovered.set(image.clone());
        let bitmap = dust_maps::encode(&DustMap {
            width: w,
            height: h,
            candidates,
        })
        .unwrap();
        let dust = FilmDust {
            enabled: true,
            sensitivity: 50.,
            asset: Some(FilmDustAsset {
                id: mask_assets::register(bitmap).unwrap(),
                width: w,
                height: h,
                manifest_sha256: "deadbeef".into(),
                within_contract: true,
                unknown: Default::default(),
            }),
            ..Default::default()
        };
        (image, dust)
    }

    #[test]
    fn an_exclusion_point_excludes_only_the_ring_it_was_saved_from() {
        // Two one-pixel regions 4 px apart: each ring's centre lies within the
        // other's 5 px match radius.
        let (w, h) = (96u32, 80u32);
        let (img, dust) = specks(w, h, &[[20, 20], [24, 20]]);
        cleaned(&img, &img, &dust, None, Cancel::NEVER).unwrap();
        let all = found(&img, &dust, None).unwrap();
        assert_eq!((all.healed_regions, all.excluded_regions), (2, 0));

        let one = FilmDust {
            excluded: vec![all.regions[0].centre],
            ..dust.clone()
        };
        let healed = cleaned(&img, &img, &one, None, Cancel::NEVER).unwrap();
        let f = found(&img, &one, None).unwrap();
        assert_eq!((f.healed_regions, f.excluded_regions), (1, 1));
        assert!(f.regions[0].excluded && !f.regions[1].excluded);
        assert_eq!(f.regions[0].excluded_points, vec![all.regions[0].centre]);
        assert_eq!(healed.pixels[(20 * w + 20) as usize][0], 0.05);
        assert!(healed.pixels[(20 * w + 24) as usize][0] > 0.4);

        // A point off both centres, as another Sensitivity leaves it, goes to the
        // nearer ring; a tie goes to the earlier one.
        let frame = ImageFrame::new(&img);
        for (x, expected) in [(23., [false, true]), (22., [true, false])] {
            let moved = FilmDust {
                excluded: vec![frame.to_image(x, 20.)],
                ..dust.clone()
            };
            cleaned(&img, &img, &moved, None, Cancel::NEVER).unwrap();
            let f = found(&img, &moved, None).unwrap();
            assert_eq!(
                [f.regions[0].excluded, f.regions[1].excluded],
                expected,
                "a point at x = {x}"
            );
        }
    }

    #[test]
    fn dilation_does_not_reach_into_an_excluded_region() {
        // Two steps of dilation around the active pixel at x = 34 cover x = 32.
        let (w, h) = (96u32, 80u32);
        let (img, dust) = specks(w, h, &[[32, 20], [34, 20]]);
        cleaned(&img, &img, &dust, None, Cancel::NEVER).unwrap();
        let all = found(&img, &dust, None).unwrap();
        assert_eq!(all.regions.len(), 2);
        let one = FilmDust {
            excluded: vec![all.regions[0].centre],
            ..dust
        };
        let healed = cleaned(&img, &img, &one, None, Cancel::NEVER).unwrap();
        let f = found(&img, &one, None).unwrap();
        assert_eq!((f.healed_regions, f.excluded_regions), (1, 1));
        assert_eq!(healed.pixels[(20 * w + 32) as usize], [0.05; 3]);
        assert!(healed.pixels[(20 * w + 34) as usize][0] > 0.25);
    }

    /// An excluded region is kept as it is, and is no clean film to heal from:
    /// with one in every patch a donor could be, the dust is healed by diffusion.
    #[test]
    fn an_excluded_region_is_never_a_donor() {
        let (w, h) = (96u32, 80u32);
        // A blob large enough for a donor to be searched for, and a speck every
        // four pixels around it: every window the size of the blob's holds one.
        let blob: Vec<[u32; 2]> = (40..44)
            .flat_map(|x| (32..36).map(move |y| [x, y]))
            .collect();
        let near = |x: u32, y: u32| (36..48).contains(&x) && (28..40).contains(&y);
        let mut all = blob.clone();
        for y in (2..h - 2).step_by(4) {
            for x in (2..w - 2).step_by(4) {
                if !near(x, y) {
                    all.push([x, y]);
                }
            }
        }
        let (img, dust) = specks(w, h, &all);
        cleaned(&img, &img, &dust, None, Cancel::NEVER).unwrap();
        let unexcluded = found(&img, &dust, None).unwrap();
        let largest = (unexcluded.regions.iter().map(|r| r.radius)).fold(0., f32::max);
        let others: Vec<[f32; 2]> = (unexcluded.regions.iter())
            .filter(|r| r.radius < largest)
            .map(|r| r.centre)
            .collect();
        assert_eq!(others.len(), all.len() - blob.len());
        let one = FilmDust {
            excluded: others,
            ..dust
        };
        let healed = cleaned(&img, &img, &one, None, Cancel::NEVER).unwrap();
        let f = found(&img, &one, None).unwrap();
        assert_eq!(f.healed_regions, 1);
        assert_eq!(f.from_donor, 0);
        assert!(f.diffused > 0);
        assert!(healed.pixels[(33 * w + 41) as usize][0] > 0.25);
    }

    #[test]
    fn a_point_on_a_long_hair_excludes_it_away_from_its_centre() {
        // An L-shaped hair: its bounding box's centre is far from every pixel.
        let (w, h) = (128u32, 96u32);
        let mut hair: Vec<[u32; 2]> = (10..70).map(|x| [x, 10]).collect();
        hair.extend((11..70).map(|y| [10, y]));
        hair.push([100, 80]);
        let (img, dust) = specks(w, h, &hair);
        let frame = ImageFrame::new(&img);
        let on_hair = FilmDust {
            excluded: vec![frame.to_image(60., 11.)],
            ..dust
        };
        cleaned(&img, &img, &on_hair, None, Cancel::NEVER).unwrap();
        let f = found(&img, &on_hair, None).unwrap();
        assert_eq!(f.regions.len(), 2);
        assert!(f.regions[0].excluded && !f.regions[1].excluded);
    }

    /// AI Denoise's blend takes its pixels from the AI source, all of them at
    /// Amount 100: the source is healed as the plain image is, or the dust it
    /// kept comes back.
    #[test]
    fn the_ai_denoise_source_is_healed_with_the_photo() {
        use crate::develop::AiSource;
        use crate::model::recipe::Recipe;
        let (w, h) = (96u32, 80u32);
        let (img, dust) = specks(w, h, &[[40, 30]]);
        let ai = AiSource::recover(
            CameraImage {
                pixels: img.pixels.iter().map(|p| p.map(|v| v * 1.1)).collect(),
                recovered: Default::default(),
                infrared: Default::default(),
                ..(*img).clone()
            },
            Cancel::NEVER,
        )
        .unwrap();
        let speck = (30 * w + 40) as usize;
        assert!(
            ai.image().pixels[speck][0] < 0.1,
            "the source keeps the speck"
        );

        let mut r = Recipe {
            film_dust: dust,
            ..Default::default()
        };
        r.ai_denoise.enabled = true;
        // Until a render or a heal has made it, the interface's thread, which never
        // heals, is told to wait; with removal off there is nothing to wait for.
        assert!(ai.healed_now(&img, &r).is_none());
        let off = Recipe::default();
        assert!(ai.healed_now(&img, &off).unwrap() == ai);
        for amount in [1., 0.5] {
            r.ai_denoise.amount = amount;
            let out = crate::develop::quality::retouched(&img, &r, Some(&ai), Cancel::NEVER, None)
                .unwrap()
                .image;
            assert!(
                out.pixels[speck][0] > 0.4,
                "Amount {amount}: {:?}",
                out.pixels[speck]
            );
        }

        // The healed source is kept: asking again gives the same one, so what is
        // cached by it stays, and the source handed over is left as it was.
        let healed = ai.healed(&img, &r, Cancel::NEVER).unwrap();
        assert!(healed != ai && healed == ai.healed(&img, &r, Cancel::NEVER).unwrap());
        assert!(ai.healed_now(&img, &r).unwrap() == healed);
        // Healing the healed source is the healed source: a caller that resolved
        // it once and passes it on gets the same identity, not a third image.
        assert!(healed.healed(&img, &r, Cancel::NEVER).unwrap() == healed);
        assert!(ai.image().pixels[speck][0] < 0.1);
        r.film_dust.enabled = false;
        assert!(ai.healed(&img, &r, Cancel::NEVER).unwrap() == ai);
        let out = crate::develop::quality::retouched(&img, &r, Some(&ai), Cancel::NEVER, None)
            .unwrap()
            .image;
        assert!(out.pixels[speck][0] < 0.1, "removal off leaves the speck");
    }

    /// An exact 2:1 AI Upscale source is healed against the 1× dust map with
    /// coordinates mapped to 2× pixels.
    #[test]
    fn the_ai_upscale_source_is_healed_at_2x_resolution() {
        use crate::develop::AiSource;
        use crate::model::recipe::Recipe;
        let (w, h) = (96u32, 80u32);
        let (img, dust) = specks(w, h, &[[40, 30]]);
        let (w2, h2) = (w * 2, h * 2);
        let mut pixels_2x = vec![[0.0; 3]; (w2 * h2) as usize];
        for y in 0..h2 {
            for x in 0..w2 {
                pixels_2x[(y * w2 + x) as usize] = img.pixels[((y / 2) * w + (x / 2)) as usize];
            }
        }
        let mut upscaled = CameraImage {
            width: w2,
            height: h2,
            pixels: pixels_2x.into(),
            metadata: img.metadata.scaled_2x(),
            recovered: Default::default(),
            infrared: Default::default(),
            ..(*img).clone()
        };
        upscaled.pixels.share();
        let _ = upscaled.recovered.set(Arc::new(upscaled.clone()));
        let ai = AiSource::upscale(Arc::new(upscaled));
        let speck_2x = (60 * w2 + 80) as usize;
        assert!(ai.image().pixels[speck_2x][0] < 0.1);

        let mut r = Recipe {
            film_dust: dust,
            ..Default::default()
        };
        r.switch_ai_upscale(true);
        let out = crate::develop::quality::retouched(&img, &r, Some(&ai), Cancel::NEVER, None)
            .unwrap()
            .image;
        assert_eq!((out.width, out.height), (w2, h2));
        assert!(
            out.pixels[speck_2x][0] > 0.4,
            "2× speck should be healed: {:?}",
            out.pixels[speck_2x]
        );
    }

    /// The healed image is made of recovered pixels, so it is its own recovered
    /// image, and a kept result still fails for a cancelled caller.
    #[test]
    fn a_healed_image_is_recovered_and_a_cancelled_caller_is_refused() {
        let (img, dust) = specks(96, 80, &[[40, 30]]);
        let healed = cleaned(&img, &img, &dust, None, Cancel::NEVER).unwrap();
        assert!(!Arc::ptr_eq(&healed, &img));
        let recovered = healed.recovered.get().expect("recovered already");
        assert_eq!(recovered.pixels[..], healed.pixels[..]);

        let flag = std::sync::atomic::AtomicBool::new(true);
        assert!(cleaned(&img, &img, &dust, None, Cancel::new(&flag)).is_err());
        assert!(
            found(&img, &dust, None).is_some(),
            "the result is still kept"
        );
    }

    /// A map of another frame size still has a key: healing is attempted, and
    /// refused where the Remove drawer can say why.
    #[test]
    fn a_map_of_another_size_applies_and_is_refused() {
        let (_, dust) = specks(96, 80, &[[40, 30]]);
        let other = synthetic_image(128, 96);
        assert!(applies(&other, &dust).is_some());
        let same = cleaned(&other, &other, &dust, None, Cancel::NEVER).unwrap();
        assert!(Arc::ptr_eq(&same, &other));
        let f = found(&other, &dust, None).unwrap();
        assert_eq!(f.refused, Some(Refusal::SizeMismatch));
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

    #[test]
    fn a_cancelled_cache_miss_returns_error_without_caching() {
        let (_, dust) = specks(96, 80, &[[40, 30]]);
        let other = synthetic_image(128, 96);
        let flag = std::sync::atomic::AtomicBool::new(true);
        assert!(cleaned(&other, &other, &dust, None, Cancel::new(&flag)).is_err());
        assert!(
            found(&other, &dust, None).is_none(),
            "a cancelled cache miss must not store a refusal in the cache"
        );
    }

    /// Coverage in (2%, 10%] heals (above IR's 2% cap), while coverage above 10%
    /// refuses with `Refusal::TooMuch`.
    #[test]
    fn heals_between_two_and_ten_percent_and_refuses_above_ten_percent() {
        let (w, h) = (100u32, 100u32);
        // 1) ~4.5% dilated coverage (well above IR's 2% cap, below AI dust's 10% cap):
        // scattered single-pixel specks spaced 14 px apart -> 36 specks * ~13 dilated px ≈ 4.7%.
        let mut pts_mid = Vec::new();
        for y in (10..90).step_by(14) {
            for x in (10..90).step_by(14) {
                pts_mid.push([x, y]);
            }
        }
        let (img_mid, dust_mid) = specks(w, h, &pts_mid);
        let healed = cleaned(&img_mid, &img_mid, &dust_mid, None, Cancel::NEVER).unwrap();
        assert!(!Arc::ptr_eq(&healed, &img_mid), "4–5% coverage should heal");
        let f_mid = found(&img_mid, &dust_mid, None).unwrap();
        assert_eq!(f_mid.refused, None);
        assert_eq!(f_mid.healed_regions, pts_mid.len());

        // 2) > 10% dilated coverage: dense grid of specks spaced 7 px apart -> > 15% dilated.
        let mut pts_hi = Vec::new();
        for y in (6..94).step_by(7) {
            for x in (6..94).step_by(7) {
                pts_hi.push([x, y]);
            }
        }
        let (img_hi, dust_hi) = specks(w, h, &pts_hi);
        let same = cleaned(&img_hi, &img_hi, &dust_hi, None, Cancel::NEVER).unwrap();
        assert!(Arc::ptr_eq(&same, &img_hi), "> 10% coverage should refuse");
        let f_hi = found(&img_hi, &dust_hi, None).unwrap();
        match f_hi.refused {
            Some(Refusal::TooMuch(pct)) => assert!(pct > 100. * MAX_MASK, "pct={pct}"),
            other => panic!("expected Refusal::TooMuch, got {other:?}"),
        }
    }
}
