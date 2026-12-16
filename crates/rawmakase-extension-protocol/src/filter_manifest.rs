//! Manifest declarations and static validation for `[[filter]]` contributions (`api = 5`).
use crate::manifest::{FILTER_API, Invalid, is_local_id, is_package_path};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Maximum unpacked `.wasm` kernel file size (16 MiB).
pub const MAX_FILTER_WASM_BYTES: u64 = 16 * 1024 * 1024;
/// Maximum unpacked `.wgsl` kernel file size (1 MiB).
pub const MAX_FILTER_WGSL_BYTES: u64 = 1024 * 1024;
/// Maximum passes in a single filter's DAG.
pub const MAX_FILTER_PASSES: usize = 8;
/// Maximum named intermediate RGBA f32 buffers in a single filter.
pub const MAX_FILTER_BUFFERS: usize = 4;
/// Maximum inputs read by a single pass.
pub const MAX_PASS_INPUTS: usize = 3;
/// Maximum reach for a 1D (`horizontal` or `vertical`) pass at its own scale.
pub const MAX_REACH_1D: u32 = 32;
/// Maximum reach for a 2D (`neighbourhood`) pass at its own scale.
pub const MAX_REACH_2D: u32 = 16;
/// Maximum total effective full-resolution reach (x or y) across a filter's DAG
/// (`256 px` usable spatial radius + `24 px` headroom for `scale-div = 16 -> 1`
/// bilinear upsample margins).
pub const MAX_EFFECTIVE_REACH: u32 = 280;
/// Maximum parameters declared on one filter.
pub const MAX_FILTER_PARAMS: usize = 64;
/// Maximum `curve` parameters declared on one filter (keeps packed params ≤ 8 KiB).
pub const MAX_FILTER_CURVES: usize = 4;
/// Maximum options in a `choice` or `segmented` filter parameter.
pub const MAX_FILTER_OPTIONS: usize = 64;
/// Minimum control points in a `curve` filter parameter.
pub const MIN_CURVE_POINTS: usize = 2;
/// Maximum control points in a `curve` filter parameter.
pub const MAX_CURVE_POINTS: usize = 16;

/// Pipeline stage at which a `[[filter]]` executes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum FilterStage {
    /// After per-pixel Develop and built-in local adjustments, before sharpening,
    /// vignette, and grain, in unclipped linear Rec. 2020 D65.
    Display,
    /// After built-in sharpening, vignette, and grain, before output encoding,
    /// crop, resize, and HDR roll-off, in linear Rec. 2020 D65.
    Finish,
}

/// Where a `[[filter]]` may be applied.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum FilterScope {
    /// Global Develop Filters panel only.
    #[default]
    Global,
    /// Masking panel (attached to a `MaskGroup`) only.
    Mask,
    /// Both global Develop Filters and masked/local filters.
    Both,
}

/// How a masked filter combines its output with `"src"` using the mask coverage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum MaskBlend {
    /// Host composites `mix(src, dst, clamp(mask * min(mask_amount, 1.0), 0.0, 1.0))`
    /// after the filter's final pass.
    Auto,
    /// Kernel reads `sample_mask(dx, dy)` and `ctx.mask_amount` directly so spatial
    /// filters normalize weights without cross-boundary bleeding.
    Kernel,
}

/// Spatial access pattern of a filter pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum FilterPassKind {
    /// Single pixel (`reach == 0`).
    Point,
    /// 1D horizontal neighbourhood (`1..=32` at pass scale).
    Horizontal,
    /// 1D vertical neighbourhood (`1..=32` at pass scale).
    Vertical,
    /// 2D square neighbourhood (`1..=16` at pass scale).
    Neighbourhood,
}

/// One pass inside a multi-pass `[[filter]]`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct FilterPass {
    /// WGSL function name for this pass (called by host wrapper with `(xy: vec2<u32>) -> vec4<f32>`).
    pub entry: String,
    /// Spatial access pattern of this pass.
    pub kind: FilterPassKind,
    /// Neighbourhood radius at this pass's own scale (0 for `point`).
    #[serde(default)]
    pub reach: u32,
    /// Resolution divisor (`1`, `2`, `4`, `8`, or `16`).
    #[serde(default = "default_one")]
    pub scale_div: u32,
    /// Input buffer names (`"src"` or a buffer written by an earlier pass), 1..=3 entries.
    pub inputs: Vec<String>,
    /// Output buffer name (a declared entry in `buffers`, or `"dst"` for the final pass only).
    pub output: String,
}

/// Visibility condition on a `[[filter.param]]`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FilterParamCondition {
    /// Another parameter's id within the same filter.
    pub param: String,
    /// The value that parameter must equal for this parameter to be shown.
    pub equals: Value,
}

/// Allowed host-drawn control types for a `[[filter.param]]`.
///
/// Interactive-only or host-resource controls (`text`, `file`, `folder`, `secret`)
/// are intentionally excluded so filter parameters remain pure, packable numeric data.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub enum FilterParamControl {
    /// Floating-point slider in `[min, max]`.
    Slider([f64; 2]),
    /// Numeric input in `[min, max]`.
    Number([f64; 2]),
    /// Angle in degrees (`f32`).
    Angle,
    /// Boolean switch (`u32` `0 | 1` in binary ABI).
    Toggle,
    /// Drop-down option list (`u32` 0-based index in binary ABI).
    Choice(Vec<String>),
    /// Segmented button list (`u32` 0-based index in binary ABI).
    Segmented(Vec<String>),
    /// sRGB color `[r, g, b]` in `0..=1` (`vec4<f32>` `[r, g, b, 1.0]` in binary ABI).
    Color,
    /// Monotonic curve of 2..=16 `[x, y]` control points in `[0, 1]^2`, evaluated by the
    /// host into a 256-sample `f32` LUT in the binary ABI.
    Curve,
}

impl FilterParamControl {
    /// Whether `value` is a valid JSON value for this parameter control.
    pub fn accepts(&self, value: &Value) -> bool {
        match self {
            Self::Slider([min, max]) | Self::Number([min, max]) => {
                value.as_f64().is_some_and(|v| {
                    let vf = v as f32;
                    v.is_finite() && vf.is_finite() && (*min as f32) <= vf && vf <= (*max as f32)
                })
            }
            Self::Angle => value
                .as_f64()
                .is_some_and(|v| v.is_finite() && (v as f32).is_finite()),
            Self::Toggle => value.is_boolean(),
            Self::Choice(options) | Self::Segmented(options) => value
                .as_str()
                .is_some_and(|v| options.iter().any(|o| o == v)),
            Self::Color => value.as_array().is_some_and(|c| {
                c.len() == 3
                    && c.iter().all(|x| {
                        x.as_f64()
                            .is_some_and(|v| v.is_finite() && (0.0..=1.0).contains(&v))
                    })
            }),
            Self::Curve => parse_curve_points(value).is_some(),
        }
    }
}

/// Validates and extracts a `curve` parameter's `[x, y]` control points (`2..=16`
/// finite pairs in `[0, 1]^2` with strictly increasing `x`).
pub fn parse_curve_points(value: &Value) -> Option<Vec<[f32; 2]>> {
    let arr = value.as_array()?;
    if !(MIN_CURVE_POINTS..=MAX_CURVE_POINTS).contains(&arr.len()) {
        return None;
    }
    let mut pts = Vec::with_capacity(arr.len());
    let mut prev_x = -1.0f64;
    for item in arr {
        let pair = item.as_array()?;
        if pair.len() != 2 {
            return None;
        }
        let x = pair[0].as_f64()?;
        let y = pair[1].as_f64()?;
        if !x.is_finite()
            || !y.is_finite()
            || !(0.0..=1.0).contains(&x)
            || !(0.0..=1.0).contains(&y)
            || x <= prev_x
        {
            return None;
        }
        prev_x = x;
        pts.push([x as f32, y as f32]);
    }
    Some(pts)
}

/// One parameter declaration inside a `[[filter]]`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct FilterParam {
    /// Unique kebab-case id within the filter (must start with an ASCII letter
    /// so its `snake_case` mapping is a valid WGSL/Rust struct field name).
    #[schemars(regex(pattern = r"^[a-z][a-z0-9-]*$"))]
    pub id: String,
    /// Human-readable label shown in the inspector.
    pub name: String,
    /// Optional helper description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
    /// Control type.
    pub control: FilterParamControl,
    /// Default value matching `control`.
    pub default: Value,
    /// Optional slider/number step (> 0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<f64>,
    /// Optional unit suffix (e.g., `"%"`, `"px"`, `"°"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// Draw a centered bidirectional slider (meaningful for `slider` controls).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub centred: bool,
    /// Optional inspector sub-header grouping consecutive parameters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    /// Optional visibility predicate referencing another parameter of the same filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible_when: Option<FilterParamCondition>,
}

/// A `[[filter]]` contribution (`api = 5`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Filter {
    /// Unique kebab-case id within the extension; persisted as `<extension>/<id>`.
    #[schemars(regex(pattern = r"^[a-z0-9][a-z0-9-]*$"))]
    pub id: String,
    /// Display name shown in the filter picker and Develop cards.
    pub name: String,
    /// Optional short description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Pipeline stage (`"display"` or `"finish"`).
    pub stage: FilterStage,
    /// Whether this filter applies globally, to masks, or both.
    #[serde(default)]
    pub scope: FilterScope,
    /// Mask compositing mode (`"auto"` or `"kernel"`). Rejected when `scope = "global"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask_blend: Option<MaskBlend>,
    /// Whether this filter supports HDR edits (`> 1.0` linear Rec. 2020 values).
    #[serde(default)]
    pub hdr: bool,
    /// Parameter schema version (`>= 1`).
    #[serde(default = "default_one")]
    pub params_version: u32,
    /// Required relative package path to the GPU WGSL kernel (`.wgsl`, max 1 MiB).
    pub gpu: String,
    /// Required relative package path to the CPU WASM kernel (`.wasm`, max 16 MiB).
    pub cpu: String,
    /// Shorthand 1-pass kind (`"point"` or `"neighbourhood"`). Mutually exclusive with `[[filter.pass]]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<FilterPassKind>,
    /// Shorthand 1-pass entry function name (defaults to `"apply"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    /// Shorthand 1-pass reach (required `1..=16` when `kind = "neighbourhood"`, `0` for `point`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reach: Option<u32>,
    /// Up to 4 named RGBA f32 intermediate buffers for explicit multi-pass graphs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub buffers: Vec<String>,
    /// Explicit multi-pass DAG (1..=8 passes). Mutually exclusive with shorthand `kind`/`reach`.
    #[serde(default, rename = "pass", skip_serializing_if = "Vec::is_empty")]
    pub passes: Vec<FilterPass>,
    /// Ordered parameter declarations (0..=64).
    #[serde(default, rename = "param", skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<FilterParam>,
}

fn default_one() -> u32 {
    1
}

impl Filter {
    /// Expands shorthand (`kind`/`reach`) or returns explicit `passes` as a normalized pass list.
    pub fn effective_passes(&self) -> Vec<FilterPass> {
        if !self.passes.is_empty() {
            return self.passes.clone();
        }
        let kind = self.kind.unwrap_or(FilterPassKind::Point);
        vec![FilterPass {
            entry: self.entry.clone().unwrap_or_else(|| "apply".into()),
            kind,
            reach: self.reach.unwrap_or(0),
            scale_div: 1,
            inputs: vec!["src".into()],
            output: "dst".into(),
        }]
    }

    /// Effective mask compositing mode for masked execution.
    pub fn effective_mask_blend(&self) -> MaskBlend {
        self.mask_blend.unwrap_or(MaskBlend::Auto)
    }

    /// Computes total effective full-resolution `(reach_x, reach_y)` via DAG propagation
    /// across all passes (including bilinear upsample margins when `scale-div` decreases).
    pub fn effective_reach(&self) -> (u32, u32) {
        self.effective_reach_with_margin().0
    }

    /// Like [`Self::effective_reach`], also returning the total bilinear upsample margin
    /// contributed to the winning axis so validation errors can explain it clearly.
    pub(crate) fn effective_reach_with_margin(&self) -> ((u32, u32), u32) {
        let passes = self.effective_passes();
        let mut dep: BTreeMap<&str, (u32, u32)> = BTreeMap::new();
        let mut margin: BTreeMap<&str, (u32, u32)> = BTreeMap::new();
        let mut div: BTreeMap<&str, u32> = BTreeMap::new();
        dep.insert("src", (0, 0));
        margin.insert("src", (0, 0));
        div.insert("src", 1);

        let mut max_rx = 0u32;
        let mut max_ry = 0u32;
        let mut max_mx = 0u32;
        let mut max_my = 0u32;
        for pass in &passes {
            let mut in_rx = 0u32;
            let mut in_ry = 0u32;
            let mut in_mx = 0u32;
            let mut in_my = 0u32;
            for inp in &pass.inputs {
                let (rx, ry) = dep.get(inp.as_str()).copied().unwrap_or((0, 0));
                let (mx, my) = margin.get(inp.as_str()).copied().unwrap_or((0, 0));
                let src_div = div.get(inp.as_str()).copied().unwrap_or(1);
                let up_margin = if pass.scale_div < src_div {
                    src_div + (src_div / 2) - pass.scale_div
                } else {
                    0
                };
                let cand_x = rx.saturating_add(up_margin);
                if cand_x > in_rx {
                    in_rx = cand_x;
                    in_mx = mx.saturating_add(up_margin);
                }
                let cand_y = ry.saturating_add(up_margin);
                if cand_y > in_ry {
                    in_ry = cand_y;
                    in_my = my.saturating_add(up_margin);
                }
            }
            let full_r = pass.reach.saturating_mul(pass.scale_div);
            let (add_x, add_y) = match pass.kind {
                FilterPassKind::Point => (0, 0),
                FilterPassKind::Horizontal => (full_r, 0),
                FilterPassKind::Vertical => (0, full_r),
                FilterPassKind::Neighbourhood => (full_r, full_r),
            };
            let out_rx = in_rx.saturating_add(add_x);
            let out_ry = in_ry.saturating_add(add_y);
            if out_rx > max_rx {
                max_rx = out_rx;
                max_mx = in_mx;
            }
            if out_ry > max_ry {
                max_ry = out_ry;
                max_my = in_my;
            }
            dep.insert(pass.output.as_str(), (out_rx, out_ry));
            margin.insert(pass.output.as_str(), (in_mx, in_my));
            div.insert(pass.output.as_str(), pass.scale_div);
        }

        let (mut fx, mut fy) = dep.get("dst").copied().unwrap_or((0, 0));
        let (mut fmx, mut fmy) = margin.get("dst").copied().unwrap_or((0, 0));
        if let Some(&dst_div) = div.get("dst")
            && dst_div > 1
        {
            let final_up = dst_div + (dst_div / 2) - 1;
            fx = fx.saturating_add(final_up);
            fy = fy.saturating_add(final_up);
            fmx = fmx.saturating_add(final_up);
            fmy = fmy.saturating_add(final_up);
        }
        let (final_x, final_mx) = if fx >= max_rx {
            (fx, fmx)
        } else {
            (max_rx, max_mx)
        };
        let (final_y, final_my) = if fy >= max_ry {
            (fy, fmy)
        } else {
            (max_ry, max_my)
        };
        let winning_margin = if final_x >= final_y {
            final_mx
        } else {
            final_my
        };
        ((final_x, final_y), winning_margin)
    }
}

/// Validates all `[[filter]]` entries of a manifest against `api = 5` rules.
pub(crate) fn validate_filters(filters: &[Filter], api: u32) -> Result<(), Invalid> {
    if filters.is_empty() {
        return Ok(());
    }
    if api < FILTER_API {
        return Err(Invalid(format!(
            "[[filter]] needs extension.api = {FILTER_API} or later (this one says {api})"
        )));
    }
    for filter in filters {
        validate_one_filter(filter)?;
    }
    Ok(())
}

fn validate_one_filter(filter: &Filter) -> Result<(), Invalid> {
    let fail = |why: String| Err(Invalid(format!("filter {}: {why}", filter.id)));

    if filter.name.trim().is_empty() || filter.name.chars().any(char::is_control) {
        return fail("its name is empty or not one line".into());
    }
    if filter.params_version < 1 {
        return fail("params-version must be at least 1".into());
    }
    if !is_package_path(&filter.gpu) || !filter.gpu.ends_with(".wgsl") {
        return fail(format!(
            "gpu {:?} must be a relative .wgsl path inside the package",
            filter.gpu
        ));
    }
    if !is_package_path(&filter.cpu) || !filter.cpu.ends_with(".wasm") {
        return fail(format!(
            "cpu {:?} must be a relative .wasm path inside the package",
            filter.cpu
        ));
    }

    // Validate shorthand vs explicit pass graph.
    let has_shorthand = filter.kind.is_some() || filter.reach.is_some() || filter.entry.is_some();
    let has_passes = !filter.passes.is_empty();
    if has_shorthand && has_passes {
        return fail("use either shorthand kind/reach or [[filter.pass]], not both".into());
    }
    if !has_shorthand && !has_passes {
        return fail(
            "declare either shorthand kind = \"point\"|\"neighbourhood\" or [[filter.pass]]".into(),
        );
    }
    if has_shorthand && !filter.buffers.is_empty() {
        return fail("buffers requires explicit [[filter.pass]] declarations".into());
    }
    if let Some(kind) = filter.kind {
        if !matches!(kind, FilterPassKind::Point | FilterPassKind::Neighbourhood) {
            return fail(
                "shorthand kind must be \"point\" or \"neighbourhood\" (use [[filter.pass]] for horizontal/vertical passes)"
                    .into(),
            );
        }
    } else if has_shorthand {
        return fail("shorthand reach/entry requires kind = \"point\" or \"neighbourhood\"".into());
    }

    // Validate buffer names.
    if filter.buffers.len() > MAX_FILTER_BUFFERS {
        return fail(format!(
            "at most {MAX_FILTER_BUFFERS} intermediate buffers are allowed"
        ));
    }
    let mut declared_buffers = BTreeSet::new();
    for buf in &filter.buffers {
        if buf == "src" || buf == "dst" {
            return fail(format!("buffer name {buf:?} is reserved"));
        }
        if !is_wgsl_ident(buf) {
            return fail(format!(
                "buffer name {buf:?} must be a valid ASCII identifier (not starting with _rm_)"
            ));
        }
        if !declared_buffers.insert(buf.as_str()) {
            return fail(format!("buffer {buf:?} is declared twice"));
        }
    }

    // Validate effective passes & DAG acyclicity.
    let passes = filter.effective_passes();
    if passes.is_empty() || passes.len() > MAX_FILTER_PASSES {
        return fail(format!(
            "a filter must have between 1 and {MAX_FILTER_PASSES} passes"
        ));
    }
    let mut available: BTreeSet<&str> = BTreeSet::from(["src"]);
    let mut any_spatial = false;
    let last_idx = passes.len() - 1;
    for (idx, pass) in passes.iter().enumerate() {
        if !is_wgsl_ident(&pass.entry) {
            return fail(format!(
                "pass {idx}: entry {:?} must be a valid WGSL identifier",
                pass.entry
            ));
        }
        if !matches!(pass.scale_div, 1 | 2 | 4 | 8 | 16) {
            return fail(format!(
                "pass {idx}: scale-div {} must be 1, 2, 4, 8, or 16",
                pass.scale_div
            ));
        }
        match pass.kind {
            FilterPassKind::Point => {
                if pass.reach != 0 {
                    return fail(format!("pass {idx}: point pass must have reach = 0"));
                }
            }
            FilterPassKind::Horizontal | FilterPassKind::Vertical => {
                if !(1..=MAX_REACH_1D).contains(&pass.reach) {
                    return fail(format!(
                        "pass {idx}: 1D spatial pass reach must be in 1..={MAX_REACH_1D}"
                    ));
                }
                any_spatial = true;
            }
            FilterPassKind::Neighbourhood => {
                if !(1..=MAX_REACH_2D).contains(&pass.reach) {
                    return fail(format!(
                        "pass {idx}: neighbourhood pass reach must be in 1..={MAX_REACH_2D}"
                    ));
                }
                any_spatial = true;
            }
        }
        if pass.inputs.is_empty() || pass.inputs.len() > MAX_PASS_INPUTS {
            return fail(format!(
                "pass {idx}: must declare 1..={MAX_PASS_INPUTS} inputs"
            ));
        }
        for inp in &pass.inputs {
            if !available.contains(inp.as_str()) {
                return fail(format!(
                    "pass {idx}: input {inp:?} is neither \"src\" nor written by an earlier pass"
                ));
            }
            if inp == &pass.output {
                return fail(format!(
                    "pass {idx}: output {:?} may not alias one of its own inputs",
                    pass.output
                ));
            }
        }
        if idx == last_idx {
            if pass.output != "dst" {
                return fail(format!(
                    "final pass {idx}: output must be \"dst\" (got {:?})",
                    pass.output
                ));
            }
        } else {
            if pass.output == "dst" {
                return fail(format!("pass {idx}: only the final pass may write \"dst\""));
            }
            if !declared_buffers.contains(pass.output.as_str()) {
                return fail(format!(
                    "pass {idx}: output {:?} is not declared in buffers",
                    pass.output
                ));
            }
            available.insert(pass.output.as_str());
        }
    }

    let ((eff_rx, eff_ry), up_margin) = filter.effective_reach_with_margin();
    if eff_rx > MAX_EFFECTIVE_REACH || eff_ry > MAX_EFFECTIVE_REACH {
        let note = if up_margin > 0 {
            format!(" (includes {up_margin} px bilinear upsample margin)")
        } else {
            String::new()
        };
        return fail(format!(
            "effective full-res reach ({eff_rx}, {eff_ry}) exceeds maximum {MAX_EFFECTIVE_REACH} px{note}"
        ));
    }

    // Validate scope / mask-blend interaction.
    match filter.scope {
        FilterScope::Global => {
            if filter.mask_blend.is_some() {
                return fail("mask-blend is not allowed when scope = \"global\"".into());
            }
        }
        FilterScope::Mask | FilterScope::Both => {
            if any_spatial && filter.mask_blend.is_none() {
                return fail(
                    "spatial masked filters must set mask-blend explicitly (\"kernel\" recommended to prevent edge bleeding)"
                        .into(),
                );
            }
        }
    }

    // Validate parameters.
    validate_filter_params(&filter.id, &filter.params)?;
    Ok(())
}

fn validate_filter_params(filter_id: &str, params: &[FilterParam]) -> Result<(), Invalid> {
    let fail = |why: String| Err(Invalid(format!("filter {filter_id}: {why}")));
    if params.len() > MAX_FILTER_PARAMS {
        return fail(format!(
            "at most {MAX_FILTER_PARAMS} parameters are allowed"
        ));
    }
    let mut seen_ids = BTreeSet::new();
    let mut seen_snake = BTreeSet::new();
    let mut curve_count = 0usize;

    for param in params {
        let id = &param.id;
        if !is_local_id(id) || !id.starts_with(|c: char| c.is_ascii_lowercase()) {
            return fail(format!(
                "param id {id:?} must start with a lowercase ASCII letter and use only a-z, 0-9, and hyphens"
            ));
        }
        if !seen_ids.insert(id.as_str()) {
            return fail(format!("param id {id:?} is used twice"));
        }
        let snake = id.replace('-', "_");
        if is_reserved_wgsl_keyword(&snake) || snake.starts_with("_rm_") {
            return fail(format!(
                "param id {id:?} collides with a reserved identifier"
            ));
        }
        if !seen_snake.insert(snake) {
            return fail(format!(
                "param id {id:?} collides with another parameter after snake_case mapping"
            ));
        }
        if param.name.trim().is_empty() || param.name.chars().any(char::is_control) {
            return fail(format!("param {id}: name is empty or not one line"));
        }
        match &param.control {
            FilterParamControl::Slider([min, max]) | FilterParamControl::Number([min, max]) => {
                if !(min.is_finite()
                    && max.is_finite()
                    && (*min as f32).is_finite()
                    && (*max as f32).is_finite()
                    && min < max)
                {
                    return fail(format!("param {id}: range [{min}, {max}] is invalid"));
                }
            }
            FilterParamControl::Choice(opts) | FilterParamControl::Segmented(opts) => {
                if opts.is_empty() || opts.len() > MAX_FILTER_OPTIONS {
                    return fail(format!(
                        "param {id}: options must have 1..={MAX_FILTER_OPTIONS} entries"
                    ));
                }
                let mut seen_opts = BTreeSet::new();
                for o in opts {
                    if o.trim().is_empty() || o.chars().any(char::is_control) {
                        return fail(format!("param {id}: option {o:?} is empty or not one line"));
                    }
                    if !seen_opts.insert(o.as_str()) {
                        return fail(format!("param {id}: duplicate option {o:?}"));
                    }
                }
            }
            FilterParamControl::Curve => {
                curve_count += 1;
                if curve_count > MAX_FILTER_CURVES {
                    return fail(format!(
                        "at most {MAX_FILTER_CURVES} curve parameters are allowed per filter"
                    ));
                }
            }
            FilterParamControl::Angle | FilterParamControl::Toggle | FilterParamControl::Color => {}
        }
        if param.centred && !matches!(param.control, FilterParamControl::Slider(_)) {
            return fail(format!(
                "param {id}: centred is only valid on slider controls"
            ));
        }
        if !param.control.accepts(&param.default) {
            return fail(format!(
                "param {id}: default {} does not fit its control",
                param.default
            ));
        }
        if param.step.is_some_and(|s| !(s.is_finite() && s > 0.0)) {
            return fail(format!("param {id}: step must be a positive finite number"));
        }
    }

    for param in params {
        if let Some(when) = &param.visible_when {
            let other = params
                .iter()
                .find(|p| p.id == when.param && p.id != param.id);
            match other {
                None => {
                    return fail(format!(
                        "param {}: visible-when names no other param {:?}",
                        param.id, when.param
                    ));
                }
                Some(other) if !other.control.accepts(&when.equals) => {
                    return fail(format!(
                        "param {}: visible-when equals {} does not fit param {:?}",
                        param.id, when.equals, when.param
                    ));
                }
                Some(_) => {}
            }
        }
    }
    Ok(())
}

/// Valid WGSL identifier (and not starting with host-reserved `_rm_`/`_RM_`).
fn is_wgsl_ident(s: &str) -> bool {
    let mut chars = s.chars();
    !s.is_empty()
        && s.len() <= 64
        && !s.starts_with("_rm_")
        && !s.starts_with("_RM_")
        && !is_reserved_wgsl_keyword(s)
        && chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_reserved_wgsl_keyword(s: &str) -> bool {
    matches!(
        s,
        "alias"
            | "break"
            | "case"
            | "const"
            | "const_assert"
            | "continue"
            | "continuing"
            | "default"
            | "diagnostic"
            | "discard"
            | "else"
            | "enable"
            | "false"
            | "fn"
            | "for"
            | "if"
            | "let"
            | "loop"
            | "override"
            | "requires"
            | "return"
            | "struct"
            | "switch"
            | "true"
            | "var"
            | "while"
            | "ctx"
            | "p"
            | "src"
            | "dst"
    )
}

#[cfg(test)]
mod tests {
    use crate::manifest::Manifest;

    fn base_header() -> &'static str {
        r#"
[extension]
id = "dev.test.filters"
name = "Test Filters"
version = "1.0.0"
rawmakase = ">=0.12.1, <1.0"
api = 5
"#
    }

    #[test]
    fn rejects_same_pass_buffer_aliasing() {
        let toml = format!(
            r#"{}
[[filter]]
id = "alias"
name = "Alias"
stage = "display"
gpu = "a.wgsl"
cpu = "a.wasm"
buffers = ["tmp"]

[[filter.pass]]
entry = "p0"
kind = "point"
inputs = ["src"]
output = "tmp"

[[filter.pass]]
entry = "p1"
kind = "point"
inputs = ["tmp"]
output = "tmp"

[[filter.pass]]
entry = "p2"
kind = "point"
inputs = ["tmp"]
output = "dst"
"#,
            base_header()
        );
        let err = Manifest::parse(&toml).unwrap_err();
        assert!(
            err.to_string().contains("may not alias"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn rejects_unreachable_pass_exceeding_max_effective_reach() {
        let toml = format!(
            r#"{}
[[filter]]
id = "dead"
name = "Dead Pass"
stage = "display"
gpu = "a.wgsl"
cpu = "a.wasm"
buffers = ["dead_buf"]

[[filter.pass]]
entry = "p0"
kind = "horizontal"
reach = 20
scale-div = 16
inputs = ["src"]
output = "dead_buf"

[[filter.pass]]
entry = "p1"
kind = "point"
inputs = ["src"]
output = "dst"
"#,
            base_header()
        );
        let err = Manifest::parse(&toml).unwrap_err();
        assert!(
            err.to_string().contains("effective full-res reach"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn rejects_f64_slider_bounds_that_overflow_f32() {
        let toml = format!(
            r#"{}
[[filter]]
id = "huge"
name = "Huge"
stage = "display"
kind = "point"
gpu = "a.wgsl"
cpu = "a.wasm"

[[filter.param]]
id = "gain"
name = "Gain"
control = {{ slider = [0.0, 1e300] }}
default = 1.0
"#,
            base_header()
        );
        assert!(Manifest::parse(&toml).is_err());
    }

    #[test]
    fn accepts_f32_rounded_slider_endpoints_like_0_3() {
        use super::FilterParamControl;
        use serde_json::json;

        let ctrl = FilterParamControl::Slider([0.0, 0.3]);
        // `0.3_f32 as f64` is `0.30000001192092896`, which must still be accepted
        // because the slider UI and binary ABI operate in f32.
        assert!(ctrl.accepts(&json!(f64::from(0.3_f32))));
        let sym = FilterParamControl::Slider([-0.1, 0.1]);
        assert!(sym.accepts(&json!(f64::from(-0.1_f32))));
        assert!(sym.accepts(&json!(f64::from(0.1_f32))));
        assert!(!ctrl.accepts(&json!(0.31)));
    }
}
