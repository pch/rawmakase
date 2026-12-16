//! Helpers for writing `[[filter]]` CPU WASM kernels (`api = 5`) that match
//! RAWmakase's GPU WGSL preamble bit-for-bit.
//!
//! All color, math, noise, and curve helpers work identically on native targets
//! (for unit tests) and on `wasm32-unknown-unknown` with zero host imports.

/// Current CPU WASM filter ABI version exported by `rawmakase_filter_abi()`.
pub const ABI_VERSION: u32 = 1;

/// Per-pass immutable execution context matching WGSL's `FilterCtx` uniform
/// layout byte-for-byte.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FilterCtx {
    /// Top-left coordinate of this pass buffer at this pass's grid scale.
    pub origin: [u32; 2],
    /// Width and height of this pass's input/output buffers.
    pub buf_size: [u32; 2],
    /// Full-photo dimensions at this pass's grid scale.
    pub full_size: [u32; 2],
    /// Original unscaled photo dimensions.
    pub photo_size: [u32; 2],
    /// Effective pixel scale of this pass (`render_scale / eff_div`).
    pub scale: f32,
    /// Active render scale (`1.0` at 100% / export, `< 1.0` at Fit).
    pub render_scale: f32,
    /// Nominal scale of this pass (`1.0 / scale_div`).
    pub nominal_scale: f32,
    /// Clamped horizontal reach for this pass at the active render scale.
    pub reach_x: u32,
    /// Clamped vertical reach for this pass at the active render scale.
    pub reach_y: u32,
    /// Deterministic per-instance seed.
    pub seed: u32,
    /// `1` when rendering an HDR master, `0` for SDR.
    pub is_hdr: u32,
    /// `1` when running inside a mask group, `0` for global filters.
    pub is_masked: u32,
    /// Owning mask's Amount (`0.0..=2.0`, `1.0` for global).
    pub mask_amount: f32,
    /// Zero-based pass index within the filter's pass list.
    pub pass_index: u32,
    /// Filter index within the active stage.
    pub filter_index: u32,
    /// Struct padding for 16-byte alignment with WGSL `var<uniform>`.
    pub _pad: u32,
}

const _: () = assert!(std::mem::size_of::<FilterCtx>() == 80);

/// Clamps `(px + clamp(dx, -reach_x, reach_x), py + clamp(dy, -reach_y, reach_y))`
/// to `[0, buf_size - 1]` and returns its linear pixel index.
#[inline]
pub fn clamped_index(ctx: &FilterCtx, px: i32, py: i32, dx: i32, dy: i32) -> usize {
    let rx = ctx.reach_x as i32;
    let ry = ctx.reach_y as i32;
    let max_x = (ctx.buf_size[0] as i32 - 1).max(0);
    let max_y = (ctx.buf_size[1] as i32 - 1).max(0);
    let cx = (px + dx.clamp(-rx, rx)).clamp(0, max_x) as usize;
    let cy = (py + dy.clamp(-ry, ry)).clamp(0, max_y) as usize;
    cy * ctx.buf_size[0] as usize + cx
}

/// Samples an RGBA `f32` input buffer with edge clamping and pass-reach clamping.
#[inline]
pub fn sample_clamped(
    buf: &[[f32; 4]],
    ctx: &FilterCtx,
    px: i32,
    py: i32,
    dx: i32,
    dy: i32,
) -> [f32; 4] {
    buf[clamped_index(ctx, px, py, dx, dy)]
}

/// Samples the optional mask buffer (`0.0..=1.0`) with edge clamping and pass-reach
/// clamping; returns `1.0` when `ctx.is_masked == 0` or `mask` is `None`.
#[inline]
pub fn sample_mask_clamped(
    mask: Option<&[f32]>,
    ctx: &FilterCtx,
    px: i32,
    py: i32,
    dx: i32,
    dy: i32,
) -> f32 {
    if ctx.is_masked == 0 {
        return 1.0;
    }
    match mask {
        Some(m) => m[clamped_index(ctx, px, py, dx, dy)],
        None => 1.0,
    }
}

#[inline]
fn cbrt_signed(x: f32) -> f32 {
    let ax = x.abs();
    let c = ax.max(0.0).powf(1.0 / 3.0);
    if x >= 0.0 { c } else { -c }
}

/// Converts linear Rec. 2020 D65 RGB to Oklab `[L, a, b]`, matching WGSL `rec2020_to_oklab`.
#[inline]
#[allow(clippy::excessive_precision)]
pub fn rec2020_to_oklab(c: [f32; 3]) -> [f32; 3] {
    let l = 0.61675970 * c[0] + 0.36018802 * c[1] + 0.02305228 * c[2];
    let m = 0.26513168 * c[0] + 0.63585156 * c[1] + 0.09901676 * c[2];
    let s = 0.10012792 * c[0] + 0.20387839 * c[1] + 0.69599369 * c[2];
    let l_ = cbrt_signed(l);
    let m_ = cbrt_signed(m);
    let s_ = cbrt_signed(s);
    [
        0.21045426 * l_ + 0.7936178 * m_ - 0.004072047 * s_,
        1.9779985 * l_ - 2.4285922 * m_ + 0.4505937 * s_,
        0.025904037 * l_ + 0.78277177 * m_ - 0.80867577 * s_,
    ]
}

/// Converts Oklab `[L, a, b]` to linear Rec. 2020 D65 RGB, matching WGSL `oklab_to_rec2020`.
#[inline]
#[allow(clippy::excessive_precision)]
pub fn oklab_to_rec2020(lab: [f32; 3]) -> [f32; 3] {
    let l_ = lab[0] + 0.39633778 * lab[1] + 0.21580376 * lab[2];
    let m_ = lab[0] - 0.105561346 * lab[1] - 0.06385417 * lab[2];
    let s_ = lab[0] - 0.08948418 * lab[1] - 1.2914855 * lab[2];
    let l = l_ * l_ * l_;
    let m = m_ * m_ * m_;
    let s = s_ * s_ * s_;
    [
        2.13984496 * l - 1.24627362 * m + 0.10642865 * s,
        -0.88467004 * l + 2.16310670 * m - 0.27843666 * s,
        -0.04869746 * l - 0.45434884 * m + 1.50304630 * s,
    ]
}

/// Converts linear Rec. 2020 D65 RGB to linear sRGB, matching WGSL `rec2020_to_srgb`.
#[inline]
#[allow(clippy::excessive_precision)]
pub fn rec2020_to_srgb(c: [f32; 3]) -> [f32; 3] {
    [
        1.660491002 * c[0] - 0.587641139 * c[1] - 0.072849863 * c[2],
        -0.124550475 * c[0] + 1.132899897 * c[1] - 0.008349423 * c[2],
        -0.018150763 * c[0] - 0.100578898 * c[1] + 1.118729661 * c[2],
    ]
}

/// Converts linear sRGB to linear Rec. 2020 D65 RGB, matching WGSL `srgb_to_rec2020`.
#[inline]
#[allow(clippy::excessive_precision)]
pub fn srgb_to_rec2020(c: [f32; 3]) -> [f32; 3] {
    [
        0.627403896 * c[0] + 0.329283038 * c[1] + 0.043313066 * c[2],
        0.069097289 * c[0] + 0.919540395 * c[1] + 0.011362316 * c[2],
        0.016391439 * c[0] + 0.088013308 * c[1] + 0.895595253 * c[2],
    ]
}

/// Relative luminance of linear Rec. 2020 D65 RGB, matching WGSL `rec2020_luminance`.
#[inline]
#[allow(clippy::excessive_precision)]
pub fn rec2020_luminance(c: [f32; 3]) -> f32 {
    0.262700212 * c[0] + 0.677998072 * c[1] + 0.059301716 * c[2]
}

/// Signed/extended sRGB OETF (linear -> encoded), matching WGSL `srgb_encode`.
#[inline]
pub fn srgb_encode(x: f32) -> f32 {
    let a = x.abs();
    let e = if a <= 0.0031308 {
        12.92 * a
    } else {
        1.055 * a.max(0.0).powf(1.0 / 2.4) - 0.055
    };
    if x >= 0.0 { e } else { -e }
}

/// Signed/extended sRGB EOTF (encoded -> linear), matching WGSL `srgb_decode`.
#[inline]
pub fn srgb_decode(x: f32) -> f32 {
    let a = x.abs();
    let d = if a <= 0.04045 {
        a / 12.92
    } else {
        ((a + 0.055) / 1.055).powf(2.4)
    };
    if x >= 0.0 { d } else { -d }
}

/// Deterministic integer hash matching WGSL `hash_u32`.
#[inline]
pub fn hash_u32(x: u32, y: u32, seed: u32) -> u32 {
    let mut h = x
        .wrapping_mul(374_761_393)
        .wrapping_add(y.wrapping_mul(668_265_263))
        .wrapping_add(seed.wrapping_mul(2_147_483_647));
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    h ^ (h >> 16)
}

/// Deterministic uniform value noise in `[0.0, 1.0)`, matching WGSL `value_noise`.
#[inline]
pub fn value_noise(x: u32, y: u32, seed: u32) -> f32 {
    (hash_u32(x, y, seed) as f32) * (1.0 / 4_294_967_296.0)
}

/// Unnormalized Gaussian weight matching WGSL `gaussian_weight`.
#[inline]
pub fn gaussian_weight(d: f32, sigma: f32) -> f32 {
    let s = sigma.max(0.5);
    (-0.5 * (d * d) / (s * s)).exp()
}

/// Linearly interpolates a 256-sample monotone curve LUT, matching WGSL `sample_curve`.
#[inline]
pub fn sample_curve(lut: &[f32; 256], x: f32) -> f32 {
    let pos = x.clamp(0.0, 1.0) * 255.0;
    let i0 = (pos.floor() as usize).min(255);
    let i1 = (i0 + 1).min(255);
    let f = pos - i0 as f32;
    lut[i0] * (1.0 - f) + lut[i1] * f
}

/// Linear interpolation `a * (1 - t) + b * t`, matching WGSL `mix`.
#[inline]
pub fn mix(a: f32, b: f32, t: f32) -> f32 {
    a * (1.0 - t) + b * t
}

/// Allocates `bytes` with `align` inside WASM linear memory (used by the ABI `alloc` export).
///
/// # Safety
/// Returns a raw pointer allocated by the global allocator, which must later be freed
/// via [`dealloc_bytes`] with the exact same `bytes` and `align`.
pub unsafe fn alloc_bytes(bytes: u32, align: u32) -> u32 {
    let size = (bytes as usize).max(1);
    let align = (align as usize).next_power_of_two().max(1);
    let Ok(layout) = std::alloc::Layout::from_size_align(size, align) else {
        return 0;
    };
    // SAFETY: layout has non-zero size and power-of-two alignment.
    let ptr = unsafe { std::alloc::alloc(layout) };
    ptr as usize as u32
}

/// Frees memory previously allocated by [`alloc_bytes`].
///
/// # Safety
/// `ptr` must have been returned by [`alloc_bytes`] with the same `bytes` and `align`.
pub unsafe fn dealloc_bytes(ptr: u32, bytes: u32, align: u32) {
    if ptr == 0 {
        return;
    }
    let size = (bytes as usize).max(1);
    let align = (align as usize).next_power_of_two().max(1);
    if let Ok(layout) = std::alloc::Layout::from_size_align(size, align) {
        // SAFETY: caller guarantees ptr/layout match a live allocation from alloc_bytes.
        unsafe { std::alloc::dealloc(ptr as usize as *mut u8, layout) };
    }
}

/// Exports the RAWmakase CPU WASM filter ABI v1 (`rawmakase_filter_abi`, `alloc`,
/// `dealloc`, `apply_pass`) delegating pass execution to a safe Rust function:
///
/// ```ignore
/// fn run_pass(
///     pass_index: u32,
///     ctx: &FilterCtx,
///     params: &MyParams,
///     in0: &[[f32; 4]],
///     in1: Option<&[[f32; 4]]>,
///     in2: Option<&[[f32; 4]]>,
///     mask: Option<&[f32]>,
///     out: &mut [[f32; 4]],
/// ) -> i32
/// ```
#[macro_export]
macro_rules! export_filter {
    ($params_ty:ty, $apply_fn:path) => {
        #[cfg(target_arch = "wasm32")]
        #[unsafe(no_mangle)]
        pub extern "C" fn rawmakase_filter_abi() -> u32 {
            $crate::filter::ABI_VERSION
        }

        #[cfg(target_arch = "wasm32")]
        #[unsafe(no_mangle)]
        pub extern "C" fn alloc(bytes: u32, align: u32) -> u32 {
            // SAFETY: delegates to global allocator wrapper for host-managed buffers.
            unsafe { $crate::filter::alloc_bytes(bytes, align) }
        }

        #[cfg(target_arch = "wasm32")]
        #[unsafe(no_mangle)]
        pub extern "C" fn dealloc(ptr: u32, bytes: u32, align: u32) {
            // SAFETY: host frees exact ptr/bytes/align allocated via `alloc`.
            unsafe { $crate::filter::dealloc_bytes(ptr, bytes, align) }
        }

        #[cfg(target_arch = "wasm32")]
        #[unsafe(no_mangle)]
        pub extern "C" fn apply_pass(
            pass_index: u32,
            ctx_ptr: u32,
            params_ptr: u32,
            in0_ptr: u32,
            in1_ptr: u32,
            in2_ptr: u32,
            mask_ptr: u32,
            out_ptr: u32,
        ) -> i32 {
            if ctx_ptr == 0 || params_ptr == 0 || in0_ptr == 0 || out_ptr == 0 {
                return -1;
            }
            // SAFETY: RAWmakase host allocates properly aligned, sized buffers for every pointer.
            unsafe {
                let ctx = &*(ctx_ptr as usize as *const $crate::filter::FilterCtx);
                let params = &*(params_ptr as usize as *const $params_ty);
                let len = (ctx.buf_size[0] as usize).saturating_mul(ctx.buf_size[1] as usize);
                let in0 = core::slice::from_raw_parts(in0_ptr as usize as *const [f32; 4], len);
                let in1 = (in1_ptr != 0)
                    .then(|| core::slice::from_raw_parts(in1_ptr as usize as *const [f32; 4], len));
                let in2 = (in2_ptr != 0)
                    .then(|| core::slice::from_raw_parts(in2_ptr as usize as *const [f32; 4], len));
                let mask = (mask_ptr != 0)
                    .then(|| core::slice::from_raw_parts(mask_ptr as usize as *const f32, len));
                let out = core::slice::from_raw_parts_mut(out_ptr as usize as *mut [f32; 4], len);
                $apply_fn(pass_index, ctx, params, in0, in1, in2, mask, out)
            }
        }

        // Keep `$params_ty` and `$apply_fn` type-checked on host targets (`cargo test`)
        // without emitting 32-bit pointer casts or C symbols into native binaries.
        #[cfg(not(target_arch = "wasm32"))]
        const _: fn(
            u32,
            &$crate::filter::FilterCtx,
            &$params_ty,
            &[[f32; 4]],
            Option<&[[f32; 4]]>,
            Option<&[[f32; 4]]>,
            Option<&[f32]>,
            &mut [[f32; 4]],
        ) -> i32 = $apply_fn;
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_helpers_round_trip() {
        let samples = [
            [0.18, 0.18, 0.18],
            [0.85, 0.22, 0.10],
            [0.05, 0.72, 0.44],
            [1.60, 0.90, 0.30], // HDR > 1.0
        ];
        for c in samples {
            let lab = rec2020_to_oklab(c);
            let back = oklab_to_rec2020(lab);
            for i in 0..3 {
                assert!(
                    (c[i] - back[i]).abs() < 1e-4,
                    "{c:?} -> {lab:?} -> {back:?}"
                );
            }
            let srgb = rec2020_to_srgb(c);
            let back2 = srgb_to_rec2020(srgb);
            for i in 0..3 {
                assert!(
                    (c[i] - back2[i]).abs() < 1e-4,
                    "{c:?} -> {srgb:?} -> {back2:?}"
                );
            }
        }
        assert!((srgb_decode(srgb_encode(-0.25)) + 0.25).abs() < 1e-5);
        assert!((srgb_decode(srgb_encode(1.5)) - 1.5).abs() < 1e-5);
    }

    #[test]
    fn noise_and_curve_are_deterministic() {
        assert_eq!(hash_u32(13, 29, 42), hash_u32(13, 29, 42));
        let n = value_noise(13, 29, 42);
        assert!((0.0..1.0).contains(&n));
        let mut lut = [0.0f32; 256];
        for (i, slot) in lut.iter_mut().enumerate() {
            *slot = i as f32 / 255.0;
        }
        assert!((sample_curve(&lut, 0.37) - 0.37).abs() < 1e-5);
        assert!((gaussian_weight(0.0, 2.0) - 1.0).abs() < 1e-6);
    }
}
