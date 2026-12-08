//! Edge refinement of a coverage matte against the photo it was made from.
//!
//! The network's matte is a soft ramp that is wider than the real edge, so a
//! local adjustment through it lights a halo around the subject. A color guided
//! filter (He et al., 2010; fast subsampled variant He & Sun, 2015) moves the
//! ramp onto the photo's own edges — seeing hue and chroma edges even where
//! luminance matches — and a gentle contrast curve then narrows what is left.
//! For fur, hair, feathers and foliage, [`EdgeMode::Soft`] widens the boundary
//! band and uses local foreground/background color-line matting so wispy
//! strands keep fractional coverage. Optional edge-aware shift and Gaussian
//! feather give direct control on hard cases.
use crate::process::{Coverage, RgbImage};

/// How a mask's boundary is refined against the photo.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EdgeMode {
    /// Crisp edge snapped to photo colors with contrast narrowing.
    Crisp,
    /// Soft edge (default): widens the uncertain boundary band and uses local
    /// foreground/background color-line matting to preserve fractional coverage
    /// for hair, fur, feathers, foliage and soft transitions.
    #[default]
    Soft,
}

/// Optional controls for [`refine_with`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EdgeOptions {
    /// How the boundary is snapped to the photo's edges.
    pub mode: EdgeMode,
    /// Shift the boundary inward (`-1.0..0.0`) or outward (`0.0..1.0`) before
    /// snapping to the photo's edges.
    pub shift: f32,
    /// Soften the refined boundary (`0.0..=1.0`).
    pub feather: f32,
}

impl EdgeOptions {
    /// Whether all options are at their default values.
    pub fn is_default(self) -> bool {
        self.mode == EdgeMode::default()
            && self.shift.abs() <= 1e-4
            && (0.0..=1e-4).contains(&self.feather)
    }
}

/// Reusable scratch buffers for O(1) separable box filtering and morphology.
#[derive(Default)]
struct BoxScratch {
    tmp: Vec<f32>,
    col_sum: Vec<f64>,
    morph_tmp: Vec<f32>,
    morph_v_prefix: Vec<f32>,
    morph_v_suffix: Vec<f32>,
}

/// Precomputed photo-only statistics for a 3-channel RGB guided filter at a
/// fixed `(radius, eps)`, optionally subsampled by 2× (He & Sun, 2015).
struct GuidedStats {
    subsampled: bool,
    sw: usize,
    sh: usize,
    radius: usize,
    mean_r: Vec<f32>,
    mean_g: Vec<f32>,
    mean_b: Vec<f32>,
    /// Symmetric 3×3 inverse of `(Σ + εI)` per pixel at `(sw, sh)`.
    inv_rr: Vec<f32>,
    inv_rg: Vec<f32>,
    inv_rb: Vec<f32>,
    inv_gg: Vec<f32>,
    inv_gb: Vec<f32>,
    inv_bb: Vec<f32>,
}

/// Planar photo channels and lazily-computed guided filter statistics reused
/// across edge tweaks, scope switches and follow-up picks on the same photo.
struct PreparedPhoto {
    w: usize,
    h: usize,
    r: Vec<f32>,
    g: Vec<f32>,
    b: Vec<f32>,
    sw: usize,
    sh: usize,
    r2: Vec<f32>,
    g2: Vec<f32>,
    b2: Vec<f32>,
    crisp_guide: Option<GuidedStats>,
    soft_guide: Option<GuidedStats>,
    polish_guide: Option<GuidedStats>,
}

impl PreparedPhoto {
    fn new(image: &RgbImage) -> Self {
        let (w, h) = (image.width, image.height);
        let (r, g, b) = split_rgb(image);
        let (sw, sh, r2, g2, b2) = if w >= 64 && h >= 64 {
            let (sw, sh) = (w.div_ceil(2), h.div_ceil(2));
            (
                sw,
                sh,
                downsample_2x(&r, w, h),
                downsample_2x(&g, w, h),
                downsample_2x(&b, w, h),
            )
        } else {
            (0, 0, Vec::new(), Vec::new(), Vec::new())
        };
        Self {
            w,
            h,
            r,
            g,
            b,
            sw,
            sh,
            r2,
            g2,
            b2,
            crisp_guide: None,
            soft_guide: None,
            polish_guide: None,
        }
    }

    fn rgb(&self) -> [&[f32]; 3] {
        [&self.r, &self.g, &self.b]
    }

    fn guided_crisp(&mut self, p: &[f32], scratch: &mut BoxScratch) -> Vec<f32> {
        let radius = (self.w.max(self.h) / 160).clamp(3, 24);
        let sub = radius >= 6 && self.sw > 0;
        let stats = self.crisp_guide.get_or_insert_with(|| {
            let (rgb, sw, sh) = if sub {
                (
                    [self.r2.as_slice(), self.g2.as_slice(), self.b2.as_slice()],
                    self.sw,
                    self.sh,
                )
            } else {
                (
                    [self.r.as_slice(), self.g.as_slice(), self.b.as_slice()],
                    self.w,
                    self.h,
                )
            };
            let r_eff = if sub { (radius / 2).max(2) } else { radius };
            GuidedStats::build(rgb, sw, sh, sub, r_eff, 2e-3, scratch)
        });
        let (rgb_sub, _, _) = if stats.subsampled {
            (
                [self.r2.as_slice(), self.g2.as_slice(), self.b2.as_slice()],
                self.sw,
                self.sh,
            )
        } else {
            (
                [self.r.as_slice(), self.g.as_slice(), self.b.as_slice()],
                self.w,
                self.h,
            )
        };
        stats.apply(
            [&self.r, &self.g, &self.b],
            rgb_sub,
            p,
            self.w,
            self.h,
            scratch,
        )
    }

    fn guided_soft_base(&mut self, p: &[f32], scratch: &mut BoxScratch) -> Vec<f32> {
        let radius = (self.w.max(self.h) / 140).clamp(3, 16);
        let sub = radius >= 6 && self.sw > 0;
        let stats = self.soft_guide.get_or_insert_with(|| {
            let (rgb, sw, sh) = if sub {
                (
                    [self.r2.as_slice(), self.g2.as_slice(), self.b2.as_slice()],
                    self.sw,
                    self.sh,
                )
            } else {
                (
                    [self.r.as_slice(), self.g.as_slice(), self.b.as_slice()],
                    self.w,
                    self.h,
                )
            };
            let r_eff = if sub { (radius / 2).max(2) } else { radius };
            GuidedStats::build(rgb, sw, sh, sub, r_eff, 1e-3, scratch)
        });
        let (rgb_sub, _, _) = if stats.subsampled {
            (
                [self.r2.as_slice(), self.g2.as_slice(), self.b2.as_slice()],
                self.sw,
                self.sh,
            )
        } else {
            (
                [self.r.as_slice(), self.g.as_slice(), self.b.as_slice()],
                self.w,
                self.h,
            )
        };
        stats.apply(
            [&self.r, &self.g, &self.b],
            rgb_sub,
            p,
            self.w,
            self.h,
            scratch,
        )
    }

    fn guided_soft_polish(&mut self, p: &[f32], scratch: &mut BoxScratch) -> Vec<f32> {
        let stats = self.polish_guide.get_or_insert_with(|| {
            GuidedStats::build(
                [&self.r, &self.g, &self.b],
                self.w,
                self.h,
                false,
                2,
                1e-3,
                scratch,
            )
        });
        stats.apply(
            [&self.r, &self.g, &self.b],
            [&self.r, &self.g, &self.b],
            p,
            self.w,
            self.h,
            scratch,
        )
    }
}

/// Cached pre-feather refined matte so adjusting Feather skips shift and
/// guided / color-line refinement entirely.
struct PreFeather {
    matte_id: u64,
    candidate: usize,
    mode: EdgeMode,
    shift_bits: u32,
    matte: Vec<f32>,
}

/// Reusable edge-refinement cache for a photo and its latest unrefined matte.
///
/// Caches photo-only RGB guided filter statistics across edge tweaks, scope
/// switches and follow-up picks on the same photo, and caches the pre-feather
/// refined matte so adjusting Feather only runs the final blur.
#[derive(Default)]
pub struct Refiner {
    photo_key: String,
    photo: Option<PreparedPhoto>,
    pre_feather: Option<PreFeather>,
    scratch: BoxScratch,
}

impl Refiner {
    /// Refines `coverage`'s edges against `image` according to `options`,
    /// reusing cached photo statistics (keyed by `photo_key`) and pre-feather
    /// results (keyed by `(matte_id, candidate, mode, shift)`).
    pub fn refine(
        &mut self,
        photo_key: &str,
        image: &RgbImage,
        matte_id: u64,
        candidate: usize,
        coverage: &mut Coverage,
        options: EdgeOptions,
    ) {
        let (w, h) = (coverage.width, coverage.height);
        if (image.width, image.height) != (w, h) || w == 0 || h == 0 {
            return;
        }
        let first = coverage.data[0];
        if (first == 0 || first == 255) && coverage.data.iter().all(|&v| v == first) {
            return;
        }

        if self.photo_key != photo_key || self.photo.as_ref().is_none_or(|p| p.w != w || p.h != h) {
            self.photo_key.clear();
            self.photo_key.push_str(photo_key);
            self.photo = Some(PreparedPhoto::new(image));
            self.pre_feather = None;
        }

        let shift = options.shift.clamp(-1.0, 1.0);
        let shift_bits = if shift.abs() > 1e-4 {
            shift.to_bits()
        } else {
            0.0f32.to_bits()
        };

        let cache_hit = self.pre_feather.as_ref().is_some_and(|pf| {
            pf.matte_id == matte_id
                && pf.candidate == candidate
                && pf.mode == options.mode
                && pf.shift_bits == shift_bits
        });

        if !cache_hit {
            let mut p: Vec<f32> = coverage
                .data
                .iter()
                .map(|&v| v as f32 * (1.0 / 255.0))
                .collect();
            if shift.abs() > 1e-4 {
                let max_shift = (w.max(h) as f32 * 0.025).clamp(4.0, 32.0);
                let radius = shift.abs() * max_shift;
                p = morph_gray_fractional(&p, w, h, radius, shift < 0.0, &mut self.scratch);
            }
            let photo = self.photo.as_mut().expect("prepared above");
            let refined = match options.mode {
                EdgeMode::Crisp => {
                    let mut q = photo.guided_crisp(&p, &mut self.scratch);
                    for v in &mut q {
                        *v = smooth(*v);
                    }
                    q
                }
                EdgeMode::Soft => refine_soft_prepared(photo, &p, &mut self.scratch),
            };
            self.pre_feather = Some(PreFeather {
                matte_id,
                candidate,
                mode: options.mode,
                shift_bits,
                matte: refined,
            });
        }

        let base = &self.pre_feather.as_ref().expect("populated above").matte;
        let feather = options.feather.clamp(0.0, 1.0);
        if feather > 1e-4 {
            let max_feather = (w.max(h) as f32 * 0.03).clamp(4.0, 40.0);
            let radius = feather * max_feather;
            let q = blur_fractional(base, w, h, radius, &mut self.scratch);
            for (out, v) in coverage.data.iter_mut().zip(q) {
                *out = (v.clamp(0.0, 1.0) * 255. + 0.5) as u8;
            }
        } else {
            for (out, &v) in coverage.data.iter_mut().zip(base) {
                *out = (v.clamp(0.0, 1.0) * 255. + 0.5) as u8;
            }
        }
    }

    /// Drops all cached buffers.
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// Moves `coverage`'s edges onto `image`'s using the default refinement.
/// Does nothing when they differ in size.
pub fn refine(coverage: &mut Coverage, image: &RgbImage) {
    refine_with(coverage, image, EdgeOptions::default());
}

/// Refines `coverage`'s edges against `image` according to `options`.
/// Does nothing when they differ in size or when `coverage` is completely flat.
pub fn refine_with(coverage: &mut Coverage, image: &RgbImage, options: EdgeOptions) {
    let mut refiner = Refiner::default();
    refiner.refine("", image, 0, 0, coverage, options);
}

/// Soft / Fur refinement using a [`PreparedPhoto`]: builds a tight asymmetric
/// trimap around the boundary, estimates local foreground and background RGB
/// colors, and blends color-line alpha only where a pixel lies close to the
/// `[bg, fg]` color segment near the boundary. Off-line colors (interior
/// highlights, nearby eyes/lips/shadows) fall back to the soft RGB guided
/// filter.
fn refine_soft_prepared(
    photo: &mut PreparedPhoto,
    p: &[f32],
    scratch: &mut BoxScratch,
) -> Vec<f32> {
    let (w, h) = (photo.w, photo.h);
    let n = w * h;
    let out_band = (w.max(h) / 140).clamp(4, 12);
    let in_band = (out_band / 2).max(2);
    let eroded = morph_gray(p, w, h, in_band, true, scratch);
    let dilated = morph_gray(p, w, h, out_band, false, scratch);

    let mut sure_fg: Vec<bool> = eroded.iter().map(|&v| v > 0.85).collect();
    if !sure_fg.iter().any(|&v| v) {
        sure_fg = p.iter().map(|&v| v > 0.9).collect();
    }
    let mut sure_bg: Vec<bool> = dilated.iter().map(|&v| v < 0.15).collect();
    if !sure_bg.iter().any(|&v| v) {
        sure_bg = p.iter().map(|&v| v < 0.1).collect();
    }

    let spread_r = (out_band * 2).min(32);
    let sub_spread = photo.sw > 0 && spread_r >= 8;
    let (fg_r, fg_g, fg_b, fg_w, bg_r, bg_g, bg_b, bg_w, local_p, sp_w, sp_h) = if sub_spread {
        let (sw, sh) = (photo.sw, photo.sh);
        let fg_sub = downsample_mask_2x(&sure_fg, w, h);
        let bg_sub = downsample_mask_2x(&sure_bg, w, h);
        let p_sub = downsample_2x(p, w, h);
        let rgb2 = [
            photo.r2.as_slice(),
            photo.g2.as_slice(),
            photo.b2.as_slice(),
        ];
        let sr = (spread_r / 2).max(2);
        let (fg_r, fg_g, fg_b, fg_w) = spread_colors_weighted(rgb2, &fg_sub, sw, sh, sr, scratch);
        let (bg_r, bg_g, bg_b, bg_w) = spread_colors_weighted(rgb2, &bg_sub, sw, sh, sr, scratch);
        let local_p = mean_with(&p_sub, sw, sh, (out_band / 2).max(2), scratch);
        (
            fg_r, fg_g, fg_b, fg_w, bg_r, bg_g, bg_b, bg_w, local_p, sw, sh,
        )
    } else {
        let fg_m: Vec<f32> = sure_fg.iter().map(|&v| if v { 1.0 } else { 0.0 }).collect();
        let bg_m: Vec<f32> = sure_bg.iter().map(|&v| if v { 1.0 } else { 0.0 }).collect();
        let rgb = photo.rgb();
        let (fg_r, fg_g, fg_b, fg_w) = spread_colors_weighted(rgb, &fg_m, w, h, spread_r, scratch);
        let (bg_r, bg_g, bg_b, bg_w) = spread_colors_weighted(rgb, &bg_m, w, h, spread_r, scratch);
        let local_p = mean_with(p, w, h, out_band, scratch);
        (
            fg_r, fg_g, fg_b, fg_w, bg_r, bg_g, bg_b, bg_w, local_p, w, h,
        )
    };

    let guided_base = photo.guided_soft_base(p, scratch);

    let [r_ch, g_ch, b_ch] = photo.rgb();
    let mut mixed = vec![0.0f32; n];
    for y in 0..h {
        let sy = if sub_spread {
            (y >> 1).min(sp_h - 1)
        } else {
            y
        };
        let srow = sy * sp_w;
        let row = y * w;
        for x in 0..w {
            let i = row + x;
            if sure_fg[i] {
                mixed[i] = 1.0;
            } else if sure_bg[i] {
                mixed[i] = 0.0;
            } else {
                let si = srow
                    + if sub_spread {
                        (x >> 1).min(sp_w - 1)
                    } else {
                        x
                    };
                let base = settle(guided_base[i]);
                if fg_w[si] > 1e-4 && bg_w[si] > 1e-4 {
                    let dr = fg_r[si] - bg_r[si];
                    let dg = fg_g[si] - bg_g[si];
                    let db = fg_b[si] - bg_b[si];
                    let len2 = dr * dr + dg * dg + db * db;
                    let sep = len2.sqrt();
                    let w_sep = step(0.07, 0.20, sep);
                    if w_sep > 0.0 && len2 > 1e-8 {
                        let rx = r_ch[i] - bg_r[si];
                        let gx = g_ch[i] - bg_g[si];
                        let bx = b_ch[i] - bg_b[si];
                        let dot = rx * dr + gx * dg + bx * db;
                        let alpha = (dot / len2).clamp(0.0, 1.0);
                        // Distance from the pixel color to the [bg, fg] segment:
                        // true wispy blends lie on the line; unrelated highlights or
                        // nearby features (eyes, lips, shadows) lie off it.
                        let er = rx - alpha * dr;
                        let eg = gx - alpha * dg;
                        let eb = bx - alpha * db;
                        let residual = (er * er + eg * eg + eb * eb).sqrt();
                        let w_line = 1.0 - step(0.04, 0.12, residual);
                        let edge_prox = (1.0 - (2.0 * local_p[si] - 1.0).abs()).clamp(0.0, 1.0);
                        let w_color = w_sep * w_line * edge_prox;
                        mixed[i] = (1.0 - w_color) * base + w_color * alpha;
                    } else {
                        mixed[i] = base;
                    }
                } else {
                    mixed[i] = base;
                }
            }
        }
    }

    // Small RGB guided polish keeps pixel-level spatial coherence in the unknown band.
    let polished = photo.guided_soft_polish(&mixed, scratch);
    (0..n)
        .map(|i| {
            if sure_fg[i] {
                1.0
            } else if sure_bg[i] {
                0.0
            } else {
                polished[i].clamp(0.0, 1.0)
            }
        })
        .collect()
}

/// Splits interleaved 8-bit sRGB into three `[0, 1]` planar channels.
fn split_rgb(image: &RgbImage) -> (Vec<f32>, Vec<f32>, Vec<f32>) {
    let n = image.width * image.height;
    let mut r = Vec::with_capacity(n);
    let mut g = Vec::with_capacity(n);
    let mut b = Vec::with_capacity(n);
    let inv = 1.0 / 255.0;
    for p in image.data.as_chunks::<3>().0 {
        r.push(p[0] as f32 * inv);
        g.push(p[1] as f32 * inv);
        b.push(p[2] as f32 * inv);
    }
    (r, g, b)
}

/// 2×2 box downsample of a `w × h` single-channel plane into `ceil(w/2) × ceil(h/2)`.
fn downsample_2x(src: &[f32], w: usize, h: usize) -> Vec<f32> {
    let sw = w.div_ceil(2);
    let sh = h.div_ceil(2);
    let mut out = vec![0.0f32; sw * sh];
    for sy in 0..sh {
        let y0 = sy * 2;
        let y1 = (y0 + 1).min(h - 1);
        let row0 = &src[y0 * w..(y0 + 1) * w];
        let row1 = &src[y1 * w..(y1 + 1) * w];
        let dst = &mut out[sy * sw..(sy + 1) * sw];
        for (sx, slot) in dst.iter_mut().enumerate() {
            let x0 = sx * 2;
            let x1 = (x0 + 1).min(w - 1);
            *slot = 0.25 * (row0[x0] + row0[x1] + row1[x0] + row1[x1]);
        }
    }
    out
}

/// 2×2 box downsample of a `w × h` boolean mask into `[0, 1]` weights at
/// `ceil(w/2) × ceil(h/2)`.
fn downsample_mask_2x(src: &[bool], w: usize, h: usize) -> Vec<f32> {
    let sw = w.div_ceil(2);
    let sh = h.div_ceil(2);
    let mut out = vec![0.0f32; sw * sh];
    for sy in 0..sh {
        let y0 = sy * 2;
        let y1 = (y0 + 1).min(h - 1);
        let row0 = &src[y0 * w..(y0 + 1) * w];
        let row1 = &src[y1 * w..(y1 + 1) * w];
        let dst = &mut out[sy * sw..(sy + 1) * sw];
        for (sx, slot) in dst.iter_mut().enumerate() {
            let x0 = sx * 2;
            let x1 = (x0 + 1).min(w - 1);
            let sum = usize::from(row0[x0])
                + usize::from(row0[x1])
                + usize::from(row1[x0])
                + usize::from(row1[x1]);
            *slot = sum as f32 * 0.25;
        }
    }
    out
}

/// Spreads the RGB colors weighted by `mask` over a `(2r+1)²` window, returning
/// local mean `(r, g, b)` and the mean weight in the window.
fn spread_colors_weighted(
    rgb: [&[f32]; 3],
    mask: &[f32],
    w: usize,
    h: usize,
    r: usize,
    scratch: &mut BoxScratch,
) -> (Vec<f32>, Vec<f32>, Vec<f32>, Vec<f32>) {
    let [r_ch, g_ch, b_ch] = rgb;
    let n = w * h;
    let mut mr = vec![0.0f32; n];
    let mut mg = vec![0.0f32; n];
    let mut mb = vec![0.0f32; n];
    for i in 0..n {
        let w = mask[i];
        mr[i] = r_ch[i] * w;
        mg[i] = g_ch[i] * w;
        mb[i] = b_ch[i] * w;
    }
    let weight = mean_with(mask, w, h, r, scratch);
    let mut out_r = mean_with(&mr, w, h, r, scratch);
    let mut out_g = mean_with(&mg, w, h, r, scratch);
    let mut out_b = mean_with(&mb, w, h, r, scratch);
    for i in 0..n {
        if weight[i] > 1e-6 {
            let inv = 1.0 / weight[i];
            out_r[i] *= inv;
            out_g[i] *= inv;
            out_b[i] *= inv;
        } else {
            out_r[i] = 0.0;
            out_g[i] = 0.0;
            out_b[i] = 0.0;
        }
    }
    (out_r, out_g, out_b, weight)
}

/// Narrows the soft ramp: below 0.25 is nothing, above 0.75 is everything.
pub(crate) fn smooth(v: f32) -> f32 {
    let t = ((v - 0.25) / 0.5).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// Gentle linear ramp that preserves fractional alpha for fur and wisps while
/// snapping near-0 and near-1 cleanly to the endpoints.
fn settle(v: f32) -> f32 {
    ((v - 0.05) / 0.90).clamp(0.0, 1.0)
}

/// Smoothstep from `from` (0) to `to` (1).
fn step(from: f32, to: f32, v: f32) -> f32 {
    let t = ((v - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl GuidedStats {
    /// Precomputes photo-only means and `(Σ + εI)⁻¹` for a 3-channel guide.
    fn build(
        rgb: [&[f32]; 3],
        sw: usize,
        sh: usize,
        subsampled: bool,
        radius: usize,
        eps: f32,
        scratch: &mut BoxScratch,
    ) -> Self {
        let [r, g, b] = rgb;
        let n = sw * sh;
        let mean_r = mean_with(r, sw, sh, radius, scratch);
        let mean_g = mean_with(g, sw, sh, radius, scratch);
        let mean_b = mean_with(b, sw, sh, radius, scratch);

        let mut prod = vec![0.0f32; n];
        let mut mean_prod = |a: &[f32], c: &[f32]| -> Vec<f32> {
            for k in 0..n {
                prod[k] = a[k] * c[k];
            }
            mean_with(&prod, sw, sh, radius, scratch)
        };
        let mean_rr = mean_prod(r, r);
        let mean_rg = mean_prod(r, g);
        let mean_rb = mean_prod(r, b);
        let mean_gg = mean_prod(g, g);
        let mean_gb = mean_prod(g, b);
        let mean_bb = mean_prod(b, b);

        let mut inv_rr = vec![0.0f32; n];
        let mut inv_rg = vec![0.0f32; n];
        let mut inv_rb = vec![0.0f32; n];
        let mut inv_gg = vec![0.0f32; n];
        let mut inv_gb = vec![0.0f32; n];
        let mut inv_bb = vec![0.0f32; n];
        for k in 0..n {
            let v_rr = mean_rr[k] - mean_r[k] * mean_r[k] + eps;
            let v_rg = mean_rg[k] - mean_r[k] * mean_g[k];
            let v_rb = mean_rb[k] - mean_r[k] * mean_b[k];
            let v_gg = mean_gg[k] - mean_g[k] * mean_g[k] + eps;
            let v_gb = mean_gb[k] - mean_g[k] * mean_b[k];
            let v_bb = mean_bb[k] - mean_b[k] * mean_b[k] + eps;

            // Cofactors of the symmetric 3×3 matrix (Σ + εI).
            let c_rr = v_gg * v_bb - v_gb * v_gb;
            let c_rg = v_gb * v_rb - v_rg * v_bb;
            let c_rb = v_rg * v_gb - v_gg * v_rb;
            let c_gg = v_rr * v_bb - v_rb * v_rb;
            let c_gb = v_rb * v_rg - v_rr * v_gb;
            let c_bb = v_rr * v_gg - v_rg * v_rg;

            let det = v_rr * c_rr + v_rg * c_rg + v_rb * c_rb;
            if det > 1e-18 {
                let inv = 1.0 / det;
                inv_rr[k] = c_rr * inv;
                inv_rg[k] = c_rg * inv;
                inv_rb[k] = c_rb * inv;
                inv_gg[k] = c_gg * inv;
                inv_gb[k] = c_gb * inv;
                inv_bb[k] = c_bb * inv;
            }
        }
        Self {
            subsampled,
            sw,
            sh,
            radius,
            mean_r,
            mean_g,
            mean_b,
            inv_rr,
            inv_rg,
            inv_rb,
            inv_gg,
            inv_gb,
            inv_bb,
        }
    }

    /// Applies the precomputed RGB guide to matte `p`, returning full-res output.
    fn apply(
        &self,
        rgb_full: [&[f32]; 3],
        rgb_sub: [&[f32]; 3],
        p_full: &[f32],
        w: usize,
        h: usize,
        scratch: &mut BoxScratch,
    ) -> Vec<f32> {
        let p_sub_owned;
        let p: &[f32] = if self.subsampled {
            p_sub_owned = downsample_2x(p_full, w, h);
            &p_sub_owned
        } else {
            p_full
        };
        let (sw, sh, radius) = (self.sw, self.sh, self.radius);
        let [r, g, b] = rgb_sub;
        let n = sw * sh;

        let mean_p = mean_with(p, sw, sh, radius, scratch);
        let mut prod = vec![0.0f32; n];
        let mut mean_prod = |a: &[f32]| -> Vec<f32> {
            for k in 0..n {
                prod[k] = a[k] * p[k];
            }
            mean_with(&prod, sw, sh, radius, scratch)
        };
        let mean_rp = mean_prod(r);
        let mean_gp = mean_prod(g);
        let mean_bp = mean_prod(b);

        let mut a_r = vec![0.0f32; n];
        let mut a_g = vec![0.0f32; n];
        let mut a_b = vec![0.0f32; n];
        let mut bias = vec![0.0f32; n];
        for k in 0..n {
            let cov_rp = mean_rp[k] - self.mean_r[k] * mean_p[k];
            let cov_gp = mean_gp[k] - self.mean_g[k] * mean_p[k];
            let cov_bp = mean_bp[k] - self.mean_b[k] * mean_p[k];

            a_r[k] = self.inv_rr[k] * cov_rp + self.inv_rg[k] * cov_gp + self.inv_rb[k] * cov_bp;
            a_g[k] = self.inv_rg[k] * cov_rp + self.inv_gg[k] * cov_gp + self.inv_gb[k] * cov_bp;
            a_b[k] = self.inv_rb[k] * cov_rp + self.inv_gb[k] * cov_gp + self.inv_bb[k] * cov_bp;
            bias[k] = mean_p[k]
                - a_r[k] * self.mean_r[k]
                - a_g[k] * self.mean_g[k]
                - a_b[k] * self.mean_b[k];
        }

        let mean_ar = mean_with(&a_r, sw, sh, radius, scratch);
        let mean_ag = mean_with(&a_g, sw, sh, radius, scratch);
        let mean_ab = mean_with(&a_b, sw, sh, radius, scratch);
        let mean_bias = mean_with(&bias, sw, sh, radius, scratch);

        let [rf, gf, bf] = rgb_full;
        if !self.subsampled {
            return (0..w * h)
                .map(|k| {
                    (mean_ar[k] * rf[k] + mean_ag[k] * gf[k] + mean_ab[k] * bf[k] + mean_bias[k])
                        .clamp(0.0, 1.0)
                })
                .collect();
        }

        // Bilinearly upsample the smooth linear coefficients to full resolution
        // and evaluate against the full-resolution photo RGB using fixed 2× weights.
        let mut out = vec![0.0f32; w * h];
        for y in 0..h {
            let (y0, y1, wy0, wy) = if y == 0 {
                (0, 0, 1.0f32, 0.0f32)
            } else {
                let s = (y - 1) >> 1;
                let y0 = s.min(sh - 1);
                let y1 = (s + 1).min(sh - 1);
                if (y & 1) == 1 {
                    (y0, y1, 0.75, 0.25)
                } else {
                    (y0, y1, 0.25, 0.75)
                }
            };
            let r0 = y0 * sw;
            let r1 = y1 * sw;
            let row_off = y * w;
            for x in 0..w {
                let (x0, x1, wx0, wx) = if x == 0 {
                    (0, 0, 1.0f32, 0.0f32)
                } else {
                    let s = (x - 1) >> 1;
                    let x0 = s.min(sw - 1);
                    let x1 = (s + 1).min(sw - 1);
                    if (x & 1) == 1 {
                        (x0, x1, 0.75, 0.25)
                    } else {
                        (x0, x1, 0.25, 0.75)
                    }
                };
                let w00 = wy0 * wx0;
                let w01 = wy0 * wx;
                let w10 = wy * wx0;
                let w11 = wy * wx;
                let i00 = r0 + x0;
                let i01 = r0 + x1;
                let i10 = r1 + x0;
                let i11 = r1 + x1;
                let ar = w00 * mean_ar[i00]
                    + w01 * mean_ar[i01]
                    + w10 * mean_ar[i10]
                    + w11 * mean_ar[i11];
                let ag = w00 * mean_ag[i00]
                    + w01 * mean_ag[i01]
                    + w10 * mean_ag[i10]
                    + w11 * mean_ag[i11];
                let ab = w00 * mean_ab[i00]
                    + w01 * mean_ab[i01]
                    + w10 * mean_ab[i10]
                    + w11 * mean_ab[i11];
                let bi = w00 * mean_bias[i00]
                    + w01 * mean_bias[i01]
                    + w10 * mean_bias[i10]
                    + w11 * mean_bias[i11];
                let k = row_off + x;
                out[k] = (ar * rf[k] + ag * gf[k] + ab * bf[k] + bi).clamp(0.0, 1.0);
            }
        }
        out
    }
}

/// Separable grayscale morphological erosion (`erode = true`) or dilation
/// (`erode = false`) over a `(2r+1)²` window, in `O(w * h)` time using the
/// row-major van Herk / Gil-Werman algorithm (3 comparisons per pixel, no
/// column-strided cache misses).
fn morph_gray(
    src: &[f32],
    w: usize,
    h: usize,
    r: usize,
    erode: bool,
    scratch: &mut BoxScratch,
) -> Vec<f32> {
    if r == 0 || w == 0 || h == 0 {
        return src.to_vec();
    }
    let k = 2 * r + 1;
    let n = w * h;
    scratch.morph_tmp.resize(n, 0.0);
    let mut prefix = vec![0.0f32; w];
    let mut suffix = vec![0.0f32; w];
    let combine = |a: f32, b: f32| if erode { a.min(b) } else { a.max(b) };

    // Horizontal pass.
    for y in 0..h {
        let row = &src[y * w..(y + 1) * w];
        let dst = &mut scratch.morph_tmp[y * w..(y + 1) * w];
        for x in 0..w {
            prefix[x] = if x % k == 0 {
                row[x]
            } else {
                combine(prefix[x - 1], row[x])
            };
        }
        for x in (0..w).rev() {
            suffix[x] = if x == w - 1 || (x + 1) % k == 0 {
                row[x]
            } else {
                combine(suffix[x + 1], row[x])
            };
        }
        for (x, slot) in dst.iter_mut().enumerate() {
            let lo = x.saturating_sub(r);
            let hi = (x + r).min(w - 1);
            *slot = if lo / k == hi / k {
                if lo == 0 { prefix[hi] } else { suffix[lo] }
            } else {
                combine(suffix[lo], prefix[hi])
            };
        }
    }

    // Vertical pass (row-major so every inner loop is contiguous in memory).
    scratch.morph_v_prefix.resize(n, 0.0);
    scratch.morph_v_suffix.resize(n, 0.0);
    let tmp = &scratch.morph_tmp;
    let v_prefix = &mut scratch.morph_v_prefix;
    let v_suffix = &mut scratch.morph_v_suffix;
    for y in 0..h {
        let row = &tmp[y * w..(y + 1) * w];
        if y % k == 0 {
            v_prefix[y * w..(y + 1) * w].copy_from_slice(row);
        } else {
            let (prev, curr) = v_prefix.split_at_mut(y * w);
            let prev_row = &prev[(y - 1) * w..y * w];
            let curr_row = &mut curr[..w];
            for x in 0..w {
                curr_row[x] = combine(prev_row[x], row[x]);
            }
        }
    }
    for y in (0..h).rev() {
        let row = &tmp[y * w..(y + 1) * w];
        if y == h - 1 || (y + 1) % k == 0 {
            v_suffix[y * w..(y + 1) * w].copy_from_slice(row);
        } else {
            let (curr, next) = v_suffix.split_at_mut((y + 1) * w);
            let curr_row = &mut curr[y * w..(y + 1) * w];
            let next_row = &next[..w];
            for x in 0..w {
                curr_row[x] = combine(next_row[x], row[x]);
            }
        }
    }
    let mut out = vec![0.0f32; n];
    for y in 0..h {
        let lo = y.saturating_sub(r);
        let hi = (y + r).min(h - 1);
        let dst = &mut out[y * w..(y + 1) * w];
        if lo / k == hi / k {
            let src_row = if lo == 0 {
                &v_prefix[hi * w..(hi + 1) * w]
            } else {
                &v_suffix[lo * w..(lo + 1) * w]
            };
            dst.copy_from_slice(src_row);
        } else {
            let s_row = &v_suffix[lo * w..(lo + 1) * w];
            let p_row = &v_prefix[hi * w..(hi + 1) * w];
            for x in 0..w {
                dst[x] = combine(s_row[x], p_row[x]);
            }
        }
    }
    out
}

/// Smooth fractional-radius morphological erosion/dilation by blending adjacent
/// integer radii.
fn morph_gray_fractional(
    src: &[f32],
    w: usize,
    h: usize,
    radius: f32,
    erode: bool,
    scratch: &mut BoxScratch,
) -> Vec<f32> {
    let r0 = radius.floor() as usize;
    let r1 = radius.ceil() as usize;
    let t = radius.fract();
    if r0 == r1 || t <= 1e-4 {
        return morph_gray(src, w, h, r0, erode, scratch);
    }
    let a = morph_gray(src, w, h, r0, erode, scratch);
    let b = morph_gray(src, w, h, r1, erode, scratch);
    a.into_iter()
        .zip(b)
        .map(|(va, vb)| va + (vb - va) * t)
        .collect()
}

/// 3-pass box blur (Gaussian approximation) with smooth fractional radius.
fn blur_fractional(
    src: &[f32],
    w: usize,
    h: usize,
    radius: f32,
    scratch: &mut BoxScratch,
) -> Vec<f32> {
    let mut pass = |r: usize| -> Vec<f32> {
        if r == 0 {
            return src.to_vec();
        }
        let b1 = mean_with(src, w, h, r, scratch);
        let b2 = mean_with(&b1, w, h, r, scratch);
        mean_with(&b2, w, h, r, scratch)
    };
    let r0 = radius.floor() as usize;
    let r1 = radius.ceil() as usize;
    let t = radius.fract();
    if r0 == r1 || t <= 1e-4 {
        return pass(r0);
    }
    let a = pass(r0);
    let b = pass(r1);
    a.into_iter()
        .zip(b)
        .map(|(va, vb)| va + (vb - va) * t)
        .collect()
}

/// Mean over the `(2r+1)²` window around every pixel, clamped at the edges.
pub(crate) fn mean(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let mut scratch = BoxScratch::default();
    mean_with(src, w, h, r, &mut scratch)
}

/// Separable O(1)-per-pixel sliding-window box mean reusing `scratch`.
fn mean_with(src: &[f32], w: usize, h: usize, r: usize, scratch: &mut BoxScratch) -> Vec<f32> {
    if w == 0 || h == 0 {
        return Vec::new();
    }
    if r == 0 {
        return src.to_vec();
    }
    let n = w * h;
    scratch.tmp.resize(n, 0.0);

    // Horizontal sliding sum.
    let win = 2 * r + 1;
    if w > win {
        let inv_win = 1.0 / win as f64;
        for y in 0..h {
            let row = &src[y * w..(y + 1) * w];
            let dst = &mut scratch.tmp[y * w..(y + 1) * w];
            let mut sum = 0.0f64;
            for &v in &row[..=r] {
                sum += v as f64;
            }
            dst[0] = (sum / (r + 1) as f64) as f32;
            for x in 1..=r {
                sum += row[x + r] as f64;
                dst[x] = (sum / (x + r + 1) as f64) as f32;
            }
            for x in (r + 1)..(w - r) {
                sum += row[x + r] as f64 - row[x - r - 1] as f64;
                dst[x] = (sum * inv_win) as f32;
            }
            for x in (w - r)..w {
                sum -= row[x - r - 1] as f64;
                dst[x] = (sum / (w - (x - r)) as f64) as f32;
            }
        }
    } else {
        for y in 0..h {
            let row = &src[y * w..(y + 1) * w];
            let dst = &mut scratch.tmp[y * w..(y + 1) * w];
            let hi0 = (r + 1).min(w);
            let mut sum: f64 = row[..hi0].iter().map(|&v| v as f64).sum();
            dst[0] = (sum / hi0 as f64) as f32;
            for x in 1..w {
                if x + r < w {
                    sum += row[x + r] as f64;
                }
                if x > r {
                    sum -= row[x - r - 1] as f64;
                }
                let lo = x.saturating_sub(r);
                let hi = (x + r + 1).min(w);
                dst[x] = (sum / (hi - lo) as f64) as f32;
            }
        }
    }

    // Vertical sliding sum using a single L1-resident row of `f64` accumulators.
    scratch.col_sum.resize(w, 0.0);
    scratch.col_sum.fill(0.0);
    let init_rows = (r + 1).min(h);
    for y in 0..init_rows {
        let row = &scratch.tmp[y * w..(y + 1) * w];
        for (acc, &v) in scratch.col_sum.iter_mut().zip(row) {
            *acc += v as f64;
        }
    }
    let mut out = vec![0.0f32; n];
    for y in 0..h {
        let lo = y.saturating_sub(r);
        let hi = (y + r + 1).min(h);
        let inv = 1.0 / (hi - lo) as f64;
        let dst = &mut out[y * w..(y + 1) * w];
        for (d, &acc) in dst.iter_mut().zip(&scratch.col_sum) {
            *d = (acc * inv) as f32;
        }
        if y + 1 < h {
            if y + r + 1 < h {
                let add_row = &scratch.tmp[(y + r + 1) * w..(y + r + 2) * w];
                for (acc, &v) in scratch.col_sum.iter_mut().zip(add_row) {
                    *acc += v as f64;
                }
            }
            if y >= r {
                let sub_row = &scratch.tmp[(y - r) * w..(y - r + 1) * w];
                for (acc, &v) in scratch.col_sum.iter_mut().zip(sub_row) {
                    *acc -= v as f64;
                }
            }
        }
    }
    out
}

pub(crate) fn guided(i: &[f32], p: &[f32], w: usize, h: usize, r: usize, eps: f32) -> Vec<f32> {
    let n = w * h;
    let mut scratch = BoxScratch::default();
    let mean_i = mean_with(i, w, h, r, &mut scratch);
    let mean_p = mean_with(p, w, h, r, &mut scratch);
    let ip: Vec<f32> = (0..n).map(|k| i[k] * p[k]).collect();
    let ii: Vec<f32> = (0..n).map(|k| i[k] * i[k]).collect();
    let mean_ip = mean_with(&ip, w, h, r, &mut scratch);
    let mean_ii = mean_with(&ii, w, h, r, &mut scratch);
    let mut a = vec![0f32; n];
    let mut b = vec![0f32; n];
    for k in 0..n {
        let var = mean_ii[k] - mean_i[k] * mean_i[k];
        let cov = mean_ip[k] - mean_i[k] * mean_p[k];
        a[k] = cov / (var + eps);
        b[k] = mean_p[k] - a[k] * mean_i[k];
    }
    let mean_a = mean_with(&a, w, h, r, &mut scratch);
    let mean_b = mean_with(&b, w, h, r, &mut scratch);
    (0..n)
        .map(|k| (mean_a[k] * i[k] + mean_b[k]).clamp(0., 1.))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bright square on dark ground, and a matte whose ramp is three times too wide.
    fn scene() -> (RgbImage, Coverage) {
        let (w, h) = (96usize, 64usize);
        let mut data = vec![0u8; w * h * 3];
        let mut cov = vec![0u8; w * h];
        for y in 0..h {
            for x in 0..w {
                let inside = (30..66).contains(&x) && (16..48).contains(&y);
                let v = if inside { 220 } else { 30 };
                data[(y * w + x) * 3..][..3].fill(v);
                // Distance outside the square, ramped over 12 pixels.
                let d = (30isize - x as isize)
                    .max(x as isize - 65)
                    .max(16 - y as isize)
                    .max(y as isize - 47);
                cov[y * w + x] = (255. * (1. - (d as f32 / 12. + 0.5)).clamp(0., 1.)) as u8;
            }
        }
        (
            RgbImage {
                width: w,
                height: h,
                data,
            },
            Coverage {
                width: w,
                height: h,
                data: cov,
            },
        )
    }

    #[test]
    fn a_wide_ramp_is_pulled_onto_the_photos_edge() {
        let (image, mut coverage) = scene();
        let before = coverage.data.clone();
        refine(&mut coverage, &image);
        let at = |c: &Coverage, x: usize, y: usize| c.data[y * c.width + x] as i32;
        // Two pixels outside the edge the halo is gone; inside stays selected.
        let halo = |data: &[u8]| data[32 * 96 + 28] as i32;
        assert!(halo(&before) > 70, "{}", halo(&before));
        assert!(halo(&coverage.data) < 45, "{}", halo(&coverage.data));
        assert!(at(&coverage, 48, 32) > 250);
        assert!(at(&coverage, 5, 5) < 5);
    }

    #[test]
    fn a_matte_of_another_size_is_left_alone() {
        let (image, mut coverage) = scene();
        coverage.width = 48;
        coverage.height = 128;
        let before = coverage.clone();
        refine(&mut coverage, &image);
        assert_eq!(coverage, before);
    }

    #[test]
    fn flat_mattes_stay_flat() {
        let (image, mut coverage) = scene();
        for options in [
            EdgeOptions::default(),
            EdgeOptions {
                mode: EdgeMode::Crisp,
                shift: 0.5,
                feather: 0.5,
            },
        ] {
            coverage.data.fill(255);
            refine_with(&mut coverage, &image, options);
            assert!(coverage.data.iter().all(|v| *v == 255));
            coverage.data.fill(0);
            refine_with(&mut coverage, &image, options);
            assert!(coverage.data.iter().all(|v| *v == 0));
        }
    }

    #[test]
    fn rgb_guided_filter_snaps_isoluminant_color_edges() {
        let (w, h) = (96usize, 64usize);
        let mut data = vec![0u8; w * h * 3];
        let mut cov = vec![0u8; w * h];
        // Red (220, 40, 40) and green (40, 132, 40) have nearly identical luma (~93).
        for y in 0..h {
            for x in 0..w {
                let inside = (30..66).contains(&x) && (16..48).contains(&y);
                let rgb = if inside { [220, 40, 40] } else { [40, 132, 40] };
                data[(y * w + x) * 3..][..3].copy_from_slice(&rgb);
                let d = (30isize - x as isize)
                    .max(x as isize - 65)
                    .max(16 - y as isize)
                    .max(y as isize - 47);
                cov[y * w + x] = (255. * (1. - (d as f32 / 12. + 0.5)).clamp(0., 1.)) as u8;
            }
        }
        let image = RgbImage {
            width: w,
            height: h,
            data,
        };
        let mut coverage = Coverage {
            width: w,
            height: h,
            data: cov,
        };
        let mut crisp = coverage.clone();
        refine_with(
            &mut crisp,
            &image,
            EdgeOptions {
                mode: EdgeMode::Crisp,
                ..EdgeOptions::default()
            },
        );
        // Two pixels outside the isoluminant red square: halo is eliminated.
        assert!(crisp.data[32 * w + 28] < 45, "{}", crisp.data[32 * w + 28]);
        assert!(crisp.data[32 * w + 32] > 210, "{}", crisp.data[32 * w + 32]);

        // Default Soft mode also snaps the isoluminant color edge without a halo.
        refine(&mut coverage, &image);
        assert!(
            coverage.data[32 * w + 28] < 45,
            "{}",
            coverage.data[32 * w + 28]
        );
        assert!(
            coverage.data[32 * w + 32] > 180,
            "{}",
            coverage.data[32 * w + 32]
        );
    }

    #[test]
    fn soft_mode_recovers_fractional_fluffy_fringe() {
        let (w, h) = (96usize, 64usize);
        let mut data = vec![0u8; w * h * 3];
        let mut cov = vec![0u8; w * h];
        // Bright golden subject (230, 190, 90) on dark green (20, 50, 25),
        // with a 4 px semi-transparent "fluff" fringe outside the hard mask.
        for y in 0..h {
            for x in 0..w {
                let d = (30isize - x as isize)
                    .max(x as isize - 65)
                    .max(16 - y as isize)
                    .max(y as isize - 47);
                let alpha = if d <= 0 {
                    1.0
                } else if d <= 4 {
                    // 40% fluff color blended with background.
                    0.4
                } else {
                    0.0
                };
                let fg = [230.0f32, 190.0, 90.0];
                let bg = [20.0f32, 50.0, 25.0];
                let px = [
                    (bg[0] + alpha * (fg[0] - bg[0])) as u8,
                    (bg[1] + alpha * (fg[1] - bg[1])) as u8,
                    (bg[2] + alpha * (fg[2] - bg[2])) as u8,
                ];
                data[(y * w + x) * 3..][..3].copy_from_slice(&px);
                // SAM's mask stopped at the inner core (d <= 0), missing the fluff.
                cov[y * w + x] = if d <= 0 { 255 } else { 0 };
            }
        }
        let image = RgbImage {
            width: w,
            height: h,
            data,
        };
        let mut crisp = Coverage {
            width: w,
            height: h,
            data: cov.clone(),
        };
        let mut soft = Coverage {
            width: w,
            height: h,
            data: cov,
        };
        refine_with(
            &mut crisp,
            &image,
            EdgeOptions {
                mode: EdgeMode::Crisp,
                ..EdgeOptions::default()
            },
        );
        refine_with(
            &mut soft,
            &image,
            EdgeOptions {
                mode: EdgeMode::Soft,
                ..EdgeOptions::default()
            },
        );
        // Two pixels into the fluff fringe: Soft mode recovers partial coverage,
        // whereas Crisp mode crushes it much lower.
        let fluff_crisp = crisp.data[32 * w + 28];
        let fluff_soft = soft.data[32 * w + 28];
        assert!(
            (40..=180).contains(&fluff_soft),
            "expected fractional fluff coverage in Soft mode, got {fluff_soft}"
        );
        assert!(
            fluff_soft > fluff_crisp + 20,
            "expected Soft ({fluff_soft}) to retain more fluff than Crisp ({fluff_crisp})"
        );
    }

    #[test]
    fn soft_mode_ignores_distant_dark_spots_and_keeps_interior_highlights() {
        let (w, h) = (96usize, 64usize);
        let mut data = vec![0u8; w * h * 3];
        let mut cov = vec![0u8; w * h];
        // Dark brown hair (60, 40, 30) on light skin/wall (220, 200, 185),
        // with a bright blonde highlight inside the mask and a dark "eye" spot
        // 8 px outside the mask.
        for y in 0..h {
            for x in 0..w {
                let inside = (30..66).contains(&x) && (16..48).contains(&y);
                let blonde = (34..42).contains(&x) && (28..36).contains(&y);
                let eye = (20..24).contains(&x) && (30..34).contains(&y);
                let px = if blonde {
                    [235, 220, 160]
                } else if inside {
                    [60, 40, 30]
                } else if eye {
                    [45, 35, 30]
                } else {
                    [220, 200, 185]
                };
                data[(y * w + x) * 3..][..3].copy_from_slice(&px);
                cov[y * w + x] = if inside { 255 } else { 0 };
            }
        }
        let image = RgbImage {
            width: w,
            height: h,
            data,
        };
        let mut soft = Coverage {
            width: w,
            height: h,
            data: cov,
        };
        refine_with(
            &mut soft,
            &image,
            EdgeOptions {
                mode: EdgeMode::Soft,
                ..EdgeOptions::default()
            },
        );
        // Interior blonde highlight stays selected; distant dark eye stays unselected.
        assert!(
            soft.data[32 * w + 38] > 240,
            "blonde={}",
            soft.data[32 * w + 38]
        );
        assert!(
            soft.data[32 * w + 22] < 15,
            "eye={}",
            soft.data[32 * w + 22]
        );
    }

    #[test]
    fn shift_contracts_and_expands_and_feather_softens() {
        let (image, base) = scene();
        let sum = |c: &Coverage| c.data.iter().map(|&v| u64::from(v)).sum::<u64>();

        let mut neutral = base.clone();
        refine_with(&mut neutral, &image, EdgeOptions::default());

        let mut shrunk = base.clone();
        refine_with(
            &mut shrunk,
            &image,
            EdgeOptions {
                shift: -0.6,
                ..EdgeOptions::default()
            },
        );
        let mut grown = base.clone();
        refine_with(
            &mut grown,
            &image,
            EdgeOptions {
                shift: 0.6,
                ..EdgeOptions::default()
            },
        );
        assert!(sum(&shrunk) < sum(&neutral));
        assert!(sum(&grown) > sum(&neutral));

        let mut feathered = base;
        refine_with(
            &mut feathered,
            &image,
            EdgeOptions {
                feather: 0.8,
                ..EdgeOptions::default()
            },
        );
        let mid_count = |c: &Coverage| c.data.iter().filter(|&&v| v > 15 && v < 240).count();
        assert!(mid_count(&feathered) > mid_count(&neutral));
    }

    #[test]
    fn refiner_cache_matches_cold_refine_with() {
        let (image, base) = scene();
        let mut refiner = Refiner::default();
        for opts in [
            EdgeOptions::default(),
            EdgeOptions {
                mode: EdgeMode::Crisp,
                shift: 0.0,
                feather: 0.4,
            },
            EdgeOptions {
                mode: EdgeMode::Crisp,
                shift: 0.0,
                feather: 0.75,
            },
            EdgeOptions {
                mode: EdgeMode::Soft,
                shift: -0.3,
                feather: 0.0,
            },
            EdgeOptions {
                mode: EdgeMode::Soft,
                shift: -0.3,
                feather: 0.5,
            },
        ] {
            let mut cached = base.clone();
            refiner.refine("scene", &image, 1, 0, &mut cached, opts);
            let mut cold = base.clone();
            refine_with(&mut cold, &image, opts);
            assert_eq!(cached, cold, "mismatch for {opts:?}");
        }
    }

    #[test]
    fn sliding_mean_and_van_herk_morph_match_naive_reference() {
        for (w, h, r) in [(17, 13, 3), (7, 5, 4), (5, 7, 10), (1, 1, 2)] {
            let src: Vec<f32> = (0..w * h)
                .map(|i| ((i * 37 + 11) % 101) as f32 / 100.0)
                .collect();
            let got_mean = mean(&src, w, h, r);
            // Reference 2D box mean (separable clamped).
            let mut h_ref = vec![0.0f32; w * h];
            for y in 0..h {
                for x in 0..w {
                    let (a, b) = (x.saturating_sub(r), (x + r + 1).min(w));
                    let s: f64 = (a..b).map(|xx| src[y * w + xx] as f64).sum();
                    h_ref[y * w + x] = (s / (b - a) as f64) as f32;
                }
            }
            for y in 0..h {
                for x in 0..w {
                    let (a, b) = (y.saturating_sub(r), (y + r + 1).min(h));
                    let s: f64 = (a..b).map(|yy| h_ref[yy * w + x] as f64).sum();
                    let want = (s / (b - a) as f64) as f32;
                    assert!(
                        (got_mean[y * w + x] - want).abs() < 1e-5,
                        "mean mismatch at ({x},{y}) for {w}x{h} r={r}: got {} want {want}",
                        got_mean[y * w + x]
                    );
                }
            }

            let mut scratch = BoxScratch::default();
            for erode in [true, false] {
                let got_morph = morph_gray(&src, w, h, r, erode, &mut scratch);
                for y in 0..h {
                    for x in 0..w {
                        let mut best = if erode {
                            f32::INFINITY
                        } else {
                            f32::NEG_INFINITY
                        };
                        for yy in y.saturating_sub(r)..(y + r + 1).min(h) {
                            for xx in x.saturating_sub(r)..(x + r + 1).min(w) {
                                let v = src[yy * w + xx];
                                best = if erode { best.min(v) } else { best.max(v) };
                            }
                        }
                        assert_eq!(
                            got_morph[y * w + x],
                            best,
                            "morph(erode={erode}) mismatch at ({x},{y}) for {w}x{h} r={r}"
                        );
                    }
                }
            }
        }
    }
}
