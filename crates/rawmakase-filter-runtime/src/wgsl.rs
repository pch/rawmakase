//! Static WGSL AST validation, per-invocation loop-termination hardening, and
//! safe `@compute` entry-point synthesis over `naga 30.0.1`.
//!
//! Emits validated WGSL text via `naga::back::wgsl::write_string` so `wgpu 30`
//! compiles it with zero extra Cargo features (`features = ["std", "wgsl"]`).
use anyhow::{Result, bail, ensure};
use naga::{
    BinaryOperator, Block, Expression, Function, Handle, Literal, Span, Statement,
    back::wgsl as wgsl_out,
    front::wgsl as wgsl_in,
    valid::{Capabilities, ValidationFlags, Validator},
};
use rawmakase_engine::develop::filters::{FilterPassKind, GpuFilterProgram, GpuPassProgram};
use rawmakase_extension_protocol::manifest::{Filter, FilterPassKind as ProtoPassKind};
use rawmakase_filter_kernel::wgsl_params_struct;
use std::collections::HashSet;
use std::sync::Arc;

/// Bit set in `_rm_fault` when any invocation exceeds its `RM_MAX_ITERS` loop budget.
pub const FAULT_BUDGET_BIT: u32 = 1u32 << 31;

/// Maximum AST statements across all author functions in one WGSL module.
const MAX_AST_STATEMENTS: usize = 4_096;
/// Maximum AST expressions across all author functions in one WGSL module.
const MAX_AST_EXPRESSIONS: usize = 16_384;
/// Maximum expanded statement/call cost across helper call graphs (blocks exponential call DAGs).
const MAX_EXPANDED_CALL_COST: usize = 65_536;

const HOST_PREAMBLE: &str = r#"
struct FilterCtx {
    origin: vec2<u32>,
    buf_size: vec2<u32>,
    full_size: vec2<u32>,
    photo_size: vec2<u32>,
    scale: f32,
    render_scale: f32,
    nominal_scale: f32,
    reach_x: u32,
    reach_y: u32,
    seed: u32,
    is_hdr: u32,
    is_masked: u32,
    mask_amount: f32,
    pass_index: u32,
    filter_index: u32,
    _rm_fault_bit: u32,
}

@group(0) @binding(0) var<uniform> ctx: FilterCtx;
@group(0) @binding(1) var<storage, read> p: Params;
@group(0) @binding(2) var<storage, read> _rm_in0: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read> _rm_in1: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read> _rm_in2: array<vec4<f32>>;
@group(0) @binding(5) var<storage, read> _rm_mask: array<u32>;
@group(0) @binding(6) var<storage, read_write> _rm_out: array<vec4<f32>>;
@group(0) @binding(7) var<storage, read_write> _rm_fault: atomic<u32>;

var<private> _rm_iters: u32 = 0u;
var<private> _rm_aborted: bool = false;
var<private> _rm_px: vec2<i32> = vec2<i32>(0, 0);

fn _rm_clamped_index(dx: i32, dy: i32) -> u32 {
    let rx = i32(ctx.reach_x);
    let ry = i32(ctx.reach_y);
    let cx = clamp(_rm_px.x + clamp(dx, -rx, rx), 0, i32(ctx.buf_size.x) - 1);
    let cy = clamp(_rm_px.y + clamp(dy, -ry, ry), 0, i32(ctx.buf_size.y) - 1);
    return u32(cy) * ctx.buf_size.x + u32(cx);
}

fn sample_in0(dx: i32, dy: i32) -> vec4<f32> {
    return _rm_in0[_rm_clamped_index(dx, dy)];
}

fn sample_in1(dx: i32, dy: i32) -> vec4<f32> {
    return _rm_in1[_rm_clamped_index(dx, dy)];
}

fn sample_in2(dx: i32, dy: i32) -> vec4<f32> {
    return _rm_in2[_rm_clamped_index(dx, dy)];
}

fn sample_mask(dx: i32, dy: i32) -> f32 {
    if ctx.is_masked == 0u {
        return 1.0;
    }
    let idx = _rm_clamped_index(dx, dy);
    if _RM_MASK_PACKED_U8 {
        let word = _rm_mask[idx >> 2u];
        let shift = (idx & 3u) * 8u;
        return f32((word >> shift) & 0xffu) * (1.0 / 255.0);
    } else {
        return bitcast<f32>(_rm_mask[idx]);
    }
}

fn _rm_cbrt_signed(x: f32) -> f32 {
    let ax = abs(x);
    let c = pow(max(ax, 0.0), 1.0 / 3.0);
    return select(-c, c, x >= 0.0);
}

fn rec2020_to_oklab(c: vec3<f32>) -> vec3<f32> {
    let l = 0.61675970 * c.r + 0.36018802 * c.g + 0.02305228 * c.b;
    let m = 0.26513168 * c.r + 0.63585156 * c.g + 0.09901676 * c.b;
    let s = 0.10012792 * c.r + 0.20387839 * c.g + 0.69599369 * c.b;
    let l_ = _rm_cbrt_signed(l);
    let m_ = _rm_cbrt_signed(m);
    let s_ = _rm_cbrt_signed(s);
    return vec3<f32>(
        0.21045426 * l_ + 0.7936178 * m_ - 0.004072047 * s_,
        1.9779985 * l_ - 2.4285922 * m_ + 0.4505937 * s_,
        0.025904037 * l_ + 0.78277177 * m_ - 0.80867577 * s_,
    );
}

fn oklab_to_rec2020(lab: vec3<f32>) -> vec3<f32> {
    let l_ = lab.x + 0.39633778 * lab.y + 0.21580376 * lab.z;
    let m_ = lab.x - 0.105561346 * lab.y - 0.06385417 * lab.z;
    let s_ = lab.x - 0.08948418 * lab.y - 1.2914855 * lab.z;
    let l = l_ * l_ * l_;
    let m = m_ * m_ * m_;
    let s = s_ * s_ * s_;
    return vec3<f32>(
        2.13984496 * l - 1.24627362 * m + 0.10642865 * s,
        -0.88467004 * l + 2.16310670 * m - 0.27843666 * s,
        -0.04869746 * l - 0.45434884 * m + 1.50304630 * s,
    );
}

fn rec2020_to_srgb(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        1.660491002 * c.r - 0.587641139 * c.g - 0.072849863 * c.b,
        -0.124550475 * c.r + 1.132899897 * c.g - 0.008349423 * c.b,
        -0.018150763 * c.r - 0.100578898 * c.g + 1.118729661 * c.b,
    );
}

fn srgb_to_rec2020(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        0.627403896 * c.r + 0.329283038 * c.g + 0.043313066 * c.b,
        0.069097289 * c.r + 0.919540395 * c.g + 0.011362316 * c.b,
        0.016391439 * c.r + 0.088013308 * c.g + 0.895595253 * c.b,
    );
}

fn rec2020_luminance(c: vec3<f32>) -> f32 {
    return 0.262700212 * c.r + 0.677998072 * c.g + 0.059301716 * c.b;
}

fn srgb_encode(x: f32) -> f32 {
    let a = abs(x);
    let e = select(1.055 * pow(max(a, 0.0), 1.0 / 2.4) - 0.055, 12.92 * a, a <= 0.0031308);
    return select(-e, e, x >= 0.0);
}

fn srgb_decode(x: f32) -> f32 {
    let a = abs(x);
    let d = select(pow((a + 0.055) / 1.055, 2.4), a / 12.92, a <= 0.04045);
    return select(-d, d, x >= 0.0);
}

fn hash_u32(x: u32, y: u32, seed: u32) -> u32 {
    var h = x * 374761393u + y * 668265263u + seed * 2147483647u;
    h = (h ^ (h >> 13u)) * 1274126177u;
    return h ^ (h >> 16u);
}

fn value_noise(x: u32, y: u32, seed: u32) -> f32 {
    return f32(hash_u32(x, y, seed)) * (1.0 / 4294967296.0);
}

fn gaussian_weight(d: f32, sigma: f32) -> f32 {
    let s = max(sigma, 0.5);
    return exp(-0.5 * (d * d) / (s * s));
}

fn sample_curve(lut: array<f32, 256>, x: f32) -> f32 {
    let pos = clamp(x, 0.0, 1.0) * 255.0;
    let i0 = u32(floor(pos));
    let i1 = min(i0 + 1u, 255u);
    let f = pos - f32(i0);
    return mix(lut[i0], lut[i1], f);
}
"#;

const HOST_GLOBALS: &[&str] = &[
    "ctx",
    "p",
    "_rm_in0",
    "_rm_in1",
    "_rm_in2",
    "_rm_mask",
    "_rm_out",
    "_rm_fault",
    "_rm_iters",
    "_rm_aborted",
    "_rm_px",
];

const HOST_HELPERS: &[&str] = &[
    "_rm_clamped_index",
    "sample_in0",
    "sample_in1",
    "sample_in2",
    "sample_mask",
    "_rm_cbrt_signed",
    "rec2020_to_oklab",
    "oklab_to_rec2020",
    "rec2020_to_srgb",
    "srgb_to_rec2020",
    "rec2020_luminance",
    "srgb_encode",
    "srgb_decode",
    "hash_u32",
    "value_noise",
    "gaussian_weight",
    "sample_curve",
];

/// Compiles and hardens all passes of `filter`'s WGSL source into a [`GpuFilterProgram`],
/// generating both `f32`-mask and packed-`u8`-mask shader variants once at extension load time.
pub fn compile_filter_wgsl(filter: &Filter, author_wgsl: &str) -> Result<GpuFilterProgram> {
    let params_struct = wgsl_params_struct(filter);
    let passes = filter.effective_passes();

    let mut passes_f32_mask = Vec::with_capacity(passes.len());
    let mut passes_u8_mask = Vec::with_capacity(passes.len());

    for pass in &passes {
        let kind = match pass.kind {
            ProtoPassKind::Point => FilterPassKind::Point,
            ProtoPassKind::Horizontal => FilterPassKind::Horizontal,
            ProtoPassKind::Vertical => FilterPassKind::Vertical,
            ProtoPassKind::Neighbourhood => FilterPassKind::Neighbourhood,
        };
        let is_final = pass.output == "dst";
        let wgsl_f32 = compile_and_harden_pass_inner(
            author_wgsl,
            &params_struct,
            &pass.entry,
            kind,
            false,
            is_final,
        )?;
        let wgsl_u8 = compile_and_harden_pass_inner(
            author_wgsl,
            &params_struct,
            &pass.entry,
            kind,
            true,
            is_final,
        )?;
        passes_f32_mask.push(GpuPassProgram {
            wgsl: Arc::from(wgsl_f32),
            kind,
            max_iters: kind.max_gpu_iters(),
        });
        passes_u8_mask.push(GpuPassProgram {
            wgsl: Arc::from(wgsl_u8),
            kind,
            max_iters: kind.max_gpu_iters(),
        });
    }

    Ok(GpuFilterProgram {
        passes_f32_mask,
        passes_u8_mask,
    })
}

/// Validates author WGSL for a single pass, injects invocation-wide
/// `var<private> _rm_iters` / `_rm_aborted` loop-termination guards across all
/// author functions (entry + helpers), validates with `naga::valid::Validator`,
/// and emits clean WGSL text.
pub fn compile_and_harden_pass(
    author_wgsl: &str,
    params_struct_wgsl: &str,
    entry_fn: &str,
    kind: FilterPassKind,
    mask_is_packed_u8: bool,
) -> Result<String> {
    compile_and_harden_pass_inner(
        author_wgsl,
        params_struct_wgsl,
        entry_fn,
        kind,
        mask_is_packed_u8,
        true,
    )
}

fn compile_and_harden_pass_inner(
    author_wgsl: &str,
    params_struct_wgsl: &str,
    entry_fn: &str,
    kind: FilterPassKind,
    mask_is_packed_u8: bool,
    is_final_pass: bool,
) -> Result<String> {
    ensure!(
        author_wgsl.len() <= 1 << 20,
        "author WGSL exceeds 1 MiB limit"
    );
    ensure!(
        !author_wgsl.contains("_rm_") && !author_wgsl.contains("_RM_"),
        "author WGSL may not reference reserved `_rm_` / `_RM_` identifiers"
    );

    let max_iters = kind.max_gpu_iters();
    let force_alpha = if is_final_pass {
        "out.a = 1.0;\n             "
    } else {
        ""
    };
    // Host `GpuFilterRunner` applies `MaskBlend::Auto` between original `"src"` and
    // final full-res `"dst"` after all passes complete, avoiding double-blending.
    let full_wgsl = format!(
        "const _RM_MASK_PACKED_U8: bool = {mask_is_packed_u8};\n\
         {params_struct_wgsl}\n\
         {HOST_PREAMBLE}\n\
         {author_wgsl}\n\
         @compute @workgroup_size(16, 16)\n\
         fn _rm_main(@builtin(global_invocation_id) gid: vec3<u32>) {{\n\
             if gid.x >= ctx.buf_size.x || gid.y >= ctx.buf_size.y {{\n\
                 return;\n\
             }}\n\
             _rm_iters = 0u;\n\
             _rm_aborted = false;\n\
             _rm_px = vec2<i32>(i32(gid.x), i32(gid.y));\n\
             var out = {entry_fn}(gid.xy);\n\
             if _rm_aborted {{\n\
                 atomicOr(&_rm_fault, (1u << ctx._rm_fault_bit) | {FAULT_BUDGET_BIT}u);\n\
                 out = vec4<f32>(0.0, 0.0, 0.0, 1.0);\n\
             }} else {{\n\
                 let bad = ((bitcast<u32>(out.r) & 0x7f800000u) == 0x7f800000u)\n\
                        || ((bitcast<u32>(out.g) & 0x7f800000u) == 0x7f800000u)\n\
                        || ((bitcast<u32>(out.b) & 0x7f800000u) == 0x7f800000u);\n\
                 if bad {{\n\
                     atomicOr(&_rm_fault, 1u << ctx._rm_fault_bit);\n\
                     out = vec4<f32>(0.0, 0.0, 0.0, 1.0);\n\
                 }}\n\
             }}\n\
             {force_alpha}let idx = gid.y * ctx.buf_size.x + gid.x;\n\
             _rm_out[idx] = out;\n\
         }}\n"
    );

    let mut module = wgsl_in::parse_str(&full_wgsl)
        .map_err(|e| anyhow::anyhow!("WGSL parse error: {}", e.emit_to_string(&full_wgsl)))?;

    ensure!(
        module.entry_points.len() == 1 && module.entry_points[0].name == "_rm_main",
        "author WGSL must not declare @compute/@vertex/@fragment entry points"
    );
    ensure!(
        module.overrides.is_empty(),
        "author WGSL may not declare pipeline-overridable `override` constants"
    );

    let allowed_globals: HashSet<&str> = HOST_GLOBALS.iter().copied().collect();
    let mut iters_gv = None;
    let mut aborted_gv = None;
    for (handle, gv) in module.global_variables.iter() {
        let name = gv.name.as_deref().unwrap_or("");
        ensure!(
            allowed_globals.contains(name),
            "author WGSL may not declare global variable `{name}`"
        );
        if name == "_rm_iters" {
            iters_gv = Some(handle);
        } else if name == "_rm_aborted" {
            aborted_gv = Some(handle);
        }
    }
    let iters_gv = iters_gv.ok_or_else(|| anyhow::anyhow!("missing _rm_iters global"))?;
    let aborted_gv = aborted_gv.ok_or_else(|| anyhow::anyhow!("missing _rm_aborted global"))?;

    let host_helpers: HashSet<&str> = HOST_HELPERS.iter().copied().collect();
    let mut total_stmts = 0usize;
    let mut total_exprs = 0usize;
    let fn_handles: Vec<Handle<Function>> = module.functions.iter().map(|(h, _)| h).collect();
    let mut author_fn_handles = Vec::new();
    let mut expanded_cost: std::collections::HashMap<Handle<Function>, usize> =
        std::collections::HashMap::new();

    for fh in fn_handles {
        let name = module.functions[fh]
            .name
            .as_deref()
            .unwrap_or("")
            .to_string();
        if host_helpers.contains(name.as_str()) {
            expanded_cost.insert(fh, 1);
            continue;
        }
        author_fn_handles.push(fh);
        let func = &mut module.functions[fh];
        total_exprs += func.expressions.len();
        ensure!(
            total_exprs <= MAX_AST_EXPRESSIONS,
            "author WGSL exceeds expression AST budget ({MAX_AST_EXPRESSIONS})"
        );
        validate_block(&func.body, &mut total_stmts)?;
        ensure!(
            total_stmts <= MAX_AST_STATEMENTS,
            "author WGSL exceeds statement AST budget ({MAX_AST_STATEMENTS})"
        );
    }

    // Order-independent memoized call-graph cost check across every author function
    // so exponential helper DAGs ("billion laughs") are rejected regardless of naga
    // function ordering.
    let mut visiting = std::collections::HashSet::new();
    for &fh in &author_fn_handles {
        let cost = expanded_fn_cost(&module, fh, &mut expanded_cost, &mut visiting)?;
        ensure!(
            cost <= MAX_EXPANDED_CALL_COST,
            "author WGSL helper call graph exceeds expanded execution budget ({MAX_EXPANDED_CALL_COST})"
        );
    }

    for &fh in &author_fn_handles {
        let func = &mut module.functions[fh];
        instrument_function_loops(func, iters_gv, aborted_gv, max_iters);
    }

    let mut validator = Validator::new(ValidationFlags::all(), Capabilities::empty());
    let info = validator
        .validate(&module)
        .map_err(|e| anyhow::anyhow!("naga validation error after hardening: {e:?}"))?;

    let wgsl_text = wgsl_out::write_string(&module, &info, wgsl_out::WriterFlags::empty())
        .map_err(|e| anyhow::anyhow!("naga wgsl emit error: {e:?}"))?;
    Ok(wgsl_text)
}

fn expanded_fn_cost(
    module: &naga::Module,
    fh: Handle<Function>,
    fn_costs: &mut std::collections::HashMap<Handle<Function>, usize>,
    visiting: &mut std::collections::HashSet<Handle<Function>>,
) -> Result<usize> {
    if let Some(&cached) = fn_costs.get(&fh) {
        return Ok(cached);
    }
    ensure!(
        visiting.insert(fh),
        "author WGSL may not contain recursive function calls"
    );
    let cost = expanded_block_cost(module, &module.functions[fh].body, fn_costs, visiting)?;
    visiting.remove(&fh);
    fn_costs.insert(fh, cost);
    Ok(cost)
}

fn expanded_block_cost(
    module: &naga::Module,
    block: &Block,
    fn_costs: &mut std::collections::HashMap<Handle<Function>, usize>,
    visiting: &mut std::collections::HashSet<Handle<Function>>,
) -> Result<usize> {
    let mut cost = 1usize;
    for stmt in block.iter() {
        cost = cost.saturating_add(1);
        match stmt {
            Statement::Block(b) => {
                cost = cost.saturating_add(expanded_block_cost(module, b, fn_costs, visiting)?);
            }
            Statement::If { accept, reject, .. } => {
                cost =
                    cost.saturating_add(expanded_block_cost(module, accept, fn_costs, visiting)?);
                cost =
                    cost.saturating_add(expanded_block_cost(module, reject, fn_costs, visiting)?);
            }
            Statement::Switch { cases, .. } => {
                for c in cases {
                    cost = cost
                        .saturating_add(expanded_block_cost(module, &c.body, fn_costs, visiting)?);
                }
            }
            Statement::Loop {
                body, continuing, ..
            } => {
                cost = cost.saturating_add(expanded_block_cost(module, body, fn_costs, visiting)?);
                cost = cost
                    .saturating_add(expanded_block_cost(module, continuing, fn_costs, visiting)?);
            }
            Statement::Call { function, .. } => {
                let callee = expanded_fn_cost(module, *function, fn_costs, visiting)?;
                cost = cost.saturating_add(callee);
            }
            _ => {}
        }
        ensure!(
            cost <= MAX_EXPANDED_CALL_COST,
            "author WGSL helper call graph exceeds expanded execution budget ({MAX_EXPANDED_CALL_COST})"
        );
    }
    Ok(cost)
}

fn validate_block(block: &Block, stmt_count: &mut usize) -> Result<()> {
    for stmt in block.iter() {
        *stmt_count += 1;
        match stmt {
            Statement::Atomic { .. } => bail!("author WGSL may not use atomics"),
            Statement::ControlBarrier(_) | Statement::MemoryBarrier(_) => {
                bail!("author WGSL may not use barriers")
            }
            Statement::WorkGroupUniformLoad { .. } => {
                bail!("author WGSL may not use workgroupUniformLoad")
            }
            Statement::Block(b) => validate_block(b, stmt_count)?,
            Statement::If { accept, reject, .. } => {
                validate_block(accept, stmt_count)?;
                validate_block(reject, stmt_count)?;
            }
            Statement::Switch { cases, .. } => {
                for c in cases {
                    validate_block(&c.body, stmt_count)?;
                }
            }
            Statement::Loop {
                body, continuing, ..
            } => {
                validate_block(body, stmt_count)?;
                validate_block(continuing, stmt_count)?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn instrument_function_loops(
    func: &mut Function,
    iters_gv: Handle<naga::GlobalVariable>,
    aborted_gv: Handle<naga::GlobalVariable>,
    max_iters: u32,
) {
    let mut body = std::mem::take(&mut func.body);
    instrument_block(
        &mut body,
        &mut func.expressions,
        iters_gv,
        aborted_gv,
        max_iters,
    );
    func.body = body;
}

fn instrument_block(
    block: &mut Block,
    exprs: &mut naga::Arena<Expression>,
    iters_gv: Handle<naga::GlobalVariable>,
    aborted_gv: Handle<naga::GlobalVariable>,
    max_iters: u32,
) {
    let mut out = Block::new();
    for (stmt, span) in std::mem::take(block).span_into_iter() {
        match stmt {
            Statement::Block(mut b) => {
                instrument_block(&mut b, exprs, iters_gv, aborted_gv, max_iters);
                out.push(Statement::Block(b), span);
            }
            Statement::If {
                condition,
                mut accept,
                mut reject,
            } => {
                instrument_block(&mut accept, exprs, iters_gv, aborted_gv, max_iters);
                instrument_block(&mut reject, exprs, iters_gv, aborted_gv, max_iters);
                out.push(
                    Statement::If {
                        condition,
                        accept,
                        reject,
                    },
                    span,
                );
            }
            Statement::Switch {
                selector,
                mut cases,
            } => {
                for c in &mut cases {
                    instrument_block(&mut c.body, exprs, iters_gv, aborted_gv, max_iters);
                }
                out.push(Statement::Switch { selector, cases }, span);
            }
            Statement::Loop {
                mut body,
                mut continuing,
                break_if,
            } => {
                instrument_block(&mut body, exprs, iters_gv, aborted_gv, max_iters);
                instrument_block(&mut continuing, exprs, iters_gv, aborted_gv, max_iters);

                let mut guarded = Block::new();
                let iters_ptr = exprs.append(Expression::GlobalVariable(iters_gv), Span::UNDEFINED);
                let aborted_ptr =
                    exprs.append(Expression::GlobalVariable(aborted_gv), Span::UNDEFINED);
                let one = exprs.append(Expression::Literal(Literal::U32(1)), Span::UNDEFINED);
                let limit = exprs.append(
                    Expression::Literal(Literal::U32(max_iters)),
                    Span::UNDEFINED,
                );
                let true_lit =
                    exprs.append(Expression::Literal(Literal::Bool(true)), Span::UNDEFINED);

                let cur_iters =
                    exprs.append(Expression::Load { pointer: iters_ptr }, Span::UNDEFINED);
                let next_iters = exprs.append(
                    Expression::Binary {
                        op: BinaryOperator::Add,
                        left: cur_iters,
                        right: one,
                    },
                    Span::UNDEFINED,
                );
                let cur_aborted = exprs.append(
                    Expression::Load {
                        pointer: aborted_ptr,
                    },
                    Span::UNDEFINED,
                );
                let exceeded = exprs.append(
                    Expression::Binary {
                        op: BinaryOperator::Greater,
                        left: next_iters,
                        right: limit,
                    },
                    Span::UNDEFINED,
                );
                let should_break = exprs.append(
                    Expression::Binary {
                        op: BinaryOperator::LogicalOr,
                        left: exceeded,
                        right: cur_aborted,
                    },
                    Span::UNDEFINED,
                );

                guarded.push(
                    Statement::Emit(naga::Range::new_from_bounds(cur_iters, cur_iters)),
                    Span::UNDEFINED,
                );
                guarded.push(
                    Statement::Emit(naga::Range::new_from_bounds(next_iters, next_iters)),
                    Span::UNDEFINED,
                );
                guarded.push(
                    Statement::Store {
                        pointer: iters_ptr,
                        value: next_iters,
                    },
                    Span::UNDEFINED,
                );
                guarded.push(
                    Statement::Emit(naga::Range::new_from_bounds(cur_aborted, should_break)),
                    Span::UNDEFINED,
                );

                let mut accept = Block::new();
                accept.push(
                    Statement::Store {
                        pointer: aborted_ptr,
                        value: true_lit,
                    },
                    Span::UNDEFINED,
                );
                accept.push(Statement::Break, Span::UNDEFINED);

                guarded.push(
                    Statement::If {
                        condition: should_break,
                        accept,
                        reject: Block::new(),
                    },
                    Span::UNDEFINED,
                );

                for (inner, inner_span) in body.span_into_iter() {
                    guarded.push(inner, inner_span);
                }

                out.push(
                    Statement::Loop {
                        body: guarded,
                        continuing,
                        break_if,
                    },
                    span,
                );
            }
            other => out.push(other, span),
        }
    }
    *block = out;
}
