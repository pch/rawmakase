//! Canonical content digest for compiled extension filters.
//!
//! Any change to the filter interface version, manifest specification, WASM
//! module bytes, or WGSL source bytes produces a distinct 32-byte SHA-256 digest,
//! invalidating preview caches, GPU pipelines, and Library thumbnails automatically.
use rawmakase_extension_protocol::manifest::{
    Filter, FilterParamControl, FilterPassKind, FilterScope, FilterStage, MaskBlend,
};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Bumped whenever host WGSL wrapper, bindings, SDK math helpers, resampling
/// kernels, loop hardening, or WASM ABI changes.
pub const FILTER_INTERFACE_VERSION: u32 = 1;

/// Computes the canonical 32-byte SHA-256 digest of a filter's interface version,
/// manifest specification, raw `.wasm` bytes, and raw `.wgsl` bytes.
pub fn compute_content_digest(
    extension_id: &str,
    filter: &Filter,
    wasm_bytes: &[u8],
    wgsl_bytes: &[u8],
) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"rawmakase-filter-digest-v1\0");
    h.update(FILTER_INTERFACE_VERSION.to_le_bytes());
    write_str(&mut h, extension_id);
    write_str(&mut h, &filter.id);
    h.update([match filter.stage {
        FilterStage::Display => 0,
        FilterStage::Finish => 1,
    }]);
    h.update([match filter.scope {
        FilterScope::Global => 0,
        FilterScope::Mask => 1,
        FilterScope::Both => 2,
    }]);
    h.update([match filter.mask_blend {
        None => 0,
        Some(MaskBlend::Auto) => 1,
        Some(MaskBlend::Kernel) => 2,
    }]);
    h.update([u8::from(filter.hdr)]);
    h.update(filter.params_version.to_le_bytes());

    h.update((filter.buffers.len() as u32).to_le_bytes());
    for buf in &filter.buffers {
        write_str(&mut h, buf);
    }

    let passes = filter.effective_passes();
    h.update((passes.len() as u32).to_le_bytes());
    for pass in &passes {
        write_str(&mut h, &pass.entry);
        h.update([match pass.kind {
            FilterPassKind::Point => 0,
            FilterPassKind::Horizontal => 1,
            FilterPassKind::Vertical => 2,
            FilterPassKind::Neighbourhood => 3,
        }]);
        h.update(pass.reach.to_le_bytes());
        h.update(pass.scale_div.to_le_bytes());
        h.update((pass.inputs.len() as u32).to_le_bytes());
        for inp in &pass.inputs {
            write_str(&mut h, inp);
        }
        write_str(&mut h, &pass.output);
    }

    h.update((filter.params.len() as u32).to_le_bytes());
    for param in &filter.params {
        write_str(&mut h, &param.id);
        match &param.control {
            FilterParamControl::Slider([lo, hi]) => {
                h.update([0]);
                write_f64(&mut h, *lo);
                write_f64(&mut h, *hi);
            }
            FilterParamControl::Number([lo, hi]) => {
                h.update([1]);
                write_f64(&mut h, *lo);
                write_f64(&mut h, *hi);
            }
            FilterParamControl::Angle => h.update([2]),
            FilterParamControl::Toggle => h.update([3]),
            FilterParamControl::Choice(opts) => {
                h.update([4]);
                h.update((opts.len() as u32).to_le_bytes());
                for o in opts {
                    write_str(&mut h, o);
                }
            }
            FilterParamControl::Segmented(opts) => {
                h.update([5]);
                h.update((opts.len() as u32).to_le_bytes());
                for o in opts {
                    write_str(&mut h, o);
                }
            }
            FilterParamControl::Color => h.update([6]),
            FilterParamControl::Curve => h.update([7]),
        }
        write_json_canonical(&mut h, &param.default);
    }

    write_bytes(&mut h, wasm_bytes);
    write_bytes(&mut h, wgsl_bytes);
    h.finalize().into()
}

fn write_str(h: &mut Sha256, s: &str) {
    write_bytes(h, s.as_bytes());
}

fn write_bytes(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_le_bytes());
    h.update(b);
}

fn write_f64(h: &mut Sha256, v: f64) {
    let norm = if v == 0.0 { 0.0f64 } else { v };
    h.update(norm.to_bits().to_le_bytes());
}

fn write_json_canonical(h: &mut Sha256, v: &Value) {
    match v {
        Value::Null => h.update([0]),
        Value::Bool(b) => {
            h.update([1, u8::from(*b)]);
        }
        Value::Number(n) => {
            h.update([2]);
            write_f64(h, n.as_f64().unwrap_or(0.0));
        }
        Value::String(s) => {
            h.update([3]);
            write_str(h, s);
        }
        Value::Array(items) => {
            h.update([4]);
            h.update((items.len() as u32).to_le_bytes());
            for item in items {
                write_json_canonical(h, item);
            }
        }
        Value::Object(map) => {
            h.update([5]);
            h.update((map.len() as u32).to_le_bytes());
            for (k, val) in map {
                write_str(h, k);
                write_json_canonical(h, val);
            }
        }
    }
}
