//! Real hardware benchmark: verified `INT8 SCReLU` MLP batch inference (`CPU` vs `GPU sync`
//! vs `GPU pipelined lag=1/2`) across `16..=5000` units (`ADR-092`, `docs/13-gpu.md`).
//!
//! Run: `scripts/cargo-local.ps1 run --release -p gpu --bin bench_ml_batch`

use std::time::Instant;

use gpu::ml_batch::{
    cpu_eval_batch, pack_inputs_i8, GpuBatchMlp, PackedMlp, PipelinedBatchRunner,
};
use gpu::Gpu;

fn det_i8(seed: u32, idx: usize) -> i8 {
    let mut x = seed ^ (idx as u32).wrapping_mul(0x9E37_79B9);
    x ^= x >> 16;
    x = x.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 13;
    ((x % 255) as i32 - 127) as i8
}

fn det_i16(seed: u32, idx: usize) -> i16 {
    let mut x = seed ^ (idx as u32).wrapping_mul(0xC2B2_AE35);
    x ^= x >> 16;
    x = x.wrapping_mul(0x27D4_EB2D);
    x ^= x >> 15;
    ((x % 97) as i32 - 48) as i16
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

fn run_shape(g: &Gpu, label: &str, in_dim: usize, hid_dim: usize, out_dim: usize) {
    let w1: Vec<i8> = (0..hid_dim * in_dim).map(|i| det_i8(1, i).max(-127)).collect();
    let b1: Vec<i16> = (0..hid_dim).map(|i| det_i16(2, i)).collect();
    let w2: Vec<i8> = (0..out_dim * hid_dim).map(|i| det_i8(3, i).max(-127)).collect();
    let b2: Vec<i16> = (0..out_dim).map(|i| det_i16(4, i)).collect();
    let mlp = PackedMlp::from_layers(in_dim, hid_dim, out_dim, &w1, &b1, &w2, &b2);

    let max_units = 5000usize;
    let mut sync_runner = GpuBatchMlp::new(g, mlp.clone(), max_units, 1);

    println!(
        "\n=== {label}: Verified INT8 SCReLU Batch Benchmark (shape {in_dim}->{hid_dim}->{out_dim}, dot4I8Packed) ==="
    );
    println!(
        "{:>7} | {:>11} | {:>12} | {:>15} | {:>15} | {:>9}",
        "units", "CPU 1t (us)", "GPU sync(us)", "GPU lag=1(us/t)", "GPU lag=2(us/t)", "bit-exact"
    );

    for &units in &[16usize, 64, 128, 256, 512, 1000, 5000] {
        let raw_in: Vec<i8> = (0..units * in_dim).map(|i| det_i8(99, i)).collect();
        let packed_in = pack_inputs_i8(units, in_dim, &raw_in);

        // CPU single-thread median
        let mut cpu_times = Vec::new();
        let mut cpu_ref = Vec::new();
        for r in 0..13 {
            let t0 = Instant::now();
            cpu_ref = cpu_eval_batch(&mlp, units, &packed_in);
            let us = t0.elapsed().as_nanos() as f64 / 1000.0;
            if r >= 2 {
                cpu_times.push(us);
            }
        }
        let cpu_us = median(cpu_times);

        // GPU synchronous median
        let mut sync_times = Vec::new();
        let mut gpu_ref = Vec::new();
        for r in 0..15 {
            let t0 = Instant::now();
            gpu_ref = sync_runner.eval_sync(g, units, &packed_in);
            let us = t0.elapsed().as_nanos() as f64 / 1000.0;
            if r >= 3 {
                sync_times.push(us);
            }
        }
        let sync_us = median(sync_times);
        let exact = cpu_ref == gpu_ref;

        // GPU pipelined lag=1 and lag=2 amortized per tick over 24 ticks
        let measure_pipe = |lag: usize| -> f64 {
            let mut pipe =
                PipelinedBatchRunner::new(Some(g), mlp.clone(), lag, 1, max_units, 0);
            // Warmup 4 ticks
            for t in 0..4u64 {
                let _ = pipe.step(Some(g), t, units, &packed_in);
            }
            let ticks = 24u64;
            let t0 = Instant::now();
            for t in 4..(4 + ticks) {
                let _ = pipe.step(Some(g), t, units, &packed_in);
            }
            let _ = pipe.flush(Some(g));
            t0.elapsed().as_nanos() as f64 / 1000.0 / (ticks as f64)
        };
        let lag1_us = measure_pipe(1);
        let lag2_us = measure_pipe(2);

        println!(
            "{units:>7} | {:>11.2} | {:>12.2} | {:>15.2} | {:>15.2} | {:>9}",
            cpu_us,
            sync_us,
            lag1_us,
            lag2_us,
            if exact { "PASS" } else { "FAIL!" }
        );
    }
}

fn main() {
    let Some(g) = Gpu::new(wgpu::Backends::VULKAN) else {
        println!("No Vulkan adapter available");
        return;
    };
    println!("GPU: {} | driver: {}", g.info.name, g.info.driver_info);

    run_shape(&g, "BattleAiMl TargetHead (v18)", 24, 20, 4);
    run_shape(&g, "WalkingMl MotorHead", 32, 24, 4);
}
