//! Conformance vector & bit-exact CPU-vs-GPU verification for `gpu::ml_batch`
//! (`ADR-092`, `docs/13-gpu.md`).
//!
//! 1. CPU reference reproduces `tests/golden/ml-batch-v1.txt`.
//! 2. Vulkan GPU (`WGSL dot4I8Packed`) reproduces the exact same vector bit-for-bit.
//! 3. Pipelined `lag = 1` and `lag = 2` execution across mixed batch sizes (`< min_batch`
//!    and `>= min_batch`, up to `5 000` units) matches pure CPU reference bit-for-bit.
//!
//! Regenerate golden vector manually: `REGEN_GOLDEN=1 cargo test --release -p gpu --test ml_conformance`

mod common;

use std::path::PathBuf;

use gpu::ml_batch::{
    cpu_eval_batch, gpu_ml_verified_ok, pack_inputs_i8, unpack_outputs_i8, GpuBatchMlp, PackedMlp,
    PipelinedBatchRunner,
};

fn golden_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/ml-batch-v1.txt")
}

/// Deterministic LCG-free hash generator covering symmetric `[-127..=127]` inputs.
fn det_i8(seed: u32, idx: usize) -> i8 {
    let mut x = seed ^ (idx as u32).wrapping_mul(0x9E37_79B9);
    x ^= x >> 16;
    x = x.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 13;
    let v = (x % 255) as i32 - 127;
    v as i8
}

/// Deterministic realistic INT8 weight generator in `[-40..=40]` so layer accumulators
/// exercise intermediate SCReLU activations, rounding, and diverse outputs across `[-127..=127]`.
fn det_weight_i8(seed: u32, idx: usize) -> i8 {
    let mut x = seed ^ (idx as u32).wrapping_mul(0x9E37_79B9);
    x ^= x >> 16;
    x = x.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 13;
    let v = (x % 81) as i32 - 40;
    v as i8
}

/// Realistic non-saturating bias generator in `[-48..=48]` (since `b << 6` scales by 64).
fn det_i16(seed: u32, idx: usize) -> i16 {
    let mut x = seed ^ (idx as u32).wrapping_mul(0xC2B2_AE35);
    x ^= x >> 16;
    x = x.wrapping_mul(0x27D4_EB2D);
    x ^= x >> 15;
    let v = (x % 97) as i32 - 48;
    v as i16
}

fn fixture_mlp(seed: u32, in_dim: usize, hid_dim: usize, out_dim: usize) -> PackedMlp {
    let mut w1: Vec<i8> = (0..hid_dim * in_dim)
        .map(|i| det_weight_i8(seed.wrapping_add(1), i))
        .collect();
    let b1: Vec<i16> = (0..hid_dim)
        .map(|i| det_i16(seed.wrapping_add(2), i))
        .collect();
    let mut w2: Vec<i8> = (0..out_dim * hid_dim)
        .map(|i| det_weight_i8(seed.wrapping_add(3), i))
        .collect();
    let b2: Vec<i16> = (0..out_dim)
        .map(|i| det_i16(seed.wrapping_add(4), i))
        .collect();
    // Explicit i8::MIN (-128) and +127 corner weights to exercise full signed INT8 range in dot4I8Packed.
    if !w1.is_empty() {
        w1[0] = i8::MIN;
        if w1.len() > 1 {
            w1[1] = 127;
        }
    }
    if !w2.is_empty() {
        w2[0] = i8::MIN;
        if w2.len() > 1 {
            w2[1] = 127;
        }
    }
    PackedMlp::from_layers(in_dim, hid_dim, out_dim, &w1, &b1, &w2, &b2)
}

fn fixture_inputs(seed: u32, units: usize, in_dim: usize) -> Vec<u32> {
    let mut raw: Vec<i8> = (0..units * in_dim)
        .map(|i| det_i8(seed.wrapping_add(9), i))
        .collect();
    // Explicit saturation, i8::MIN (-128), and rounding corners in the first 4 units
    if units >= 4 {
        for k in 0..in_dim {
            raw[k] = 127;
            raw[in_dim + k] = -127;
            raw[2 * in_dim + k] = if k % 2 == 0 { 127 } else { -127 };
            raw[3 * in_dim + k] = if k % 2 == 0 { i8::MIN } else { 127 };
        }
    }
    pack_inputs_i8(units, in_dim, &raw)
}

struct Case {
    name: &'static str,
    seed: u32,
    units: usize,
    in_dim: usize,
    hid_dim: usize,
    out_dim: usize,
}

const CASES: &[Case] = &[
    Case {
        name: "l2_nav_32x20x4",
        seed: 0x5101_0001,
        units: 32,
        in_dim: 32,
        hid_dim: 20,
        out_dim: 4,
    },
    Case {
        name: "battle_ai_24x20x4",
        seed: 0x5102_0002,
        units: 32,
        in_dim: 24,
        hid_dim: 20,
        out_dim: 4,
    },
    Case {
        name: "l1_motor_24x20x6_unaligned_out",
        seed: 0x5103_0003,
        units: 16,
        in_dim: 24,
        hid_dim: 20,
        out_dim: 6,
    },
];

fn render_golden() -> String {
    let mut s = String::new();
    s.push_str("# conformance-вектор: INT8 SCReLU MLP batch (WGSL dot4I8Packed)\n");
    s.push_str("# ADR-092, docs/13-gpu.md. Перегенерация — REGEN_GOLDEN=1.\n");
    for c in CASES {
        let mlp = fixture_mlp(c.seed, c.in_dim, c.hid_dim, c.out_dim);
        let inp = fixture_inputs(c.seed, c.units, c.in_dim);
        let out_words = cpu_eval_batch(&mlp, c.units, &inp);
        let out_i8 = unpack_outputs_i8(c.units, c.out_dim, &out_words);
        s.push_str(&format!(
            "\n[{}] units={} shape={}x{}x{}\n",
            c.name, c.units, c.in_dim, c.hid_dim, c.out_dim
        ));
        for u in 0..c.units {
            let row = &out_i8[u * c.out_dim..(u + 1) * c.out_dim];
            let line: Vec<String> = row.iter().map(|v| format!("{v:>4}")).collect();
            s.push_str(&format!("u{u:02}: {}\n", line.join(" ")));
        }
    }
    s
}

#[test]
fn cpu_reference_reproduces_ml_batch_vector() {
    let want = render_golden();
    // Ensure golden vectors exercise rich intermediate SCReLU values rather than saturating to ±127.
    let mut non_saturated_neg = 0usize;
    let mut non_saturated_pos = 0usize;
    for c in CASES {
        let mlp = fixture_mlp(c.seed, c.in_dim, c.hid_dim, c.out_dim);
        let inp = fixture_inputs(c.seed, c.units, c.in_dim);
        let out_i8 = unpack_outputs_i8(c.units, c.out_dim, &cpu_eval_batch(&mlp, c.units, &inp));
        let mut case_intermediate = 0usize;
        for &v in &out_i8 {
            if v > -127 && v < 127 {
                case_intermediate += 1;
                if v < 0 {
                    non_saturated_neg += 1;
                } else if v > 0 {
                    non_saturated_pos += 1;
                }
            }
        }
        assert!(
            case_intermediate >= c.units,
            "case {} has too few non-saturated intermediate outputs ({case_intermediate})",
            c.name
        );
    }
    assert!(
        non_saturated_neg > 16 && non_saturated_pos > 16,
        "golden vectors must span both negative ({non_saturated_neg}) and positive ({non_saturated_pos}) intermediate values"
    );

    let p = golden_path();
    if std::env::var("REGEN_GOLDEN").is_ok() {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, &want).unwrap();
        eprintln!("ml-batch vector regenerated: {}", p.display());
        return;
    }
    let have = std::fs::read_to_string(&p)
        .unwrap_or_else(|err| panic!("cannot read golden vector {}: {err}", p.display()))
        .replace("\r\n", "\n");
    assert_eq!(have, want, "CPU reference diverged from tests/golden/ml-batch-v1.txt");
}

#[test]
fn gpu_ml_batch_matches_cpu_bit_for_bit_across_all_shapes_and_5000_units() {
    let Some(g) =
        common::vulkan_gpu_for_conformance()
    else {
        return;
    };

    let mut executed_unit_comparisons = 0usize;
    for c in CASES {
        let mlp = fixture_mlp(c.seed, c.in_dim, c.hid_dim, c.out_dim);
        let inp = fixture_inputs(c.seed, c.units, c.in_dim);
        let cpu = cpu_eval_batch(&mlp, c.units, &inp);
        let mut runner = GpuBatchMlp::new(&g, mlp, c.units, 1);
        let gpu = runner.eval_sync(&g, c.units, &inp);
        assert_eq!(
            gpu, cpu,
            "GPU diverged from CPU on case {} — verified GPU path must be disabled!",
            c.name
        );
        executed_unit_comparisons += c.units;
    }

    // Mass army stress test: 5 000 units in one single Vulkan dispatch!
    let mlp = fixture_mlp(0xBEEF_5000, 32, 24, 4);
    let units = 5000usize;
    let inp = fixture_inputs(0xBEEF_5000, units, 32);
    let cpu = cpu_eval_batch(&mlp, units, &inp);
    let mut runner = GpuBatchMlp::new(&g, mlp, units, 1);
    let gpu = runner.eval_sync(&g, units, &inp);
    assert_eq!(gpu, cpu, "GPU diverged from CPU on 5000-unit mass batch!");
    executed_unit_comparisons += units;
    assert!(
        executed_unit_comparisons > 5000,
        "expected > 5000 hardware unit comparisons, got {executed_unit_comparisons}"
    );
    eprintln!(
        "gpu_ml_batch conformance verified on '{}' ({executed_unit_comparisons} unit comparisons)",
        g.info.name
    );
}

#[test]
fn pipelined_lag_1_and_2_matches_cpu_only_lockstep_schedule() {
    let gpu = common::vulkan_gpu_for_conformance();
    let mlp = fixture_mlp(0x7777_1234, 32, 20, 4);
    let batch_sizes = [16usize, 128, 512, 64, 1024, 256, 2048, 32];

    for lag in [1usize, 2usize] {
        let mut cpu_pipe = PipelinedBatchRunner::new(None, mlp.clone(), lag, 128, 4096, 2);
        let mut gpu_pipe =
            PipelinedBatchRunner::new(gpu.as_ref(), mlp.clone(), lag, 128, 4096, 2);

        let mut cpu_out = Vec::new();
        let mut gpu_out = Vec::new();
        for (tick, &n) in batch_sizes.iter().enumerate() {
            let inp = fixture_inputs(0x4000 + tick as u32, n, 32);
            if let Some(res) = cpu_pipe.step(None, tick as u64, n, &inp) {
                cpu_out.push(res);
            }
            if let Some(res) = gpu_pipe.step(gpu.as_ref(), tick as u64, n, &inp) {
                gpu_out.push(res);
            }
        }
        cpu_out.extend(cpu_pipe.flush(None));
        gpu_out.extend(gpu_pipe.flush(gpu.as_ref()));

        assert_eq!(cpu_out.len(), batch_sizes.len());
        assert_eq!(gpu_out, cpu_out, "lag={lag} GPU pipeline diverged from CPU lockstep!");
        if gpu.is_some() {
            assert!(
                gpu_pipe.gpu_path_active(),
                "verified GPU path unexpectedly disabled on lag={lag}"
            );
        }
    }
}

#[test]
fn stock_walking_nav_and_battle_ai_weights_match_gpu_bit_for_bit() {
    let gpu = common::vulkan_gpu_for_conformance();

    // 1. Live stock Locomotion v5 `NavHead` (`32 -> 20 -> 4`) from `data/walking-ml.ron`
    let walk =
        modding::walking_ml::Tuning::from_ron(include_str!("../../../data/walking-ml.ron"))
            .expect("stock walking-ml.ron");
    let nav_mlp = PackedMlp::from_layers(
        modding::walking_ml::NAV_IN,
        modding::walking_ml::NAV_HID,
        modding::walking_ml::NAV_OUT,
        &walk.nav_w1,
        &walk.nav_b1,
        &walk.nav_w2,
        &walk.nav_b2,
    );
    let nav_units = 512usize;
    let nav_raw: Vec<i8> = (0..nav_units * modding::walking_ml::NAV_IN)
        .map(|i| det_i8(0x9A05_0001, i))
        .collect();
    let nav_packed = pack_inputs_i8(nav_units, modding::walking_ml::NAV_IN, &nav_raw);
    let nav_ref: Vec<i8> = (0..nav_units)
        .flat_map(|u| {
            let mut x = [0i8; modding::walking_ml::NAV_IN];
            x.copy_from_slice(
                &nav_raw[u * modding::walking_ml::NAV_IN..(u + 1) * modding::walking_ml::NAV_IN],
            );
            walk.eval_nav(&x)
        })
        .collect();
    let nav_cpu_words = cpu_eval_batch(&nav_mlp, nav_units, &nav_packed);
    assert_eq!(
        unpack_outputs_i8(nav_units, modding::walking_ml::NAV_OUT, &nav_cpu_words),
        nav_ref,
        "cpu_eval_batch diverged from modding::walking_ml::eval_nav!"
    );
    if let Some(ref g) = gpu {
        let mut runner = GpuBatchMlp::new(g, nav_mlp, nav_units, 1);
        let gpu_words = runner.eval_sync(g, nav_units, &nav_packed);
        assert_eq!(
            unpack_outputs_i8(nav_units, modding::walking_ml::NAV_OUT, &gpu_words),
            nav_ref,
            "Vulkan GPU WGSL dot4I8Packed diverged from modding::walking_ml::eval_nav!"
        );
    }

    // 2. Live stock Tactical Battle AI `TargetHead` (`24 -> 20 -> 4`) from `data/battle-ai-ml.ron`
    let battle = modding::battle_ai_ml::Tuning::stock();
    let tgt_mlp = PackedMlp::from_layers(
        modding::battle_ai_ml::TGT_IN,
        modding::battle_ai_ml::TGT_HID,
        modding::battle_ai_ml::TGT_OUT,
        &battle.target_l1.w,
        &battle.target_l1.b,
        &battle.target_l2.w,
        &battle.target_l2.b,
    );
    let tgt_units = 512usize;
    let tgt_raw: Vec<i8> = (0..tgt_units * modding::battle_ai_ml::TGT_IN)
        .map(|i| det_i8(0xBA77_0002, i))
        .collect();
    let tgt_packed = pack_inputs_i8(tgt_units, modding::battle_ai_ml::TGT_IN, &tgt_raw);
    let tgt_ref: Vec<i8> = (0..tgt_units)
        .flat_map(|u| {
            let mut x = [0i8; modding::battle_ai_ml::TGT_IN];
            x.copy_from_slice(
                &tgt_raw[u * modding::battle_ai_ml::TGT_IN..(u + 1) * modding::battle_ai_ml::TGT_IN],
            );
            battle.eval_target(&x)
        })
        .collect();
    let tgt_cpu_words = cpu_eval_batch(&tgt_mlp, tgt_units, &tgt_packed);
    assert_eq!(
        unpack_outputs_i8(tgt_units, modding::battle_ai_ml::TGT_OUT, &tgt_cpu_words),
        tgt_ref,
        "cpu_eval_batch diverged from modding::battle_ai_ml::eval_target!"
    );
    if let Some(ref g) = gpu {
        let mut runner = GpuBatchMlp::new(g, tgt_mlp, tgt_units, 1);
        let gpu_words = runner.eval_sync(g, tgt_units, &tgt_packed);
        assert_eq!(
            unpack_outputs_i8(tgt_units, modding::battle_ai_ml::TGT_OUT, &gpu_words),
            tgt_ref,
            "Vulkan GPU WGSL dot4I8Packed diverged from modding::battle_ai_ml::eval_target!"
        );
    }

    // 3. Live stock Locomotion `DamageRouteHead` (`24 -> 16 -> 4`) from `data/walking-ml.ron`
    assert!(walk.damage_route_active(), "stock walking-ml.ron must carry active DamageRouteHead");
    let dmg_mlp = PackedMlp::from_layers(
        modding::walking_ml::DMG_ROUTE_IN,
        modding::walking_ml::DMG_ROUTE_HID,
        modding::walking_ml::DMG_ROUTE_OUT,
        &walk.damage_route_w1,
        &walk.damage_route_b1,
        &walk.damage_route_w2,
        &walk.damage_route_b2,
    );
    let dmg_units = 512usize;
    let dmg_raw: Vec<i8> = (0..dmg_units * modding::walking_ml::DMG_ROUTE_IN)
        .map(|i| det_i8(0xD460_0003, i))
        .collect();
    let dmg_packed = pack_inputs_i8(dmg_units, modding::walking_ml::DMG_ROUTE_IN, &dmg_raw);
    let dmg_ref: Vec<i8> = (0..dmg_units)
        .flat_map(|u| {
            let mut x = [0i8; modding::walking_ml::DMG_ROUTE_IN];
            x.copy_from_slice(
                &dmg_raw[u * modding::walking_ml::DMG_ROUTE_IN
                    ..(u + 1) * modding::walking_ml::DMG_ROUTE_IN],
            );
            walk.eval_damage_route(&x)
        })
        .collect();
    let dmg_cpu_words = cpu_eval_batch(&dmg_mlp, dmg_units, &dmg_packed);
    assert_eq!(
        unpack_outputs_i8(dmg_units, modding::walking_ml::DMG_ROUTE_OUT, &dmg_cpu_words),
        dmg_ref,
        "cpu_eval_batch diverged from modding::walking_ml::eval_damage_route!"
    );
    if let Some(ref g) = gpu {
        let mut runner = GpuBatchMlp::new(g, dmg_mlp, dmg_units, 1);
        let gpu_words = runner.eval_sync(g, dmg_units, &dmg_packed);
        assert_eq!(
            unpack_outputs_i8(dmg_units, modding::walking_ml::DMG_ROUTE_OUT, &gpu_words),
            dmg_ref,
            "Vulkan GPU WGSL dot4I8Packed diverged from modding::walking_ml::eval_damage_route!"
        );
    }
}

#[test]
fn i8_min_weights_and_inputs_match_cpu_and_gpu_bit_for_bit() {
    // Explicit edge cases: i8::MIN (-128) weights & inputs, negative shift rounding
    // (-1 >> 6 == -1, -64 >> 6 == -1, -65 >> 6 == -2), and intermediate SCReLU values.
    let (in_dim, hid_dim, out_dim) = (8usize, 8usize, 4usize);
    let w1: Vec<i8> = vec![
        -128, 127, -128, 127, -1, 1, -64, 63,
        -128, -128, -128, -128, 0, 0, 0, 0,
        1, -1, 1, -1, 1, -1, 1, -1,
        16, -16, 8, -8, 4, -4, 2, -2,
        -128, 0, 127, 0, -127, 0, 1, -1,
        32, 32, -32, -32, 16, -16, 8, -8,
        -3, -3, -3, -3, -3, -3, -3, -3,
        64, -64, 32, -32, 16, -16, 8, -8,
    ];
    let b1: Vec<i16> = vec![0, -1, 1, 12, -12, 31, -32, 48];
    let w2: Vec<i8> = vec![
        -128, 127, -64, 64, -32, 32, -16, 16,
        1, -1, 2, -2, 4, -4, 8, -8,
        -128, -128, 1, 1, 1, 1, 1, 1,
        127, -127, 63, -63, 31, -31, 15, -15,
    ];
    let b2: Vec<i16> = vec![0, -1, 1, -17];
    let mlp = PackedMlp::from_layers(in_dim, hid_dim, out_dim, &w1, &b1, &w2, &b2);

    let raw_inputs: Vec<i8> = vec![
        // u0: all i8::MIN (-128)
        -128, -128, -128, -128, -128, -128, -128, -128,
        // u1: alternating -128 / 127
        -128, 127, -128, 127, -128, 127, -128, 127,
        // u2: near-zero negative rounding probe
        -1, -1, -1, -1, 0, 0, 0, 1,
        // u3: mild positive/negative intermediate SCReLU probe
        12, -9, 25, -18, 7, -5, 31, -21,
    ];
    let units = 4usize;
    let packed = pack_inputs_i8(units, in_dim, &raw_inputs);
    let cpu = cpu_eval_batch(&mlp, units, &packed);

    if let Some(g) = common::vulkan_gpu_for_conformance() {
        let mut runner = GpuBatchMlp::new(&g, mlp, units, 1);
        let gpu = runner.eval_sync(&g, units, &packed);
        assert_eq!(
            gpu, cpu,
            "GPU diverged from CPU on i8::MIN (-128) / rounding corner cases!"
        );
    }
}

#[test]
fn pipelined_delayed_mismatch_lag_2_recomputes_inflight_batches_on_cpu() {
    let Some(g) = common::vulkan_gpu_for_conformance() else {
        eprintln!("no Vulkan GPU adapter — skipping delayed mismatch fallback test");
        return;
    };
    let mlp = fixture_mlp(0xDEAD_BEEF, 32, 20, 4);
    let lag = 2usize;
    let batch_sizes = [64usize, 96, 128, 80, 112, 72];

    let mut cpu_pipe = PipelinedBatchRunner::new(None, mlp.clone(), lag, 32, 512, 4);
    let mut gpu_pipe = PipelinedBatchRunner::new(Some(&g), mlp.clone(), lag, 32, 512, 4);
    assert!(gpu_pipe.startup_verified());
    assert!(gpu_pipe.gpu_path_active());

    // Arm instance-local fault injection BEFORE tick 0 (a verify tick) pops at step 2.
    // At step 2: tick 0 pops (verified -> mismatch detected, GPU disabled locally),
    // while tick 1 (non-verified!) and tick 2 are ALREADY in flight on GPU with corrupted readbacks.
    gpu_pipe.force_mismatch_on_next_verify();

    let mut cpu_out = Vec::new();
    let mut gpu_out = Vec::new();
    for (tick, &n) in batch_sizes.iter().enumerate() {
        let inp = fixture_inputs(0x6100 + tick as u32, n, 32);
        if let Some(res) = cpu_pipe.step(None, tick as u64, n, &inp) {
            cpu_out.push(res);
        }
        if let Some(res) = gpu_pipe.step(Some(&g), tick as u64, n, &inp) {
            gpu_out.push(res);
        }
    }
    cpu_out.extend(cpu_pipe.flush(None));
    gpu_out.extend(gpu_pipe.flush(Some(&g)));

    assert_eq!(
        gpu_out, cpu_out,
        "delayed mismatch across lag=2 MUST return bit-exact CPU outputs for BOTH the mismatching tick and all already-in-flight ticks!"
    );
    assert!(
        !gpu_pipe.gpu_path_active(),
        "GPU path must be disabled after mismatch"
    );
    assert!(
        gpu_pipe.gpu_fallback_recomputes() >= 3,
        "expected tick 0 + already-in-flight ticks 1 & 2 to recompute on CPU, got {}",
        gpu_pipe.gpu_fallback_recomputes()
    );
    assert!(
        gpu_ml_verified_ok(),
        "instance-local fault injection must not poison global GPU_ML_VERIFIED_OK for parallel tests"
    );
}

#[test]
fn pipelined_units_exceeding_max_units_falls_back_cleanly_without_panic() {
    let gpu = common::vulkan_gpu_for_conformance();
    let mlp = fixture_mlp(0xCAFE_1024, 32, 20, 4);
    let max_units = 64usize;

    // 1. GpuBatchMlp::eval_sync chunks batches > max_units cleanly without panicking.
    if let Some(ref g) = gpu {
        let big_units = 200usize;
        let inp = fixture_inputs(0xCAFE_2000, big_units, 32);
        let cpu = cpu_eval_batch(&mlp, big_units, &inp);
        let mut runner = GpuBatchMlp::new(g, mlp.clone(), max_units, 1);
        let gpu_out = runner.eval_sync(g, big_units, &inp);
        assert_eq!(
            gpu_out, cpu,
            "GpuBatchMlp::eval_sync chunking for units > max_units diverged from CPU!"
        );
    }

    // 2. PipelinedBatchRunner::step handles units > max_units (and units == 0) cleanly via CPU fallback.
    let batch_sizes = [0usize, 32, 200, 64, 130, 48];
    let mut cpu_pipe = PipelinedBatchRunner::new(None, mlp.clone(), 2, 16, max_units, 2);
    let mut gpu_pipe = PipelinedBatchRunner::new(gpu.as_ref(), mlp.clone(), 2, 16, max_units, 2);

    let mut cpu_out = Vec::new();
    let mut gpu_out = Vec::new();
    for (tick, &n) in batch_sizes.iter().enumerate() {
        let inp = fixture_inputs(0x7200 + tick as u32, n, 32);
        if let Some(res) = cpu_pipe.step(None, tick as u64, n, &inp) {
            cpu_out.push(res);
        }
        if let Some(res) = gpu_pipe.step(gpu.as_ref(), tick as u64, n, &inp) {
            gpu_out.push(res);
        }
    }
    cpu_out.extend(cpu_pipe.flush(None));
    gpu_out.extend(gpu_pipe.flush(gpu.as_ref()));

    assert_eq!(gpu_out, cpu_out);
    if gpu.is_some() {
        assert!(
            gpu_pipe.gpu_path_active(),
            "oversized batches must fall back cleanly without disabling GPU"
        );
    }
}

#[test]
fn pipelined_verify_every_zero_runs_startup_conformance_and_handles_missing_gpu_on_pop() {
    let Some(g) = common::vulkan_gpu_for_conformance() else {
        eprintln!("no Vulkan GPU adapter — skipping verify_every=0 / missing-gpu-on-pop test");
        return;
    };
    let mlp = fixture_mlp(0x57A8_0000, 24, 20, 4);
    let mut cpu_pipe = PipelinedBatchRunner::new(None, mlp.clone(), 2, 16, 256, 0);
    let mut gpu_pipe = PipelinedBatchRunner::new(Some(&g), mlp.clone(), 2, 16, 256, 0);

    // verify_every == 0 ("startup conformance only") must have verified GPU↔CPU parity in new().
    assert!(
        gpu_pipe.startup_verified(),
        "PipelinedBatchRunner::new must run startup conformance batch even when verify_every == 0"
    );
    assert!(gpu_pipe.gpu_path_active());

    let mut cpu_out = Vec::new();
    let mut gpu_out = Vec::new();
    for tick in 0..4u64 {
        let n = 48usize;
        let inp = fixture_inputs(0x8300 + tick as u32, n, 24);
        if let Some(res) = cpu_pipe.step(None, tick, n, &inp) {
            cpu_out.push(res);
        }
        if let Some(res) = gpu_pipe.step(Some(&g), tick, n, &inp) {
            gpu_out.push(res);
        }
    }
    // Simulate GPU handle disappearing before flushing in-flight GPU batches:
    // pop_oldest MUST NOT panic — it must recompute cleanly on CPU from retained raw_inputs.
    cpu_out.extend(cpu_pipe.flush(None));
    gpu_out.extend(gpu_pipe.flush(None));

    assert_eq!(
        gpu_out, cpu_out,
        "flush(None) with in-flight GPU batches must recompute bit-exact CPU outputs without panicking!"
    );
    assert!(!gpu_pipe.gpu_path_active());
    assert_eq!(gpu_pipe.gpu_fallback_recomputes(), 2);
    assert_eq!(gpu_pipe.status(), gpu::ml_batch::GpuStatus::ReadbackError);
    assert_eq!(cpu_pipe.status(), gpu::ml_batch::GpuStatus::NoAdapter);
}

#[test]
fn readback_error_with_two_batches_in_flight_recomputes_fifo_on_cpu_without_mapping_remaining() {
    let Some(g) = common::vulkan_gpu_for_conformance() else {
        eprintln!("no Vulkan GPU adapter — skipping readback error injection test");
        return;
    };
    let mlp = fixture_mlp(0x8888_4242, 24, 20, 4);
    let mut cpu_pipe = PipelinedBatchRunner::new(None, mlp.clone(), 2, 16, 256, 0);
    let mut gpu_pipe = PipelinedBatchRunner::new(Some(&g), mlp, 2, 16, 256, 0);
    assert_eq!(cpu_pipe.status(), gpu::ml_batch::GpuStatus::NoAdapter);
    assert_eq!(gpu_pipe.status(), gpu::ml_batch::GpuStatus::Active);

    let mut cpu_out = Vec::new();
    let mut gpu_out = Vec::new();
    for tick in 0..6u64 {
        let n = 48usize;
        let inp = fixture_inputs(0x9400 + tick as u32, n, 24);
        // At tick 2, ticks 0 and 1 are both in flight on GPU; inject readback error right before tick 0 pops!
        if tick == 2 {
            gpu_pipe.force_readback_error_on_next_pop();
        }
        if let Some(res) = cpu_pipe.step(None, tick, n, &inp) {
            cpu_out.push(res);
        }
        if let Some(res) = gpu_pipe.step(Some(&g), tick, n, &inp) {
            gpu_out.push(res);
        }
    }
    cpu_out.extend(cpu_pipe.flush(None));
    gpu_out.extend(gpu_pipe.flush(Some(&g)));

    assert_eq!(gpu_out, cpu_out, "readback error must preserve exact FIFO (tick, output) parity with CPU!");
    assert!(!gpu_pipe.gpu_path_active());
    assert_eq!(gpu_pipe.status(), gpu::ml_batch::GpuStatus::ReadbackError);
    assert!(
        gpu_pipe.gpu_fallback_recomputes() >= 3,
        "expected failing batch + 2 already-queued batches to recompute on CPU, got {}",
        gpu_pipe.gpu_fallback_recomputes()
    );
    assert!(
        gpu_ml_verified_ok(),
        "injected readback error must remain instance-local for parallel tests"
    );
}

#[test]
fn stock_battle_ai_ml_ron_v18_matches_cpu_dot4_and_vulkan_dot4i8packed_bit_for_bit() {
    use modding::battle_ai_ml::{Tuning, SALVO_HYBRID_VERSION, TGT_HID, TGT_IN, TGT_OUT};

    let tuning = Tuning::from_ron(include_str!("../../../data/battle-ai-ml.ron"))
        .expect("data/battle-ai-ml.ron must parse cleanly");
    assert_eq!(tuning.version, SALVO_HYBRID_VERSION);

    let mlp = PackedMlp::from_layers(
        TGT_IN,
        TGT_HID,
        TGT_OUT,
        &tuning.target_l1.w,
        &tuning.target_l1.b,
        &tuning.target_l2.w,
        &tuning.target_l2.b,
    );

    let units = 1024usize;
    let mut pairs = Vec::with_capacity(units);
    let mut flat_raw = Vec::with_capacity(units * TGT_IN);
    for u in 0..units {
        let mut feat = [0i8; TGT_IN];
        for (k, slot) in feat.iter_mut().enumerate() {
            // Exercise full valid feature domain [-127..=127]
            *slot = det_i8(0xBA77_1E18, u * TGT_IN + k).max(-127);
        }
        pairs.push(feat);
        flat_raw.extend_from_slice(&feat);
    }

    let mut modding_out = vec![[0i8; TGT_OUT]; units];
    tuning.eval_target_batch(&pairs, &mut modding_out);

    let packed_in = pack_inputs_i8(units, TGT_IN, &flat_raw);
    let cpu_packed_out = cpu_eval_batch(&mlp, units, &packed_in);
    let cpu_unpacked = unpack_outputs_i8(units, TGT_OUT, &cpu_packed_out);

    for (u, expected) in modding_out.iter().enumerate() {
        let got = &cpu_unpacked[u * TGT_OUT..(u + 1) * TGT_OUT];
        assert_eq!(
            got, expected,
            "modding::battle_ai_ml::Tuning::eval_target_batch vs gpu::ml_batch::cpu_eval_batch mismatch at pair {u}"
        );
    }

    let Some(g) = common::vulkan_gpu_for_conformance() else {
        eprintln!("no Vulkan GPU adapter — verified CPU pack/unpack parity only");
        return;
    };
    let mut gpu_runner = GpuBatchMlp::new(&g, mlp, units, 1);
    let gpu_packed_out = gpu_runner.eval_sync(&g, units, &packed_in);
    assert_eq!(
        gpu_packed_out, cpu_packed_out,
        "Vulkan WGSL dot4I8Packed output must match data/battle-ai-ml.ron CPU evaluation bit-for-bit across all 1024 pairs!"
    );
}
