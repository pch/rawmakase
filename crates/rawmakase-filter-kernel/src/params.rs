//! Parameter validation, monotonic curve LUT evaluation, WGSL `struct Params`
//! generation, and std430 binary packing shared by WASM and WGSL kernels.
use anyhow::{Result, bail, ensure};
use rawmakase_extension_protocol::manifest::{
    Filter, FilterParam, FilterParamControl, parse_curve_points,
};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt::Write;

/// Number of samples in each evaluated `curve` parameter LUT (`array<f32, 256>`).
pub const CURVE_LUT_LEN: usize = 256;

/// Result of resolving and packing a filter's parameters into the std430 ABI buffer.
#[derive(Clone, Debug)]
pub struct PackedParams {
    /// std430-aligned binary payload passed to both WASM `apply_pass` and WGSL `@binding(1)`.
    pub bytes: Vec<u8>,
    /// Effective parameter map (manifest defaults filled in for omitted keys;
    /// unknown keys from newer/older versions preserved untouched).
    pub effective: BTreeMap<String, Value>,
}

/// Generates the WGSL `struct Params { ... }` declaration matching the exact
/// std430 layout produced by [`pack_params`].
pub fn wgsl_params_struct(filter: &Filter) -> String {
    if filter.params.is_empty() {
        return "struct Params {\n    _dummy: vec4<u32>,\n}\n".into();
    }
    let mut out = String::from("struct Params {\n");
    for param in &filter.params {
        let field = param.id.replace('-', "_");
        let ty = match &param.control {
            FilterParamControl::Slider(_)
            | FilterParamControl::Number(_)
            | FilterParamControl::Angle => "f32",
            FilterParamControl::Toggle
            | FilterParamControl::Choice(_)
            | FilterParamControl::Segmented(_) => "u32",
            FilterParamControl::Color => "vec4<f32>",
            FilterParamControl::Curve => "array<f32, 256>",
        };
        let _ = writeln!(out, "    {field}: {ty},");
    }
    out.push_str("}\n");
    out
}

/// Validates `saved` parameter values against `filter.params`, fills missing keys
/// with manifest defaults (preserving any unknown keys in `effective`), and packs
/// the exact std430 binary buffer shared by CPU WASM and GPU WGSL.
pub fn pack_params(filter: &Filter, saved: &BTreeMap<String, Value>) -> Result<PackedParams> {
    let mut effective = saved.clone();
    let mut buf = Vec::<u8>::new();
    let mut max_align = 16usize;

    if filter.params.is_empty() {
        buf.resize(16, 0);
        return Ok(PackedParams {
            bytes: buf,
            effective,
        });
    }

    for param in &filter.params {
        let val = match saved.get(&param.id) {
            Some(v) => {
                ensure!(
                    param.control.accepts(v),
                    "filter {} param {:?}: value {v} does not fit control",
                    filter.id,
                    param.id
                );
                v
            }
            None => {
                effective.insert(param.id.clone(), param.default.clone());
                &param.default
            }
        };
        pack_one_param(param, val, &mut buf, &mut max_align)?;
    }

    // Pad total struct size to a multiple of `max_align` (at least 16 bytes for GPU binding).
    align_buf(&mut buf, max_align);
    if buf.len() < 16 {
        buf.resize(16, 0);
    }

    Ok(PackedParams {
        bytes: buf,
        effective,
    })
}

/// Validates that `migrated` is a JSON object whose known parameter keys conform
/// to `filter.params` and whose unknown keys satisfy recipe persistence limits
/// (used for atomic `migrate_params` validation).
pub fn validate_migrated_params(filter: &Filter, migrated: &BTreeMap<String, Value>) -> Result<()> {
    const MAX_JSON_DEPTH: usize = 8;
    const MAX_PARAMS_BYTES: usize = 64 * 1024;
    fn check_value(v: &Value, depth: usize) -> Result<()> {
        ensure!(
            depth <= MAX_JSON_DEPTH,
            "migrated parameter nesting too deep"
        );
        match v {
            Value::Null | Value::Bool(_) | Value::String(_) => Ok(()),
            Value::Number(n) => {
                ensure!(
                    n.as_f64().is_some_and(f64::is_finite),
                    "migrated parameter contains non-finite number"
                );
                Ok(())
            }
            Value::Array(arr) => {
                for item in arr {
                    check_value(item, depth + 1)?;
                }
                Ok(())
            }
            Value::Object(map) => {
                for val in map.values() {
                    check_value(val, depth + 1)?;
                }
                Ok(())
            }
        }
    }

    for (k, v) in migrated {
        ensure!(
            !k.is_empty() && k.len() <= 128 && !k.chars().any(char::is_control),
            "migrated parameter key {k:?} is invalid"
        );
        check_value(v, 0)?;
    }
    let bytes = serde_json::to_vec(migrated)?;
    ensure!(
        bytes.len() <= MAX_PARAMS_BYTES,
        "migrated parameters exceed {} bytes",
        MAX_PARAMS_BYTES
    );

    for param in &filter.params {
        if let Some(v) = migrated.get(&param.id) {
            ensure!(
                param.control.accepts(v),
                "migrated param {:?} value {v} is invalid for filter {}",
                param.id,
                filter.id
            );
        }
    }
    Ok(())
}

fn align_buf(buf: &mut Vec<u8>, align: usize) {
    let rem = buf.len() % align;
    if rem != 0 {
        buf.resize(buf.len() + (align - rem), 0);
    }
}

fn pack_one_param(
    param: &FilterParam,
    val: &Value,
    buf: &mut Vec<u8>,
    max_align: &mut usize,
) -> Result<()> {
    match &param.control {
        FilterParamControl::Slider(_)
        | FilterParamControl::Number(_)
        | FilterParamControl::Angle => {
            align_buf(buf, 4);
            let f = val
                .as_f64()
                .ok_or_else(|| anyhow::anyhow!("expected number for {}", param.id))?
                as f32;
            ensure!(f.is_finite(), "parameter {} overflows f32", param.id);
            buf.extend_from_slice(&f.to_le_bytes());
        }
        FilterParamControl::Toggle => {
            align_buf(buf, 4);
            let b = val
                .as_bool()
                .ok_or_else(|| anyhow::anyhow!("expected bool for {}", param.id))?;
            buf.extend_from_slice(&u32::from(b).to_le_bytes());
        }
        FilterParamControl::Choice(opts) | FilterParamControl::Segmented(opts) => {
            align_buf(buf, 4);
            let s = val
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("expected string for {}", param.id))?;
            let idx = opts
                .iter()
                .position(|o| o == s)
                .ok_or_else(|| anyhow::anyhow!("unknown option {s:?} for {}", param.id))?;
            buf.extend_from_slice(&(idx as u32).to_le_bytes());
        }
        FilterParamControl::Color => {
            *max_align = (*max_align).max(16);
            align_buf(buf, 16);
            let arr = val
                .as_array()
                .ok_or_else(|| anyhow::anyhow!("expected [r, g, b] for {}", param.id))?;
            if arr.len() != 3 {
                bail!("expected 3 floats for color {}", param.id);
            }
            for ch in arr {
                let f = ch
                    .as_f64()
                    .ok_or_else(|| anyhow::anyhow!("expected float in color {}", param.id))?
                    as f32;
                buf.extend_from_slice(&f.to_le_bytes());
            }
            buf.extend_from_slice(&1.0f32.to_le_bytes());
        }
        FilterParamControl::Curve => {
            align_buf(buf, 4);
            let pts = parse_curve_points(val)
                .ok_or_else(|| anyhow::anyhow!("invalid curve points for {}", param.id))?;
            let lut = evaluate_monotonic_curve(&pts);
            for sample in lut {
                buf.extend_from_slice(&sample.to_le_bytes());
            }
        }
    }
    Ok(())
}

/// Evaluates sorted `[x, y]` control points in `[0, 1]^2` into a 256-sample
/// Fritsch-Carlson monotone cubic Hermite LUT clamped to `[0, 1]`.
pub fn evaluate_monotonic_curve(pts: &[[f32; 2]]) -> [f32; CURVE_LUT_LEN] {
    let n = pts.len();
    if n < 2 {
        return std::array::from_fn(|i| i as f32 / (CURVE_LUT_LEN - 1) as f32);
    }
    // Secant slopes
    let mut dx = vec![0.0f32; n - 1];
    let mut delta = vec![0.0f32; n - 1];
    for i in 0..n - 1 {
        dx[i] = (pts[i + 1][0] - pts[i][0]).max(1e-6);
        delta[i] = (pts[i + 1][1] - pts[i][1]) / dx[i];
    }
    // Fritsch-Carlson tangents
    let mut m = vec![0.0f32; n];
    m[0] = delta[0];
    m[n - 1] = delta[n - 2];
    for i in 1..n - 1 {
        if delta[i - 1] * delta[i] <= 0.0 {
            m[i] = 0.0;
        } else {
            let w1 = 2.0 * dx[i] + dx[i - 1];
            let w2 = dx[i] + 2.0 * dx[i - 1];
            m[i] = (w1 + w2) / (w1 / delta[i - 1] + w2 / delta[i]);
        }
    }
    // Clamp tangent ratios to prevent overshoot
    for i in 0..n - 1 {
        if delta[i].abs() < 1e-6 {
            m[i] = 0.0;
            m[i + 1] = 0.0;
        } else {
            let a = m[i] / delta[i];
            let b = m[i + 1] / delta[i];
            let h = a * a + b * b;
            if h > 9.0 {
                let t = 3.0 / h.sqrt();
                m[i] = t * a * delta[i];
                m[i + 1] = t * b * delta[i];
            }
        }
    }

    let mut lut = [0.0f32; CURVE_LUT_LEN];
    let mut seg = 0usize;
    for (idx, out) in lut.iter_mut().enumerate() {
        let x = idx as f32 / (CURVE_LUT_LEN - 1) as f32;
        if x <= pts[0][0] {
            *out = pts[0][1].clamp(0.0, 1.0);
            continue;
        }
        if x >= pts[n - 1][0] {
            *out = pts[n - 1][1].clamp(0.0, 1.0);
            continue;
        }
        while seg + 1 < n - 1 && x > pts[seg + 1][0] {
            seg += 1;
        }
        let h = dx[seg];
        let t = ((x - pts[seg][0]) / h).clamp(0.0, 1.0);
        let t2 = t * t;
        let t3 = t2 * t;
        let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
        let h10 = t3 - 2.0 * t2 + t;
        let h01 = -2.0 * t3 + 3.0 * t2;
        let h11 = t3 - t2;
        let y = h00 * pts[seg][1] + h10 * h * m[seg] + h01 * pts[seg + 1][1] + h11 * h * m[seg + 1];
        *out = y.clamp(0.0, 1.0);
    }
    lut
}
