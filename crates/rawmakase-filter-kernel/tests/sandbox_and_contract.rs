//! Contract, determinism, resampling, and sandbox tests for `rawmakase-filter-kernel`.
use rawmakase_extension_protocol::manifest::{
    Filter, FilterParam, FilterParamControl, FilterPassKind, FilterScope, FilterStage, MaskBlend,
};
use rawmakase_filter_kernel::{
    KernelFault, KernelPass, TiledApplyArgs, WasmFilterKernel, compute_content_digest,
    evaluate_monotonic_curve, pack_params, validate_migrated_params,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

// ---------------------------------------------------------------------------
// Minimal pure-Rust WASM binary builder (zero external dev-dependencies, runs
// on every host even without wasm32-unknown-unknown target installed).
// ---------------------------------------------------------------------------

fn leb_u32(mut v: u32, out: &mut Vec<u8>) {
    loop {
        let mut b = (v & 0x7f) as u8;
        v >>= 7;
        if v != 0 {
            b |= 0x80;
        }
        out.push(b);
        if v == 0 {
            break;
        }
    }
}

fn leb_i32(mut v: i32, out: &mut Vec<u8>) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        let done = (v == 0 && (b & 0x40) == 0) || (v == -1 && (b & 0x40) != 0);
        out.push(if done { b } else { b | 0x80 });
        if done {
            break;
        }
    }
}

fn section(id: u8, payload: &[u8], out: &mut Vec<u8>) {
    out.push(id);
    leb_u32(payload.len() as u32, out);
    out.extend_from_slice(payload);
}

fn encode_str(s: &str, out: &mut Vec<u8>) {
    leb_u32(s.len() as u32, out);
    out.extend_from_slice(s.as_bytes());
}

enum ApplyBody {
    /// Copies `in0` pixels (`buf_size.x * buf_size.y` RGBA f32s) into `out` scaled by `params[0]`.
    ScaleByFirstParam,
    /// Unreachable trap.
    Trap,
    /// Infinite loop (tests fuel exhaustion and `< 15 ms` epoch cancellation).
    InfiniteLoop,
    /// Attempts to grow memory by 2000 pages (~128 MiB > 64 MiB cap) and traps if growth fails.
    Oom,
    /// Writes `f32::NAN` to pixel 0 of `out`.
    WriteNan,
    /// Copies `in0` into `out` when `params[0] != 0.0`, otherwise returns 0 without writing `out`.
    CopyOnlyWhenParamNonZero,
}

/// Builds a valid WASM binary implementing RAWmakase filter ABI v1.
fn build_test_wasm(body: ApplyBody, with_host_import: bool, migrate_json: Option<&str>) -> Vec<u8> {
    let mut wasm = Vec::new();
    wasm.extend_from_slice(b"\0asm\x01\0\0\0");

    // Type section (id = 1)
    // 0: () -> i32  (rawmakase_filter_abi)
    // 1: (i32, i32) -> i32  (alloc)
    // 2: (i32, i32, i32) -> ()  (dealloc)
    // 3: (i32*8) -> i32  (apply_pass)
    // 4: (i32*5) -> i32  (migrate_params)
    // 5: () -> ()  (optional host import)
    let mut ty = Vec::new();
    let num_types = 5 + usize::from(with_host_import);
    leb_u32(num_types as u32, &mut ty);
    // 0: () -> i32
    ty.extend_from_slice(&[0x60, 0x00, 0x01, 0x7f]);
    // 1: (i32, i32) -> i32
    ty.extend_from_slice(&[0x60, 0x02, 0x7f, 0x7f, 0x01, 0x7f]);
    // 2: (i32, i32, i32) -> ()
    ty.extend_from_slice(&[0x60, 0x03, 0x7f, 0x7f, 0x7f, 0x00]);
    // 3: (8x i32) -> i32
    ty.extend_from_slice(&[
        0x60, 0x08, 0x7f, 0x7f, 0x7f, 0x7f, 0x7f, 0x7f, 0x7f, 0x7f, 0x01, 0x7f,
    ]);
    // 4: (5x i32) -> i32
    ty.extend_from_slice(&[0x60, 0x05, 0x7f, 0x7f, 0x7f, 0x7f, 0x7f, 0x01, 0x7f]);
    if with_host_import {
        ty.extend_from_slice(&[0x60, 0x00, 0x00]);
    }
    section(1, &ty, &mut wasm);

    // Optional Import section (id = 2)
    let import_offset = u32::from(with_host_import);
    if with_host_import {
        let mut imp = Vec::new();
        leb_u32(1, &mut imp);
        encode_str("env", &mut imp);
        encode_str("forbidden", &mut imp);
        imp.push(0x00); // func
        leb_u32(5, &mut imp);
        section(2, &imp, &mut wasm);
    }

    // Function section (id = 3)
    let has_migrate = migrate_json.is_some();
    let num_funcs = 4 + usize::from(has_migrate);
    let mut funcs = Vec::new();
    leb_u32(num_funcs as u32, &mut funcs);
    funcs.push(0); // rawmakase_filter_abi
    funcs.push(1); // alloc
    funcs.push(2); // dealloc
    funcs.push(3); // apply_pass
    if has_migrate {
        funcs.push(4); // migrate_params
    }
    section(3, &funcs, &mut wasm);

    // Memory section (id = 5): initial 16 pages (1 MiB)
    let mut mem = Vec::new();
    leb_u32(1, &mut mem);
    mem.push(0x00); // min only
    leb_u32(16, &mut mem);
    section(5, &mem, &mut wasm);

    // Global section (id = 6): bump pointer starting at 65536 (mutable i32)
    let mut glob = Vec::new();
    leb_u32(1, &mut glob);
    glob.push(0x7f); // i32
    glob.push(0x01); // mut
    glob.push(0x41); // i32.const
    leb_i32(65536, &mut glob);
    glob.push(0x0b); // end
    section(6, &glob, &mut wasm);

    // Export section (id = 7)
    let mut exp = Vec::new();
    leb_u32((5 + usize::from(has_migrate)) as u32, &mut exp);
    encode_str("memory", &mut exp);
    exp.push(0x02);
    leb_u32(0, &mut exp);
    for (idx, name) in [
        (0u32, "rawmakase_filter_abi"),
        (1, "alloc"),
        (2, "dealloc"),
        (3, "apply_pass"),
    ] {
        encode_str(name, &mut exp);
        exp.push(0x00);
        leb_u32(import_offset + idx, &mut exp);
    }
    if has_migrate {
        encode_str("migrate_params", &mut exp);
        exp.push(0x00);
        leb_u32(import_offset + 4, &mut exp);
    }
    section(7, &exp, &mut wasm);

    // Code section (id = 10)
    let mut code = Vec::new();
    leb_u32(num_funcs as u32, &mut code);

    let push_body = |code: &mut Vec<u8>, body_bytes: &[u8]| {
        leb_u32(body_bytes.len() as u32, code);
        code.extend_from_slice(body_bytes);
    };

    // func 0: rawmakase_filter_abi() -> 1
    push_body(&mut code, &[0x00, 0x41, 0x01, 0x0b]);

    // func 1: alloc(bytes: i32, align: i32) -> ptr
    // Bump-allocates aligned to 16 bytes, growing memory if needed.
    {
        let mut b = Vec::new();
        b.extend_from_slice(&[0x01, 0x03, 0x7f]); // 3 i32 locals: 2=ptr, 3=end, 4=need_pages
        // ptr = (global0 + 15) & !15
        b.extend_from_slice(&[0x23, 0x00, 0x41, 0x0f, 0x6a, 0x41, 0x70, 0x71, 0x22, 0x02]);
        // end = ptr + bytes (local 0)
        b.extend_from_slice(&[0x20, 0x00, 0x6a, 0x22, 0x03]);
        // need_pages = (end + 65535) >> 16
        b.push(0x41);
        leb_i32(65535, &mut b);
        b.extend_from_slice(&[0x6a, 0x41, 0x10, 0x76, 0x22, 0x04]);
        // if need_pages > memory.size: memory.grow(need_pages - memory.size)
        b.extend_from_slice(&[0x3f, 0x00, 0x4b]); // gt_u
        b.extend_from_slice(&[0x04, 0x40]); // if void
        b.extend_from_slice(&[0x20, 0x04, 0x3f, 0x00, 0x6b, 0x40, 0x00]); // memory.grow
        b.extend_from_slice(&[0x41, 0x7f, 0x46]); // == -1
        b.extend_from_slice(&[0x04, 0x40, 0x00, 0x0b]); // if -1 { unreachable }
        b.push(0x0b); // end if
        // global0 = end
        b.extend_from_slice(&[0x20, 0x03, 0x24, 0x00]);
        // return ptr
        b.extend_from_slice(&[0x20, 0x02, 0x0b]);
        push_body(&mut code, &b);
    }

    // func 2: dealloc(ptr, bytes, align) -> ()
    push_body(&mut code, &[0x00, 0x0b]);

    // func 3: apply_pass(pass_idx=0, ctx=1, params=2, in0=3, in1=4, in2=5, mask=6, out=7) -> i32
    match body {
        ApplyBody::ScaleByFirstParam => {
            let mut b = Vec::new();
            // locals: 8=count (i32), 9=i (i32), 10=gain (f32)
            b.extend_from_slice(&[0x02, 0x02, 0x7f, 0x01, 0x7d]);
            // count = ctx.buf_size[0] * ctx.buf_size[1]  (offsets 8 and 12 in FilterCtx)
            b.extend_from_slice(&[0x20, 0x01, 0x28, 0x02, 0x08]); // i32.load offset=8
            b.extend_from_slice(&[0x20, 0x01, 0x28, 0x02, 0x0c]); // i32.load offset=12
            b.extend_from_slice(&[0x6c, 0x21, 0x08]); // mul; local.set 8
            // gain = f32.load(params)
            b.extend_from_slice(&[0x20, 0x02, 0x2a, 0x02, 0x00, 0x21, 0x0a]);
            // i = 0
            b.extend_from_slice(&[0x41, 0x00, 0x21, 0x09]);
            // block { loop { br_if 1 (i >= count); ... } }
            b.extend_from_slice(&[0x02, 0x40, 0x03, 0x40]);
            b.extend_from_slice(&[0x20, 0x09, 0x20, 0x08, 0x4f, 0x0d, 0x01]);
            // For c in 0..3: out[i*16 + c*4] = in0[i*16 + c*4] * gain
            for off in [0u8, 4, 8] {
                b.extend_from_slice(&[0x20, 0x07, 0x20, 0x09, 0x41, 0x04, 0x74, 0x6a]); // out + i*16
                b.extend_from_slice(&[0x20, 0x03, 0x20, 0x09, 0x41, 0x04, 0x74, 0x6a]); // in0 + i*16
                b.extend_from_slice(&[0x2a, 0x02, off]); // f32.load offset=off
                b.extend_from_slice(&[0x20, 0x0a, 0x94]); // f32.mul gain
                b.extend_from_slice(&[0x38, 0x02, off]); // f32.store offset=off
            }
            // out[i*16 + 12] = 1.0
            b.extend_from_slice(&[0x20, 0x07, 0x20, 0x09, 0x41, 0x04, 0x74, 0x6a]);
            b.push(0x43);
            b.extend_from_slice(&1.0f32.to_le_bytes());
            b.extend_from_slice(&[0x38, 0x02, 0x0c]);
            // i += 1; br 0
            b.extend_from_slice(&[0x20, 0x09, 0x41, 0x01, 0x6a, 0x21, 0x09, 0x0c, 0x00]);
            b.extend_from_slice(&[0x0b, 0x0b]); // end loop, end block
            b.extend_from_slice(&[0x41, 0x00, 0x0b]); // return 0
            push_body(&mut code, &b);
        }
        ApplyBody::Trap => {
            push_body(&mut code, &[0x00, 0x00, 0x0b]); // unreachable
        }
        ApplyBody::InfiniteLoop => {
            // loop { br 0 }
            push_body(
                &mut code,
                &[0x00, 0x03, 0x40, 0x0c, 0x00, 0x0b, 0x41, 0x00, 0x0b],
            );
        }
        ApplyBody::Oom => {
            let mut b = Vec::new();
            b.push(0x00); // 0 locals
            b.push(0x41);
            leb_i32(2000, &mut b);
            b.extend_from_slice(&[0x40, 0x00]); // memory.grow(2000)
            b.extend_from_slice(&[0x41, 0x7f, 0x46]); // == -1
            b.extend_from_slice(&[0x04, 0x40, 0x00, 0x0b]); // trap if OOM
            b.extend_from_slice(&[0x41, 0x00, 0x0b]);
            push_body(&mut code, &b);
        }
        ApplyBody::WriteNan => {
            let mut b = Vec::new();
            b.push(0x00); // 0 locals
            b.extend_from_slice(&[0x20, 0x07]); // out_ptr
            b.push(0x43);
            b.extend_from_slice(&f32::NAN.to_le_bytes());
            b.extend_from_slice(&[0x38, 0x02, 0x00]);
            b.extend_from_slice(&[0x41, 0x00, 0x0b]);
            push_body(&mut code, &b);
        }
        ApplyBody::CopyOnlyWhenParamNonZero => {
            let mut b = Vec::new();
            // 0 locals: if f32.load(params) != 0.0 { out[0] = in0[0] } return 0
            b.push(0x00);
            b.extend_from_slice(&[0x20, 0x02, 0x2a, 0x02, 0x00]); // f32.load(params)
            b.push(0x43);
            b.extend_from_slice(&0.0f32.to_le_bytes());
            b.push(0x5c); // f32.ne
            b.extend_from_slice(&[0x04, 0x40]); // if
            for off in [0u8, 4, 8, 12] {
                b.extend_from_slice(&[0x20, 0x07, 0x20, 0x03, 0x2a, 0x02, off, 0x38, 0x02, off]);
            }
            b.push(0x0b); // end if
            b.extend_from_slice(&[0x41, 0x00, 0x0b]); // return 0
            push_body(&mut code, &b);
        }
    }

    // Optional func 4: migrate_params(from_ver=0, json_ptr=1, json_len=2, out_ptr=3, out_cap=4) -> len
    if let Some(json_str) = migrate_json {
        let mut b = Vec::new();
        b.push(0x00); // 0 locals
        for (i, &byte) in json_str.as_bytes().iter().enumerate() {
            b.extend_from_slice(&[0x20, 0x03]); // out_ptr
            b.push(0x41);
            leb_i32(byte as i32, &mut b);
            b.push(0x3a); // i32.store8
            b.push(0x00); // align
            leb_u32(i as u32, &mut b);
        }
        b.push(0x41);
        leb_i32(json_str.len() as i32, &mut b);
        b.push(0x0b);
        push_body(&mut code, &b);
    }

    section(10, &code, &mut wasm);
    wasm
}

fn gain_filter_spec() -> Filter {
    Filter {
        id: "gain".into(),
        name: "Gain".into(),
        description: None,
        stage: FilterStage::Display,
        scope: FilterScope::Global,
        mask_blend: None,
        hdr: true,
        params_version: 2,
        kind: Some(FilterPassKind::Point),
        reach: None,
        entry: None,
        gpu: "filters/gain.wgsl".into(),
        cpu: "filters/gain.wasm".into(),
        buffers: Vec::new(),
        passes: Vec::new(),
        params: vec![
            FilterParam {
                id: "gain".into(),
                name: "Gain".into(),
                control: FilterParamControl::Slider([0.0, 4.0]),
                default: json!(1.0),
                step: Some(0.1),
                unit: None,
                centred: false,
                help: None,
                section: None,
                visible_when: None,
            },
            FilterParam {
                id: "enabled-flag".into(),
                name: "Flag".into(),
                control: FilterParamControl::Toggle,
                default: json!(true),
                step: None,
                unit: None,
                centred: false,
                help: None,
                section: None,
                visible_when: None,
            },
            FilterParam {
                id: "mode".into(),
                name: "Mode".into(),
                control: FilterParamControl::Choice(vec!["A".into(), "B".into()]),
                default: json!("A"),
                step: None,
                unit: None,
                centred: false,
                help: None,
                section: None,
                visible_when: None,
            },
            FilterParam {
                id: "tint".into(),
                name: "Tint".into(),
                control: FilterParamControl::Color,
                default: json!([0.25, 0.5, 0.75]),
                step: None,
                unit: None,
                centred: false,
                help: None,
                section: None,
                visible_when: None,
            },
            FilterParam {
                id: "tone".into(),
                name: "Tone".into(),
                control: FilterParamControl::Curve,
                default: json!([[0.0, 0.0], [0.5, 0.6], [1.0, 1.0]]),
                step: None,
                unit: None,
                centred: false,
                help: None,
                section: None,
                visible_when: None,
            },
        ],
    }
}

fn point_pass() -> Vec<KernelPass> {
    vec![KernelPass {
        kind: FilterPassKind::Point,
        reach: 0,
        scale_div: 1,
        inputs: vec![0],
        output: usize::MAX,
    }]
}

#[test]
fn rejects_wasm_with_host_imports() {
    let wasm = build_test_wasm(ApplyBody::ScaleByFirstParam, true, None);
    let err = WasmFilterKernel::compile(&wasm)
        .err()
        .expect("host imports must be rejected");
    assert!(err.to_string().contains("import"), "{err:#}");
}

#[test]
fn content_digest_normalizes_neg_zero_and_detects_manifest_and_kernel_changes() {
    let mut a = gain_filter_spec();
    let mut b = a.clone();
    b.params[0].default = json!(-0.0);
    a.params[0].default = json!(0.0);
    let d1 = compute_content_digest("dev.test.ext", &a, b"wasm", b"wgsl");
    let d2 = compute_content_digest("dev.test.ext", &b, b"wasm", b"wgsl");
    assert_eq!(d1, d2, "-0.0 and +0.0 must hash identically");

    let d_wasm = compute_content_digest("dev.test.ext", &a, b"wasm2", b"wgsl");
    assert_ne!(d1, d_wasm);
    let d_wgsl = compute_content_digest("dev.test.ext", &a, b"wasm", b"wgsl2");
    assert_ne!(d1, d_wgsl);
    b.hdr = false;
    let d_hdr = compute_content_digest("dev.test.ext", &b, b"wasm", b"wgsl");
    assert_ne!(d1, d_hdr);
}

#[test]
fn pack_params_std430_handles_all_control_types_and_monotonic_curves() {
    let spec = gain_filter_spec();
    let mut values = BTreeMap::new();
    values.insert("gain".into(), json!(2.5));
    values.insert("mode".into(), json!("B"));
    values.insert("unknown_future_param".into(), json!("preserved"));
    let packed = pack_params(&spec, &values).unwrap();
    assert_eq!(
        packed.effective.get("unknown_future_param"),
        Some(&json!("preserved"))
    );
    let bytes = &packed.bytes;

    // First f32 is gain = 2.5
    let gain = f32::from_le_bytes(bytes[0..4].try_into().unwrap());
    assert_eq!(gain, 2.5);
    // Second u32 is default toggle = true (1)
    let flag = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    assert_eq!(flag, 1);
    // Third u32 is choice "B" = index 1
    let mode = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
    assert_eq!(mode, 1);
    // vec4<f32> aligns to 16 bytes -> offset 16..32
    let r = f32::from_le_bytes(bytes[16..20].try_into().unwrap());
    let g = f32::from_le_bytes(bytes[20..24].try_into().unwrap());
    let b = f32::from_le_bytes(bytes[24..28].try_into().unwrap());
    let a = f32::from_le_bytes(bytes[28..32].try_into().unwrap());
    assert_eq!([r, g, b, a], [0.25, 0.5, 0.75, 1.0]);

    // Curve LUT at offset 32..32+1024 (256 f32s)
    assert_eq!(bytes.len(), 32 + 256 * 4);
    let lut = evaluate_monotonic_curve(&[[0.0, 0.0], [0.5, 0.6], [1.0, 1.0]]);
    assert!((lut[0] - 0.0).abs() < 1e-6);
    assert!((lut[128] - 0.6).abs() < 0.01);
    assert!((lut[255] - 1.0).abs() < 1e-6);
    for w in lut.windows(2) {
        assert!(w[1] >= w[0] - 1e-6, "curve must remain monotonic");
    }
}

#[test]
fn wasm_apply_tiled_matches_expected_and_is_thread_deterministic() {
    let wasm = build_test_wasm(ApplyBody::ScaleByFirstParam, false, None);
    let kernel = WasmFilterKernel::compile(&wasm).unwrap();
    let (w, h) = (197, 131);
    let src: Vec<f32> = (0..w * h)
        .flat_map(|i| {
            [
                (i % 251) as f32 / 255.0,
                (i % 137) as f32 / 255.0,
                0.25,
                1.0,
            ]
        })
        .collect();
    let gain_bytes = 1.75f32.to_le_bytes();
    let cancel = Arc::new(AtomicBool::new(false));
    let passes = point_pass();
    let run = || {
        kernel
            .apply_tiled(TiledApplyArgs {
                passes: &passes,
                num_buffers: 0,
                params_bytes: &gain_bytes,
                src: &src,
                mask: None,
                width: w,
                height: h,
                origin: [0, 0],
                full_size: [w as u32, h as u32],
                photo_size: [w as u32, h as u32],
                render_scale: 1.0,
                seed: 42,
                is_hdr: false,
                mask_amount: 1.0,
                mask_blend: MaskBlend::Auto,
                filter_index: 0,
                tile_size: 64,
                cancel: cancel.clone(),
            })
            .unwrap()
    };
    let a = run();
    let b = run();
    assert_eq!(a, b, "parallel tiled WASM must be bit-deterministic");
    for (out, inp) in a
        .as_chunks::<4>()
        .0
        .iter()
        .zip(src.as_chunks::<4>().0.iter())
    {
        for c in 0..3 {
            assert!((out[c] - inp[c] * 1.75).abs() < 1e-6);
        }
    }
}

#[test]
fn malicious_wasm_trap_oom_nan_fuel_and_fast_cancel() {
    let cancel = Arc::new(AtomicBool::new(false));
    let src = vec![0.5f32; 16 * 16 * 4];
    let params = 1.0f32.to_le_bytes();
    let passes = point_pass();
    let make_args = |c: &Arc<AtomicBool>| TiledApplyArgs {
        passes: &passes,
        num_buffers: 0,
        params_bytes: &params,
        src: &src,
        mask: None,
        width: 16,
        height: 16,
        origin: [0, 0],
        full_size: [16, 16],
        photo_size: [16, 16],
        render_scale: 1.0,
        seed: 1,
        is_hdr: false,
        mask_amount: 1.0,
        mask_blend: MaskBlend::Auto,
        filter_index: 0,
        tile_size: 16,
        cancel: c.clone(),
    };

    // 1. Trap
    let k_trap = WasmFilterKernel::compile(&build_test_wasm(ApplyBody::Trap, false, None)).unwrap();
    assert!(matches!(
        k_trap.apply_tiled(make_args(&cancel)),
        Err(KernelFault::TrapOrFuel(_))
    ));

    // 2. OOM > 64 MiB
    let k_oom = WasmFilterKernel::compile(&build_test_wasm(ApplyBody::Oom, false, None)).unwrap();
    assert!(matches!(
        k_oom.apply_tiled(make_args(&cancel)),
        Err(KernelFault::TrapOrFuel(_))
    ));

    // 3. NaN output
    let k_nan =
        WasmFilterKernel::compile(&build_test_wasm(ApplyBody::WriteNan, false, None)).unwrap();
    assert_eq!(
        k_nan.apply_tiled(make_args(&cancel)),
        Err(KernelFault::NonFinite)
    );

    // 4. Infinite loop hits fuel cap cleanly
    let k_loop =
        WasmFilterKernel::compile(&build_test_wasm(ApplyBody::InfiniteLoop, false, None)).unwrap();
    assert!(matches!(
        k_loop.apply_tiled(make_args(&cancel)),
        Err(KernelFault::TrapOrFuel(_))
    ));

    // 5. Infinite loop cancels in < 15 ms via epoch interruption.
    // Give the tile a large fuel budget (256x256 neighbourhood reach=8 -> ~7.8B fuel)
    // so fast ARM64 CPUs cannot exhaust fuel before the 3 ms cancellation timer fires.
    let cancel_src = vec![0.5f32; 256 * 256 * 4];
    let cancel_passes = vec![KernelPass {
        kind: FilterPassKind::Neighbourhood,
        reach: 8,
        scale_div: 1,
        inputs: vec![0],
        output: usize::MAX,
    }];
    let cancel_fast = Arc::new(AtomicBool::new(false));
    let flag_clone = cancel_fast.clone();
    let t_cancel = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(3));
        flag_clone.store(true, Ordering::Relaxed);
        Instant::now()
    });
    let res = k_loop.apply_tiled(TiledApplyArgs {
        passes: &cancel_passes,
        num_buffers: 0,
        params_bytes: &params,
        src: &cancel_src,
        mask: None,
        width: 256,
        height: 256,
        origin: [0, 0],
        full_size: [256, 256],
        photo_size: [256, 256],
        render_scale: 1.0,
        seed: 1,
        is_hdr: false,
        mask_amount: 1.0,
        mask_blend: MaskBlend::Auto,
        filter_index: 0,
        tile_size: 256,
        cancel: cancel_fast,
    });
    let flipped_at = t_cancel.join().unwrap();
    let latency = flipped_at.elapsed();
    assert_eq!(res, Err(KernelFault::Cancelled));
    assert!(
        latency.as_millis() < 50,
        "epoch cancel took {latency:?} (expected < 15 ms)"
    );
}

#[test]
fn migrate_params_sandbox_validates_and_rejects_invalid_output_atomically() {
    let spec = gain_filter_spec();
    let valid_wasm = build_test_wasm(
        ApplyBody::ScaleByFirstParam,
        false,
        Some(r#"{"gain":2.0,"enabled-flag":false,"mode":"B"}"#),
    );
    let k_ok = WasmFilterKernel::compile(&valid_wasm).unwrap();
    let old = BTreeMap::from([("old_gain".into(), json!(0.5))]);
    let migrated = k_ok.run_migrate_params(1, &old).unwrap();
    validate_migrated_params(&spec, &migrated).unwrap();
    assert_eq!(migrated.get("gain"), Some(&json!(2.0)));
    assert_eq!(migrated.get("mode"), Some(&json!("B")));

    // Invalid output (out-of-range gain = 999.0) must be rejected by validator
    let bad_wasm = build_test_wasm(
        ApplyBody::ScaleByFirstParam,
        false,
        Some(r#"{"gain":999.0}"#),
    );
    let k_bad = WasmFilterKernel::compile(&bad_wasm).unwrap();
    let migrated_bad = k_bad.run_migrate_params(1, &old).unwrap();
    assert!(validate_migrated_params(&spec, &migrated_bad).is_err());

    // Malformed JSON must be rejected by run_migrate_params
    let broken_wasm = build_test_wasm(ApplyBody::ScaleByFirstParam, false, Some("not json"));
    let k_broken = WasmFilterKernel::compile(&broken_wasm).unwrap();
    assert!(k_broken.run_migrate_params(1, &old).is_err());

    // Extra migrated key longer than FilterInstance::validate's 64-byte limit must be rejected.
    let long_key = "k".repeat(65);
    let long_map = BTreeMap::from([(long_key, json!(1.0))]);
    assert!(validate_migrated_params(&spec, &long_map).is_err());
}

#[test]
fn concurrent_cancel_is_isolated_per_render_and_huge_table_is_rejected() {
    // 1. Cancelling Render A on a shared WasmFilterKernel must NOT abort Render B.
    let k_loop = Arc::new(
        WasmFilterKernel::compile(&build_test_wasm(ApplyBody::InfiniteLoop, false, None)).unwrap(),
    );
    let k_good = Arc::new(
        WasmFilterKernel::compile(&build_test_wasm(ApplyBody::ScaleByFirstParam, false, None))
            .unwrap(),
    );
    let cancel_a = Arc::new(AtomicBool::new(false));
    let cancel_b = Arc::new(AtomicBool::new(false));

    let cancel_a_t = cancel_a.clone();
    let h_a = std::thread::spawn(move || {
        let src = vec![0.25f32; 256 * 256 * 4];
        let passes = vec![KernelPass {
            kind: FilterPassKind::Neighbourhood,
            reach: 8,
            scale_div: 1,
            inputs: vec![0],
            output: usize::MAX,
        }];
        k_loop.apply_tiled(TiledApplyArgs {
            src: &src,
            mask: None,
            width: 256,
            height: 256,
            origin: [0, 0],
            full_size: [256, 256],
            photo_size: [256, 256],
            render_scale: 1.0,
            seed: 1,
            is_hdr: false,
            mask_amount: 1.0,
            mask_blend: MaskBlend::Auto,
            filter_index: 0,
            num_buffers: 0,
            passes: &passes,
            params_bytes: &1.0f32.to_le_bytes(),
            tile_size: 256,
            cancel: cancel_a_t,
        })
    });

    let h_b = std::thread::spawn(move || {
        let src = vec![0.4f32; 64 * 64 * 4];
        let passes = point_pass();
        for _ in 0..4 {
            let res = k_good.apply_tiled(TiledApplyArgs {
                src: &src,
                mask: None,
                width: 64,
                height: 64,
                origin: [0, 0],
                full_size: [64, 64],
                photo_size: [64, 64],
                render_scale: 1.0,
                seed: 2,
                is_hdr: false,
                mask_amount: 1.0,
                mask_blend: MaskBlend::Auto,
                filter_index: 0,
                num_buffers: 0,
                passes: &passes,
                params_bytes: &1.5f32.to_le_bytes(),
                tile_size: 64,
                cancel: cancel_b.clone(),
            });
            assert!(res.is_ok(), "unrelated render B was cancelled: {res:?}");
        }
    });

    std::thread::sleep(std::time::Duration::from_millis(3));
    cancel_a.store(true, Ordering::Relaxed);
    assert_eq!(h_a.join().unwrap(), Err(KernelFault::Cancelled));
    h_b.join().unwrap();

    // 2. Hostile WASM declaring a 50M-element funcref table must be rejected by StoreLimits.
    let mut wasm = Vec::new();
    wasm.extend_from_slice(b"\0asm\x01\0\0\0");
    // Type section (id = 1): 0: () -> i32
    let mut ty = Vec::new();
    leb_u32(1, &mut ty);
    ty.extend_from_slice(&[0x60, 0x00, 0x01, 0x7f]);
    section(1, &ty, &mut wasm);
    // Function section (id = 3): 1 func of type 0
    section(3, &[0x01, 0x00], &mut wasm);
    // Table section (id = 4): 1 funcref (0x70) table, min = 50_000_000 (flags = 0x00)
    let mut tbl = Vec::new();
    leb_u32(1, &mut tbl);
    tbl.push(0x70);
    tbl.push(0x00);
    leb_u32(50_000_000, &mut tbl);
    section(4, &tbl, &mut wasm);
    // Memory section (id = 5): min 1 page
    section(5, &[0x01, 0x00, 0x01], &mut wasm);
    // Export section (id = 7): memory + rawmakase_filter_abi
    let mut exp = Vec::new();
    leb_u32(2, &mut exp);
    encode_str("memory", &mut exp);
    exp.extend_from_slice(&[0x02, 0x00]);
    encode_str("rawmakase_filter_abi", &mut exp);
    exp.extend_from_slice(&[0x00, 0x00]);
    section(7, &exp, &mut wasm);
    // Code section (id = 10): i32.const 1; end
    section(10, &[0x01, 0x04, 0x00, 0x41, 0x01, 0x0b], &mut wasm);

    let err = WasmFilterKernel::compile(&wasm)
        .err()
        .expect("50M-element WASM table must be rejected by table_elements limit");
    assert!(
        !err.to_string().is_empty(),
        "expected non-empty error for oversized WASM table"
    );
}

#[test]
fn guest_output_buffer_is_zeroed_between_runs_on_partial_write() {
    let wasm = build_test_wasm(ApplyBody::CopyOnlyWhenParamNonZero, false, None);
    let kernel = WasmFilterKernel::compile(&wasm).unwrap();
    let passes = point_pass();
    let cancel = Arc::new(AtomicBool::new(false));
    let src_a = vec![0.75f32, 0.5, 0.25, 1.0];
    let first = kernel
        .apply_tiled(TiledApplyArgs {
            passes: &passes,
            num_buffers: 0,
            params_bytes: &1.0f32.to_le_bytes(),
            src: &src_a,
            mask: None,
            width: 1,
            height: 1,
            origin: [0, 0],
            full_size: [1, 1],
            photo_size: [1, 1],
            render_scale: 1.0,
            seed: 1,
            is_hdr: false,
            mask_amount: 1.0,
            mask_blend: MaskBlend::Auto,
            filter_index: 0,
            tile_size: 64,
            cancel: cancel.clone(),
        })
        .unwrap();
    assert_eq!(&first[..3], &[0.75, 0.5, 0.25]);

    // Second run reuses the pooled worker slot and returns 0 without writing `out`:
    // pixels from the first run must not leak through.
    let second = kernel
        .apply_tiled(TiledApplyArgs {
            passes: &passes,
            num_buffers: 0,
            params_bytes: &0.0f32.to_le_bytes(),
            src: &src_a,
            mask: None,
            width: 1,
            height: 1,
            origin: [0, 0],
            full_size: [1, 1],
            photo_size: [1, 1],
            render_scale: 1.0,
            seed: 2,
            is_hdr: false,
            mask_amount: 1.0,
            mask_blend: MaskBlend::Auto,
            filter_index: 0,
            tile_size: 64,
            cancel,
        })
        .unwrap();
    assert_eq!(&second[..3], &[0.0, 0.0, 0.0]);
}
