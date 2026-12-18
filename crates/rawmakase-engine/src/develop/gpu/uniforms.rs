//! The uniform parameter blocks of `present.wgsl` and `finish.wgsl`, declared once
//! in Rust with the shader's field names. A test parses each shader with naga and
//! checks that its `Params` struct has the same fields at the same offsets, so a
//! field added, moved or retyped on one side fails CI without a GPU.

/// A `#[repr(C)]` plain-old-data struct whose field names, types and byte offsets
/// are listed in `FIELDS`, for comparison with the shader's declaration.
macro_rules! uniform {
    ($(#[$meta:meta])* $name:ident { $($(#[$field_meta:meta])* $field:ident: $ty:ty),* $(,)? }) => {
        $(#[$meta])*
        #[repr(C)]
        #[derive(Clone, Copy, Debug, Default, bytemuck::Pod, bytemuck::Zeroable)]
        pub(crate) struct $name {
            $($(#[$field_meta])* pub(crate) $field: $ty),*
        }
        impl $name {
            /// Every field's name, type and byte offset, in declaration order.
            #[cfg(test)]
            pub(crate) const FIELDS: &[(&str, &str, usize)] = &[$((
                stringify!($field),
                stringify!($ty),
                std::mem::offset_of!($name, $field),
            )),*];
        }
    };
}

uniform! {
    /// `Params` in `finish.wgsl`: sharpening and Lanczos resampling of a preview.
    FinishParams {
        width: u32,
        height: u32,
        out_width: u32,
        out_height: u32,
        radius: u32,
        x_stride: u32,
        y_stride: u32,
        y_offset: u32,
        amount: f32,
        threshold: f32,
        halo: f32,
        dark: f32,
    }
}

uniform! {
    /// `Params` in `present.wgsl`: sharpening, effects, the clipping overlay and
    /// the monitor profile of the preview drawn on screen.
    PresentParams {
        /// Developed buffer size, and the rectangle of it that is shown.
        width: u32,
        height: u32,
        crop_x: u32,
        crop_y: u32,
        crop_w: u32,
        crop_h: u32,
        radius: u32,
        sharpen: u32,
        amount: f32,
        threshold: f32,
        clipping: u32,
        lut_size: u32,
        /// Output pixel of the buffer's first pixel, and the whole output's size.
        origin_x: u32,
        origin_y: u32,
        full_w: u32,
        full_h: u32,
        scale: f32,
        /// `effects::GrainField`.
        grain: f32,
        grain_cell: f32,
        grain_coarse: f32,
        grain_seed: u32,
        /// `effects::PostCropVignette`; a zero amount has no vignette.
        vignette: f32,
        vignette_style: u32,
        vignette_highlights: f32,
        vignette_scale_x: f32,
        vignette_scale_y: f32,
        vignette_power: f32,
        vignette_midpoint: f32,
        vignette_feather: f32,
        effects: u32,
        count: u32,
        halo: f32,
        dark: f32,
        grain_fine: f32,
        /// `OutputSpace` code of the developed pixels: 0 sRGB, 2 ProPhoto.
        output_space: u32,
        /// A threshold view in place of the photo: 0 none, 1 the highlights', 2 the
        /// shadows' ([`crate::develop::threshold::view`]).
        view: u32,
        /// [`crate::rendered::ClipSide::romm_cutoff`] of that view's side.
        view_cutoff: f32,
        /// 1 writes the clean sRGB photo (before the monitor profile and clipping overlay)
        /// into `plain_out` during the same `present` pass.
        write_plain: u32,
        pad6: u32,
        pad7: u32,
        /// 1 when `judged` holds the photo's ProPhoto render, which the histogram and
        /// the clipping overlay judge in Melissa RGB ([`crate::rendered::Judged`]).
        judge: u32,
        /// [`crate::rendered::ClipSide::romm_cutoff`] of the highlights and the
        /// shadows: the histogram's clipped counts and the overlay judge against them.
        high_cutoff: f32,
        low_cutoff: f32,
        pad8: u32,
    }
}

uniform! {
    /// `Params` in `present_hdr.wgsl`: an HDR master's preview finishing.
    HdrPresentParams {
        /// Developed buffer size, and the rectangle of it that is shown.
        width: u32,
        height: u32,
        crop_x: u32,
        crop_y: u32,
        crop_w: u32,
        crop_h: u32,
        radius: u32,
        sharpen: u32,
        amount: f32,
        threshold: f32,
        halo: f32,
        dark: f32,
        /// The HDR limit's peak and the display's headroom, over graphics white.
        peak: f32,
        headroom: f32,
        /// 1 writes the master, after the limit, back into the developed pixels
        /// instead of the window's texture ([`super::Processor::master_hdr`]).
        master: u32,
        /// 1 or 2 presents the highlights' or the shadows' threshold view of the
        /// master instead ([`super::Processor::present_hdr_view`]), judged by `judge`.
        view: u32,
        /// Linear ProPhoto to linear sRGB primaries, row by row.
        m00: f32,
        m01: f32,
        m02: f32,
        m10: f32,
        m11: f32,
        m12: f32,
        m20: f32,
        m21: f32,
        m22: f32,
        /// [`crate::rendered::HIGHLIGHT_CLIP`] times the peak, at or above which light
        /// shows as beyond the headroom ([`crate::develop::threshold::view_hdr`]).
        beyond_at: f32,
        /// The largest linear channel value counted as crushed in Melissa RGB, for
        /// both the shadows' threshold view and the clipping warning.
        crushed_at: f32,
        /// The display headroom the view and the marks judge light by
        /// ([`crate::develop::HdrThreshold`], [`crate::develop::HdrMarks`]).
        judge: f32,
        /// 1 colors light by its stop, as Visualize HDR does.
        visualize: u32,
        /// The clipping warning drawn into the window's master: 1 its light, 2 its
        /// shadows ([`crate::rendered::hdr_clipping_mark`]).
        marks: u32,
        /// The view's colors as `unpack4x8unorm` reads them ([`pack_color`]):
        /// [`crate::rendered::HdrLight`]'s, then [`crate::rendered::HDR_STOP_COLORS`].
        within: u32,
        beyond: u32,
        stop0: u32,
        stop1: u32,
        stop2: u32,
        stop3: u32,
        /// [`crate::rendered::ClipOverlay::SHADOW_COLOR`], packed.
        shadow: u32,
        pad1: u32,
        pad2: u32,
        pad3: u32,
    }
}

/// An encoded sRGB color, opaque, packed as WGSL's `unpack4x8unorm` reads it.
pub(crate) fn pack_color([r, g, b]: [u8; 3]) -> u32 {
    u32::from_le_bytes([r, g, b, 255])
}

uniform! {
    /// `Params` in `export_finish.wgsl`: OutputSpace-aware export sharpening,
    /// spatial effects, Lanczos3 resizing, and direct rgb8/rgb16 packing.
    ExportFinishParams {
        width: u32,
        height: u32,
        crop_y: u32,
        crop_h: u32,
        out_width: u32,
        out_height: u32,
        out_y0: u32,
        origin_y: u32,
        full_w: u32,
        full_h: u32,
        output_space: u32,
        resize: u32,
        radius: u32,
        amount: f32,
        threshold: f32,
        halo: f32,
        dark: f32,
        x_offset: u32,
        x_stride: u32,
        y_offset: u32,
        y_stride: u32,
        pack_src_offset: u32,
        pack_groups_x: u32,
        scale: f32,
        grain: f32,
        grain_cell: f32,
        grain_coarse: f32,
        grain_fine: f32,
        grain_seed: u32,
        vignette: f32,
        vignette_style: u32,
        vignette_highlights: f32,
        vignette_scale_x: f32,
        vignette_scale_y: f32,
        vignette_power: f32,
        vignette_midpoint: f32,
        vignette_feather: f32,
        /// HDR master peak (`HdrLimit::peak`) for `roll_off`, unused for SDR.
        hdr_peak: f32,
        /// Non-zero when `hdr_finish_master` decodes sRGB-curve values back to linear.
        hdr_decode: u32,
        pad2: u32,
        /// Expanded output band height including post-resize output-sharpening halo.
        out_comp_height: u32,
        /// First valid output row inside the expanded output band (`oy0 - oy_comp0`).
        out_crop_y: u32,
        /// Offset into `weights` for post-resize output sharpening Gaussian taps.
        out_sharp_offset: u32,
        /// Gaussian radius (in output pixels) of post-resize output sharpening.
        out_sharp_radius: u32,
        /// Post-resize output sharpening parameters (`OutputSharpenParams`).
        out_sharp_amount: f32,
        out_sharp_threshold: f32,
        out_sharp_halo: f32,
        out_sharp_dark: f32,
    }
}

uniform! {
    /// `Params` in `pyramid.wgsl`: shared GPU Laplacian pyramid passes for Color NR,
    /// Luminance NR, Texture, and crop-clamped measurement box reduction.
    PyramidParams {
        src_w: u32,
        src_h: u32,
        dst_w: u32,
        dst_h: u32,
        aux0: u32,
        aux1: u32,
        aux2: u32,
        aux3: u32,
        f0: f32,
        f1: f32,
        f2: f32,
        f3: f32,
    }
}

uniform! {
    /// `Params` in `local_laplacian.wgsl`: batched local Laplacian filter passes for
    /// [`crate::develop::local_tone::MapBase`].
    LocalLaplacianParams {
        src_w: u32,
        src_h: u32,
        dst_w: u32,
        dst_h: u32,
        src_off: u32,
        dst_off: u32,
        src_stride: u32,
        dst_stride: u32,
        aux_off: u32,
        count: u32,
        sym: u32,
        pad0: u32,
        first: f32,
        step: f32,
        inv_step: f32,
        neg_half_inv_sigma2: f32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wgpu::naga::{Scalar, ScalarKind, TypeInner, front::wgsl};

    /// Each member of the struct `Params` in `source`, by name, Rust type name and
    /// byte offset, and the struct's size.
    fn shader_params(source: &str) -> (Vec<(String, String, usize)>, usize) {
        let module = wgsl::parse_str(source).expect("valid WGSL");
        let (_, params) = module
            .types
            .iter()
            .find(|(_, t)| t.name.as_deref() == Some("Params"))
            .expect("a Params struct");
        let TypeInner::Struct { members, span } = &params.inner else {
            panic!("Params is a struct");
        };
        let rust_type = |ty| match module.types[ty].inner {
            TypeInner::Scalar(Scalar {
                kind: ScalarKind::Uint,
                width: 4,
            }) => "u32",
            TypeInner::Scalar(Scalar {
                kind: ScalarKind::Float,
                width: 4,
            }) => "f32",
            ref other => panic!("no Rust type for {other:?}"),
        };
        let members = members
            .iter()
            .map(|m| {
                let name = m.name.clone().unwrap_or_default();
                (name, rust_type(m.ty).to_string(), m.offset as usize)
            })
            .collect();
        (members, *span as usize)
    }

    fn rust_fields(fields: &[(&str, &str, usize)]) -> Vec<(String, String, usize)> {
        fields
            .iter()
            .map(|(name, ty, offset)| ((*name).into(), (*ty).into(), *offset))
            .collect()
    }

    #[test]
    fn present_params_match_the_shader() {
        let source =
            crate::develop::effects::PostCropVignette::wgsl_tone() + include_str!("present.wgsl");
        let (members, size) = shader_params(&source);
        assert_eq!(members, rust_fields(PresentParams::FIELDS));
        assert_eq!(size, std::mem::size_of::<PresentParams>());
    }

    /// WGSL assumes finite math: a constant expression that is NaN or infinite is a
    /// shader-creation error on a validator that enforces it (Dawn), though Naga
    /// accepts it, so the HDR present pass writes no such constant.
    #[test]
    fn the_hdr_present_pass_holds_no_constant_nan_or_infinity() {
        let source = include_str!("present_hdr.wgsl").to_lowercase();
        for pattern in [
            "bitcast<f32>(0x7f",
            "bitcast<f32>(0xff",
            "0.0 / 0.0",
            "1.0 / 0.0",
        ] {
            assert!(!source.contains(pattern), "{pattern}");
        }
    }
    #[test]
    fn hdr_present_params_match_the_shader() {
        let (members, size) = shader_params(include_str!("present_hdr.wgsl"));
        assert_eq!(members, rust_fields(HdrPresentParams::FIELDS));
        assert_eq!(size, std::mem::size_of::<HdrPresentParams>());
    }

    #[test]
    fn finish_params_match_the_shader() {
        let (members, size) = shader_params(include_str!("finish.wgsl"));
        assert_eq!(members, rust_fields(FinishParams::FIELDS));
        assert_eq!(size, std::mem::size_of::<FinishParams>());
    }

    #[test]
    fn export_finish_params_match_the_shader() {
        let source = crate::develop::effects::PostCropVignette::wgsl_tone()
            + include_str!("export_finish.wgsl");
        let (members, size) = shader_params(&source);
        assert_eq!(members, rust_fields(ExportFinishParams::FIELDS));
        assert_eq!(size, std::mem::size_of::<ExportFinishParams>());
        assert_eq!(size % 16, 0);
    }

    #[test]
    fn pyramid_params_match_the_shader() {
        let (members, size) = shader_params(include_str!("pyramid.wgsl"));
        assert_eq!(members, rust_fields(PyramidParams::FIELDS));
        assert_eq!(size, std::mem::size_of::<PyramidParams>());
        assert_eq!(size % 16, 0);
    }

    #[test]
    fn local_laplacian_params_match_the_shader() {
        let (members, size) = shader_params(include_str!("local_laplacian.wgsl"));
        assert_eq!(members, rust_fields(LocalLaplacianParams::FIELDS));
        assert_eq!(size, std::mem::size_of::<LocalLaplacianParams>());
        assert_eq!(size % 16, 0);
    }
}
