//! WGSL validation/loop-hardening and `FilterRegistry` resolution tests.
use rawmakase_engine::develop::filters::FilterNoticeKind;
use rawmakase_extension_protocol::manifest::{
    Filter, FilterParam, FilterParamControl, FilterPassKind, FilterScope, FilterStage,
};
use rawmakase_filter_runtime::wgsl::compile_filter_wgsl;
use rawmakase_filter_runtime::{CompiledFilter, ExtensionStatus, FilterRegistry};
use rawmakase_model::model::filters::{FilterInstance, FilterStage as ModelStage};
use rawmakase_model::model::recipe::Recipe;
use serde_json::json;
use std::collections::BTreeMap;

/// Minimal valid ABI v1 WASM binary (returns 0 from `apply_pass`, no imports).
fn minimal_valid_wasm() -> Vec<u8> {
    let mut w = Vec::new();
    w.extend_from_slice(b"\0asm\x01\0\0\0");
    // Type section: 0:()->i32, 1:(i32,i32)->i32, 2:(i32,i32,i32)->(), 3:(8xi32)->i32
    let ty = [
        4, // count
        0x60, 0, 1, 0x7f, // 0
        0x60, 2, 0x7f, 0x7f, 1, 0x7f, // 1
        0x60, 3, 0x7f, 0x7f, 0x7f, 0, // 2
        0x60, 8, 0x7f, 0x7f, 0x7f, 0x7f, 0x7f, 0x7f, 0x7f, 0x7f, 1, 0x7f, // 3
    ];
    w.push(1);
    w.push(ty.len() as u8);
    w.extend_from_slice(&ty);
    // Function section
    let funcs = [4, 0, 1, 2, 3];
    w.push(3);
    w.push(funcs.len() as u8);
    w.extend_from_slice(&funcs);
    // Memory section: 1 page
    w.extend_from_slice(&[5, 3, 1, 0, 1]);
    // Export section
    let mut exp = Vec::new();
    exp.push(5);
    for (name, kind, idx) in [
        ("memory", 2u8, 0u8),
        ("rawmakase_filter_abi", 0, 0),
        ("alloc", 0, 1),
        ("dealloc", 0, 2),
        ("apply_pass", 0, 3),
    ] {
        exp.push(name.len() as u8);
        exp.extend_from_slice(name.as_bytes());
        exp.push(kind);
        exp.push(idx);
    }
    w.push(7);
    w.push(exp.len() as u8);
    w.extend_from_slice(&exp);
    // Code section
    let bodies: [&[u8]; 4] = [
        &[0, 0x41, 1, 0x0b],          // abi -> 1
        &[0, 0x41, 0x80, 0x08, 0x0b], // alloc -> 1024
        &[0, 0x0b],                   // dealloc
        &[0, 0x41, 0, 0x0b],          // apply_pass -> 0
    ];
    let mut code = vec![4u8];
    for b in bodies {
        code.push(b.len() as u8);
        code.extend_from_slice(b);
    }
    w.push(10);
    w.push(code.len() as u8);
    w.extend_from_slice(&code);
    w
}

fn sample_filter(hdr: bool) -> Filter {
    Filter {
        id: "warm".into(),
        name: "Warmth".into(),
        description: None,
        stage: FilterStage::Display,
        scope: FilterScope::Both,
        mask_blend: None,
        hdr,
        params_version: 1,
        kind: Some(FilterPassKind::Point),
        reach: None,
        entry: None,
        gpu: "filters/warm.wgsl".into(),
        cpu: "filters/warm.wasm".into(),
        buffers: Vec::new(),
        passes: Vec::new(),
        params: vec![FilterParam {
            id: "amount".into(),
            name: "Amount".into(),
            control: FilterParamControl::Slider([0.0, 1.0]),
            default: json!(0.5),
            step: None,
            unit: None,
            centred: false,
            help: None,
            section: None,
            visible_when: None,
        }],
    }
}

#[test]
fn wgsl_hardening_instruments_nested_helper_loops_and_injects_nan_guard() {
    let filter = sample_filter(true);
    let author_wgsl = r#"
fn nested_spin(n: u32) -> f32 {
    var acc = 0.0;
    for (var i = 0u; i < n; i = i + 1u) {
        for (var j = 0u; j < n; j = j + 1u) {
            acc = acc + 0.001;
        }
    }
    return acc;
}

fn apply(pos: vec2<u32>) -> vec4<f32> {
    let s = sample_in0(0, 0);
    let extra = nested_spin(1000u);
    return vec4<f32>(s.rgb * (1.0 + p.amount * extra), 1.0);
}
"#;
    let prog = compile_filter_wgsl(&filter, author_wgsl).unwrap();
    assert_eq!(prog.passes_f32_mask.len(), 1);
    assert_eq!(prog.passes_u8_mask.len(), 1);
    let wgsl = &prog.passes_f32_mask[0].wgsl;
    assert!(wgsl.contains("_rm_iters"), "missing _rm_iters counter");
    assert!(wgsl.contains("_rm_aborted"), "missing _rm_aborted flag");
    assert!(
        wgsl.contains("0x7f800000") || wgsl.contains("2139095040"),
        "missing IEEE-754 NaN/Inf check"
    );
    // Re-parse emitted WGSL through naga to confirm 100% valid WGSL output.
    let reparsed = naga::front::wgsl::parse_str(wgsl).expect("emitted WGSL must re-parse");
    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::empty(),
    );
    validator
        .validate(&reparsed)
        .expect("emitted WGSL must validate");
}

#[test]
fn wgsl_validator_rejects_forbidden_globals_entries_and_barriers() {
    let filter = sample_filter(true);
    let cases = [
        // Forbidden global binding
        r#"
@group(0) @binding(9) var<storage, read_write> evil: array<u32>;
fn apply(pos: vec2<u32>) -> vec4<f32> { return sample_in0(0, 0); }
"#,
        // Forbidden user compute entry point
        r#"
@compute @workgroup_size(1) fn evil() {}
fn apply(pos: vec2<u32>) -> vec4<f32> { return sample_in0(0, 0); }
"#,
        // Forbidden user private global
        r#"
var<private> leak: f32 = 1.0;
fn apply(pos: vec2<u32>) -> vec4<f32> { return vec4<f32>(leak, 0.0, 0.0, 1.0); }
"#,
        // Forbidden workgroup barrier
        r#"
fn apply(pos: vec2<u32>) -> vec4<f32> {
    workgroupBarrier();
    return sample_in0(0, 0);
}
"#,
    ];
    for (i, src) in cases.iter().enumerate() {
        assert!(
            compile_filter_wgsl(&filter, src).is_err(),
            "case {i} must be rejected"
        );
    }
}

#[test]
fn registry_resolves_all_five_filter_states_and_invalidates_cache_key() {
    let wgsl = r#"
fn apply(pos: vec2<u32>) -> vec4<f32> {
    let s = sample_in0(0, 0);
    return vec4<f32>(s.rgb * (1.0 + p.amount), 1.0);
}
"#;
    let wasm = minimal_valid_wasm();
    let f_sdr_only = sample_filter(false);
    let compiled =
        CompiledFilter::compile_from_bytes("dev.test.ext", "Test Ext", &f_sdr_only, &wasm, wgsl)
            .unwrap();
    let digest = compiled.content_digest;

    let reg = FilterRegistry::new();
    reg.insert(compiled);

    let mut recipe = Recipe::default();
    recipe.filters.push(FilterInstance {
        instance_id: "inst-1".into(),
        extension_id: "dev.test.ext".into(),
        filter_id: "warm".into(),
        enabled: true,
        stage: ModelStage::Display,
        params_version: 1,
        seed: 7,
        params: BTreeMap::from([("amount".into(), json!(0.25))]),
    });

    let enabled_status = |id: &str| match id {
        "dev.test.ext" => ExtensionStatus::Enabled {
            extension_name: "Test Ext".into(),
        },
        "dev.bad.ext" => ExtensionStatus::Incompatible {
            extension_name: "Bad Ext".into(),
            reason: "requires RAWmakase >=0.99".into(),
        },
        _ => ExtensionStatus::Missing,
    };
    let disabled_status = |id: &str| match id {
        "dev.test.ext" => ExtensionStatus::Disabled {
            extension_name: "Test Ext".into(),
        },
        _ => ExtensionStatus::Missing,
    };

    // 1. Enabled
    let r_enabled = reg.resolve_filters(&recipe, &enabled_status);
    assert_eq!(r_enabled.display.len(), 1);
    assert!(r_enabled.notices.is_empty());

    // 2. Disabled extension STILL RENDERS from pure data + emits DisabledExtension notice + changes cache_key
    let r_disabled = reg.resolve_filters(&recipe, &disabled_status);
    assert_eq!(r_disabled.display.len(), 1);
    assert_eq!(r_disabled.notices.len(), 1);
    assert_eq!(
        r_disabled.notices[0].kind,
        FilterNoticeKind::DisabledExtension
    );
    assert_ne!(r_enabled.cache_key, r_disabled.cache_key);

    // 3. Re-enable, then disable GPU for digest -> cache_key changes without Recipe changing
    let r_before_gpu = reg.resolve_filters(&recipe, &enabled_status);
    assert!(!r_before_gpu.any_gpu_disabled());
    reg.disable_gpu_digest(digest, "simulated GPU fault".into());
    let r_after_gpu = reg.resolve_filters(&recipe, &enabled_status);
    assert!(r_after_gpu.any_gpu_disabled());
    assert_ne!(r_before_gpu.cache_key, r_after_gpu.cache_key);

    // 4. HDR edit + hdr=false filter -> skipped in BOTH HDR master & SDR rendition
    recipe.hdr.enabled = true;
    let r_hdr = reg.resolve_filters(&recipe, &enabled_status);
    assert!(r_hdr.is_hdr_edit);
    assert!(r_hdr.display.is_empty());
    assert_eq!(r_hdr.notices.len(), 1);
    assert_eq!(r_hdr.notices[0].kind, FilterNoticeKind::HdrUnsupported);

    // 5. Missing extension -> skipped non-destructively with MissingExtension notice
    recipe.hdr.enabled = false;
    recipe.filters[0].extension_id = "dev.missing.ext".into();
    let r_missing = reg.resolve_filters(&recipe, &enabled_status);
    assert!(r_missing.display.is_empty());
    assert_eq!(
        r_missing.notices[0].kind,
        FilterNoticeKind::MissingExtension
    );

    // 6. Incompatible extension -> skipped with IncompatibleExtension notice
    recipe.filters[0].extension_id = "dev.bad.ext".into();
    let r_incompat = reg.resolve_filters(&recipe, &enabled_status);
    assert!(r_incompat.display.is_empty());
    assert_eq!(
        r_incompat.notices[0].kind,
        FilterNoticeKind::IncompatibleExtension
    );

    // 7. Downgraded extension (params_version > manifest) with DisabledExtension status:
    //    blocking IncompatibleExtension must NOT be shadowed by DisabledExtension, and
    //    cache_key must differ from healthy render!
    recipe.filters[0].extension_id = "dev.test.ext".into();
    recipe.filters[0].params_version = 99;
    let r_downgraded = reg.resolve_filters(&recipe, &disabled_status);
    assert!(r_downgraded.display.is_empty());
    assert_eq!(r_downgraded.notices.len(), 1);
    assert_eq!(
        r_downgraded.notices[0].kind,
        FilterNoticeKind::IncompatibleExtension
    );
    assert_ne!(r_downgraded.cache_key, r_disabled.cache_key);
    assert_ne!(r_downgraded.cache_key, r_enabled.cache_key);
}

#[test]
fn wgsl_rejects_pipeline_overrides_and_exponential_helper_call_graphs() {
    let filter = sample_filter(true);

    let with_override = r#"
override boom: u32 = 1u;
fn apply(_px: vec2<u32>) -> vec4<f32> {
    let s = sample_in0(0, 0);
    return vec4<f32>(s.rgb * f32(boom), 1.0);
}
"#;
    let err = compile_filter_wgsl(&filter, with_override).unwrap_err();
    assert!(
        err.to_string().contains("override"),
        "expected override rejection, got: {err:#}"
    );

    // 2^20 exponential helper call DAG ("billion laughs" without loops)
    let mut dag = String::from("fn f0(x: f32) -> f32 { return x + 0.0001; }\n");
    for i in 1..=20 {
        dag.push_str(&format!(
            "fn f{i}(x: f32) -> f32 {{ return f{p}(x) + f{p}(x); }}\n",
            p = i - 1
        ));
    }
    dag.push_str(
        "fn apply(_px: vec2<u32>) -> vec4<f32> { let s = sample_in0(0, 0); return vec4<f32>(s.rgb * f20(1.0), 1.0); }\n",
    );
    let err = compile_filter_wgsl(&filter, &dag).unwrap_err();
    assert!(
        err.to_string().contains("call graph") || err.to_string().contains("execution budget"),
        "expected call-graph expansion rejection, got: {err:#}"
    );

    // Confirm the `cargo rawmakase new --template filter` WGSL compiles cleanly.
    let scaffold_wgsl = r#"
fn apply(_px: vec2<u32>) -> vec4<f32> {
    let src = sample_in0(0, 0);
    let k = clamp(p.amount / 100.0, 0.0, 1.0);
    let lab = rec2020_to_oklab(src.rgb);
    let warm = oklab_to_rec2020(vec3<f32>(lab.x, lab.y + 0.02 * k, lab.z + 0.03 * k));
    return vec4<f32>(mix(src.rgb, warm, k), 1.0);
}
"#;
    let compiled = compile_filter_wgsl(&filter, scaffold_wgsl)
        .expect("scaffolded FILTER_WGSL template must compile cleanly");
    assert!(
        compiled.passes_u8_mask[0].wgsl.contains("_rm_fault_bit"),
        "compiled WGSL must use _rm_fault_bit for fault mask"
    );
    assert!(
        compiled.passes_u8_mask[0].wgsl.contains("out.w = 1f;")
            || compiled.passes_u8_mask[0].wgsl.contains("out.a = 1.0;"),
        "final pass must normalize output alpha to 1.0, got:\n{}",
        compiled.passes_u8_mask[0].wgsl
    );
}

#[test]
fn compile_rejects_unpersistable_default_params_and_distinguishes_removed_filter() {
    use rawmakase_extension_protocol::manifest::{FilterParam, FilterParamControl};
    use rawmakase_filter_runtime::{CompiledFilter, ExtensionStatus, FilterRegistry};
    use rawmakase_model::model::filters::{FilterInstance, FilterStage};
    use rawmakase_model::model::recipe::Recipe;
    use std::collections::BTreeMap;

    // 1. Oversized default parameter (> 64 KiB JSON) must be rejected at compile time.
    let huge = "x".repeat(70_000);
    let mut oversized = sample_filter(false);
    oversized.params = vec![FilterParam {
        id: "stock".into(),
        name: "Stock".into(),
        help: None,
        section: None,
        control: FilterParamControl::Choice(vec![huge.clone()]),
        default: serde_json::json!(huge),
        step: None,
        unit: None,
        centred: false,
        visible_when: None,
    }];
    let err = CompiledFilter::compile_from_bytes(
        "dev.test.ext",
        "Test Ext",
        &oversized,
        &[],
        "fn apply(_px: vec2<u32>) -> vec4<f32> { return sample_in0(0, 0); }",
    )
    .err()
    .expect("oversized default params must be rejected");
    assert!(
        err.to_string().contains("persistence limits"),
        "unexpected error: {err:#}"
    );

    // 2. Installed extension that no longer provides a saved filter id must not claim
    // the extension isn't installed.
    let registry = FilterRegistry::default();
    let mut recipe = Recipe::default();
    recipe.filters.push(FilterInstance {
        instance_id: "i-1".into(),
        extension_id: "dev.test.ext".into(),
        filter_id: "retired-glow".into(),
        enabled: true,
        stage: FilterStage::Display,
        params_version: 1,
        seed: 1,
        params: BTreeMap::new(),
    });
    let resolved = registry.resolve_filters(&recipe, &|id| {
        if id == "dev.test.ext" {
            ExtensionStatus::Enabled {
                extension_name: "Test Optics".into(),
            }
        } else {
            ExtensionStatus::Missing
        }
    });
    assert_eq!(resolved.notices.len(), 1);
    assert!(
        resolved.notices[0]
            .message
            .contains("Test Optics no longer provides filter retired-glow"),
        "unexpected notice: {}",
        resolved.notices[0].message
    );
}
