//! Verified `INT8 SCReLU` batch MLP engine on GPU (`WGSL dot4I8Packed`) with CPU reference
//! and deterministic `1..=2` tick pipelining (`ADR-092`, `docs/13-gpu.md`).
//!
//! Portable verified subset guarantees:
//! - strictly `u32` and `i32` arithmetic (zero `f16`/`f32`/`f64`, zero `i64`, zero signed `%`);
//! - zero atomics, zero inter-thread order dependence (1 invocation = 1 unit);
//! - explicit `zero_initialize_workgroup_memory: true` and explicit `arrayLength` buffer bounds clamping;
//! - bit-exact equivalence with [`cpu_eval_batch`] checked at startup (even when `verify_every == 0`)
//!   and periodically thereafter;
//! - any real hardware mismatch disables the verified GPU ML path process-globally via
//!   [`GPU_ML_VERIFIED_OK`] (`docs/13-gpu.md:110`) and re-evaluates EVERY remaining in-flight GPU
//!   batch cleanly on [`cpu_eval_batch`] while preserving the exact fixed `lag_ticks` lockstep schedule.
//!
//! Lag policy (`docs/13-gpu.md`):
//! - `lag_ticks = 1..=2` applies strictly to advisory/tactical ML inference (e.g. navigation or
//!   tactical target scoring advisories) outside same-tick passability, rock connectivity,
//!   body collision, and combat damage/ballistics, which MUST observe world changes on the same tick.
//! - Wiring any lagged GPU ML batch output into gameplay requires an explicit ADR exemption.

use crate::{as_bytes, Gpu};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};

pub const MAX_IN_DIM: usize = 64;
pub const MAX_HID_DIM: usize = 64;
pub const MAX_OUT_DIM: usize = 16;

/// Process-global verification latch (`docs/13-gpu.md:110`).
/// Any real GPU-vs-CPU mismatch disables the verified GPU ML path globally across all runners.
pub static GPU_ML_VERIFIED_OK: AtomicBool = AtomicBool::new(true);

/// Returns `true` if no real GPU-vs-CPU verification mismatch has occurred in this process.
#[inline]
pub fn gpu_ml_verified_ok() -> bool {
    GPU_ML_VERIFIED_OK.load(Ordering::Acquire)
}

/// Permanently disables the verified GPU ML path for this process (`docs/13-gpu.md:110`).
#[inline]
pub fn disable_gpu_ml_globally() {
    GPU_ML_VERIFIED_OK.store(false, Ordering::Release);
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Params {
    units: u32,
    in_words: u32,
    hid_dim: u32,
    out_dim: u32,
}

const _: () = assert!(core::mem::size_of::<Params>() == 16);

impl Params {
    #[inline]
    fn to_words(self) -> [u32; 4] {
        [self.units, self.in_words, self.hid_dim, self.out_dim]
    }
}

/// Self-contained WGSL compute shader (`docs/13-gpu.md`: no `#import`, no shader defs,
/// only `u32`/`i32`, no `i64`, no signed `%`, explicit `arrayLength` bounds clamping).
pub const SHADER: &str = r#"
struct Params {
    units: u32,
    in_words: u32,   // in_dim / 4  (1..=16)
    hid_dim: u32,    // multiple of 4 (4..=64)
    out_dim: u32,    // multiple of 4 (4..=16)
};

@group(0) @binding(0) var<storage, read> inputs: array<u32>;   // units * in_words
@group(0) @binding(1) var<storage, read> w1: array<u32>;       // hid_dim * in_words
@group(0) @binding(2) var<storage, read> b1: array<i32>;       // hid_dim
@group(0) @binding(3) var<storage, read> w2: array<u32>;       // out_dim * (hid_dim / 4)
@group(0) @binding(4) var<storage, read> b2: array<i32>;       // out_dim
@group(0) @binding(5) var<storage, read_write> outputs: array<u32>; // units * (out_dim / 4)
@group(0) @binding(6) var<uniform> p: Params;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let unit = gid.x;
    if (unit >= p.units) {
        return;
    }

    let inputs_len = arrayLength(&inputs);
    let w1_len = arrayLength(&w1);
    let b1_len = arrayLength(&b1);
    let w2_len = arrayLength(&w2);
    let b2_len = arrayLength(&b2);
    let outputs_len = arrayLength(&outputs);
    if (inputs_len == 0u || w1_len == 0u || b1_len == 0u || w2_len == 0u || b2_len == 0u || outputs_len == 0u) {
        return;
    }
    let inputs_max = inputs_len - 1u;
    let w1_max = w1_len - 1u;
    let b1_max = b1_len - 1u;
    let w2_max = w2_len - 1u;
    let b2_max = b2_len - 1u;

    let in_words = min(p.in_words, 16u);
    let hid_dim = min(p.hid_dim, 64u);
    let hid_words = min(hid_dim >> 2u, 16u);
    let out_dim = min(p.out_dim, 16u);
    let out_words = min(out_dim >> 2u, 4u);
    if (in_words == 0u || out_words == 0u) {
        return;
    }

    let in_base = unit * in_words;
    var h_packed: array<u32, 16>;
    for (var hw = 0u; hw < 16u; hw = hw + 1u) {
        h_packed[hw] = 0u;
    }

    // Layer 1: packed 4xINT8 dot product (`dot4I8Packed`) + exact SCReLU `(z * z) >> 7`.
    for (var j = 0u; j < hid_dim; j = j + 1u) {
        var acc: i32 = b1[min(j, b1_max)];
        let w1_base = j * in_words;
        for (var k = 0u; k < in_words; k = k + 1u) {
            let in_idx = min(in_base + k, inputs_max);
            let w1_idx = min(w1_base + k, w1_max);
            acc = acc + dot4I8Packed(inputs[in_idx], w1[w1_idx]);
        }
        let z = clamp(acc >> 6u, 0i, 127i);
        let h = u32((z * z) >> 7u) & 255u;
        let word_idx = min(j >> 2u, 15u);
        let shift = (j & 3u) * 8u;
        h_packed[word_idx] = h_packed[word_idx] | (h << shift);
    }

    // Layer 2: packed 4xINT8 dot product + symmetric clamp `[-127..=127]`.
    let out_base = unit * out_words;
    for (var ow = 0u; ow < out_words; ow = ow + 1u) {
        var packed: u32 = 0u;
        for (var lane = 0u; lane < 4u; lane = lane + 1u) {
            let o = (ow << 2u) + lane;
            var acc: i32 = b2[min(o, b2_max)];
            let w2_base = o * hid_words;
            for (var k = 0u; k < hid_words; k = k + 1u) {
                let w2_idx = min(w2_base + k, w2_max);
                acc = acc + dot4I8Packed(h_packed[k], w2[w2_idx]);
            }
            let y = clamp(acc >> 6u, -127i, 127i);
            let byte_u = bitcast<u32>(y) & 255u;
            packed = packed | (byte_u << (lane * 8u));
        }
        let out_idx = out_base + ow;
        if (out_idx < outputs_len) {
            outputs[out_idx] = packed;
        }
    }
}
"#;

/// Pack 4 signed `i8` lanes into a single little-endian `u32` matching `dot4I8Packed`.
#[inline]
pub fn pack4_i8(lanes: [i8; 4]) -> u32 {
    u32::from_le_bytes([
        lanes[0] as u8,
        lanes[1] as u8,
        lanes[2] as u8,
        lanes[3] as u8,
    ])
}

/// Unpack a little-endian `u32` into 4 signed `i8` lanes.
#[inline]
pub fn unpack4_i8(word: u32) -> [i8; 4] {
    let b = word.to_le_bytes();
    [b[0] as i8, b[1] as i8, b[2] as i8, b[3] as i8]
}

/// Bit-exact CPU reference for WGSL `dot4I8Packed(a, b)`.
#[inline]
pub fn dot4_i8_packed(a: u32, b: u32) -> i32 {
    let aa = unpack4_i8(a);
    let bb = unpack4_i8(b);
    let mut acc = 0i32;
    for k in 0..4 {
        acc = acc.wrapping_add(i32::from(aa[k]).wrapping_mul(i32::from(bb[k])));
    }
    acc
}

/// Pack a row-major `rows x cols` `i8` matrix into `rows * ceil(cols / 4)` `u32` words
/// (zero-padding trailing lanes when `cols` is not a multiple of 4).
pub fn pack_matrix_i8(rows: usize, cols: usize, weights: &[i8]) -> Vec<u32> {
    assert_eq!(weights.len(), rows * cols);
    let row_words = cols.div_ceil(4);
    let mut out = Vec::with_capacity(rows * row_words);
    for r in 0..rows {
        let row = &weights[r * cols..(r + 1) * cols];
        for w in 0..row_words {
            let mut lanes = [0i8; 4];
            for k in 0..4 {
                if let Some(&v) = row.get(w * 4 + k) {
                    lanes[k] = v;
                }
            }
            out.push(pack4_i8(lanes));
        }
    }
    out
}

/// Pack a batch of unit feature vectors (`units` × `in_dim` `i8`) into `units * ceil(in_dim / 4)` `u32` words.
pub fn pack_inputs_i8(units: usize, in_dim: usize, features: &[i8]) -> Vec<u32> {
    pack_matrix_i8(units, in_dim, features)
}

/// Unpack GPU/CPU output words (`units * ceil(out_dim / 4)` `u32`) back into flat `units * out_dim` `i8`.
pub fn unpack_outputs_i8(units: usize, out_dim: usize, words: &[u32]) -> Vec<i8> {
    let out_words = out_dim.div_ceil(4);
    assert_eq!(words.len(), units * out_words);
    let mut out = Vec::with_capacity(units * out_dim);
    for u in 0..units {
        for ow in 0..out_words {
            let lanes = unpack4_i8(words[u * out_words + ow]);
            for k in 0..4 {
                if ow * 4 + k < out_dim {
                    out.push(lanes[k]);
                }
            }
        }
    }
    out
}

/// Immutable packed weights for a 2-layer `INT8 SCReLU` MLP.
/// Dimensions are padded to multiples of 4 (zeros in padded rows/columns leave outputs invariant).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackedMlp {
    pub in_dim: usize,
    pub hid_dim: usize,
    pub out_dim: usize,
    pub in_words: usize,
    pub hid_padded: usize,
    pub out_padded: usize,
    pub w1_packed: Vec<u32>,
    pub b1: Vec<i32>,
    pub w2_packed: Vec<u32>,
    pub b2: Vec<i32>,
}

impl PackedMlp {
    pub fn from_layers(
        in_dim: usize,
        hid_dim: usize,
        out_dim: usize,
        w1: &[i8],
        b1: &[i16],
        w2: &[i8],
        b2: &[i16],
    ) -> Self {
        assert!(in_dim >= 1 && in_dim <= MAX_IN_DIM);
        assert!(hid_dim >= 1 && hid_dim <= MAX_HID_DIM);
        assert!(out_dim >= 1 && out_dim <= MAX_OUT_DIM);
        assert_eq!(w1.len(), hid_dim * in_dim);
        assert_eq!(b1.len(), hid_dim);
        assert_eq!(w2.len(), out_dim * hid_dim);
        assert_eq!(b2.len(), out_dim);

        let in_words = in_dim.div_ceil(4);
        let hid_padded = hid_dim.div_ceil(4) * 4;
        let out_padded = out_dim.div_ceil(4) * 4;

        let mut w1_pad = vec![0i8; hid_padded * (in_words * 4)];
        let mut b1_pad = vec![0i32; hid_padded];
        for j in 0..hid_dim {
            // Exact match with `modding::walking_ml` / `modding::battle_ai_ml` fixed-point bias (`b << 6`).
            b1_pad[j] = i32::from(b1[j]).wrapping_shl(6);
            for k in 0..in_dim {
                w1_pad[j * (in_words * 4) + k] = w1[j * in_dim + k];
            }
        }

        let mut w2_pad = vec![0i8; out_padded * hid_padded];
        let mut b2_pad = vec![0i32; out_padded];
        for o in 0..out_dim {
            b2_pad[o] = i32::from(b2[o]).wrapping_shl(6);
            for j in 0..hid_dim {
                w2_pad[o * hid_padded + j] = w2[o * hid_dim + j];
            }
        }

        Self {
            in_dim,
            hid_dim,
            out_dim,
            in_words,
            hid_padded,
            out_padded,
            w1_packed: pack_matrix_i8(hid_padded, in_words * 4, &w1_pad),
            b1: b1_pad,
            w2_packed: pack_matrix_i8(out_padded, hid_padded, &w2_pad),
            b2: b2_pad,
        }
    }

    #[inline]
    pub fn out_words(&self) -> usize {
        self.out_padded / 4
    }

    #[inline]
    pub fn hid_words(&self) -> usize {
        self.hid_padded / 4
    }
}

/// Authoritative CPU reference reproducing the WGSL compute kernel bit-for-bit.
pub fn cpu_eval_batch(mlp: &PackedMlp, units: usize, packed_inputs: &[u32]) -> Vec<u32> {
    assert_eq!(packed_inputs.len(), units * mlp.in_words);
    let hid_words = mlp.hid_words();
    let out_words = mlp.out_words();
    let mut outputs = vec![0u32; units * out_words];

    for u in 0..units {
        let in_base = u * mlp.in_words;
        let mut h_packed = [0u32; MAX_HID_DIM / 4];

        for j in 0..mlp.hid_padded {
            let mut acc = mlp.b1[j];
            let w1_base = j * mlp.in_words;
            for k in 0..mlp.in_words {
                acc = acc.wrapping_add(dot4_i8_packed(
                    packed_inputs[in_base + k],
                    mlp.w1_packed[w1_base + k],
                ));
            }
            let z = (acc >> 6).clamp(0, 127);
            let h = (((z * z) >> 7) as u32) & 255;
            h_packed[j >> 2] |= h << ((j & 3) * 8);
        }

        let out_base = u * out_words;
        for ow in 0..out_words {
            let mut packed = 0u32;
            for lane in 0..4 {
                let o = (ow << 2) + lane;
                let mut acc = mlp.b2[o];
                let w2_base = o * hid_words;
                for k in 0..hid_words {
                    acc = acc.wrapping_add(dot4_i8_packed(h_packed[k], mlp.w2_packed[w2_base + k]));
                }
                let y = (acc >> 6).clamp(-127, 127);
                packed |= ((y as u32) & 255) << (lane * 8);
            }
            outputs[out_base + ow] = packed;
        }
    }

    outputs
}

struct RingSlot {
    inputs: wgpu::Buffer,
    outputs: wgpu::Buffer,
    readback: wgpu::Buffer,
    params: wgpu::Buffer,
    bind: wgpu::BindGroup,
    pending_units: usize,
    pending_tick: u64,
    in_flight: bool,
}

/// GPU compute executor for a fixed [`PackedMlp`] with pre-allocated `lag_ticks + 1` ring slots
/// so pipelined readback never stalls the command queue (`ADR-089` / `docs/13-gpu.md`).
pub struct GpuBatchMlp {
    mlp: PackedMlp,
    max_units: usize,
    pipeline: wgpu::ComputePipeline,
    slots: Vec<RingSlot>,
}

impl GpuBatchMlp {
    pub fn new(g: &Gpu, mlp: PackedMlp, max_units: usize, ring_slots: usize) -> Self {
        assert!(max_units >= 1);
        assert!(ring_slots >= 1);
        let pipeline = g.pipeline(SHADER, "main", "ml_batch_int8");

        let w1_buf = g.storage((mlp.w1_packed.len() * 4) as u64, "ml_w1");
        let b1_u32: Vec<u32> = mlp.b1.iter().map(|&v| v as u32).collect();
        let b1_buf = g.storage((b1_u32.len() * 4) as u64, "ml_b1");
        let w2_buf = g.storage((mlp.w2_packed.len() * 4) as u64, "ml_w2");
        let b2_u32: Vec<u32> = mlp.b2.iter().map(|&v| v as u32).collect();
        let b2_buf = g.storage((b2_u32.len() * 4) as u64, "ml_b2");

        g.queue.write_buffer(&w1_buf, 0, as_bytes(&mlp.w1_packed));
        g.queue.write_buffer(&b1_buf, 0, as_bytes(&b1_u32));
        g.queue.write_buffer(&w2_buf, 0, as_bytes(&mlp.w2_packed));
        g.queue.write_buffer(&b2_buf, 0, as_bytes(&b2_u32));

        let in_bytes = (max_units * mlp.in_words * 4) as u64;
        let out_bytes = (max_units * mlp.out_words() * 4) as u64;
        let layout = pipeline.get_bind_group_layout(0);

        let mut slots = Vec::with_capacity(ring_slots);
        for s in 0..ring_slots {
            let inputs = g.storage(in_bytes, &format!("ml_in_{s}"));
            let outputs = g.storage(out_bytes, &format!("ml_out_{s}"));
            let readback = g.readback_buf(out_bytes);
            let params = g.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(&format!("ml_params_{s}")),
                size: 16,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind = g.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(&format!("ml_bind_{s}")),
                layout: &layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: inputs.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: w1_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: b1_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: w2_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: b2_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: outputs.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: params.as_entire_binding(),
                    },
                ],
            });
            slots.push(RingSlot {
                inputs,
                outputs,
                readback,
                params,
                bind,
                pending_units: 0,
                pending_tick: 0,
                in_flight: false,
            });
        }

        Self {
            mlp,
            max_units,
            pipeline,
            slots,
        }
    }

    pub fn mlp(&self) -> &PackedMlp {
        &self.mlp
    }

    pub fn max_units(&self) -> usize {
        self.max_units
    }

    /// Encode one batch dispatch + copy to readback staging buffer into slot `slot_idx`.
    pub fn submit_slot(
        &mut self,
        g: &Gpu,
        slot_idx: usize,
        tick: u64,
        units: usize,
        packed_inputs: &[u32],
    ) {
        assert!(units <= self.max_units);
        assert_eq!(packed_inputs.len(), units * self.mlp.in_words);
        let slot = &mut self.slots[slot_idx];
        assert!(!slot.in_flight, "ring slot {slot_idx} still in flight");

        let params = Params {
            units: units as u32,
            in_words: self.mlp.in_words as u32,
            hid_dim: self.mlp.hid_padded as u32,
            out_dim: self.mlp.out_padded as u32,
        };
        g.queue
            .write_buffer(&slot.params, 0, as_bytes(&params.to_words()));
        if units > 0 {
            g.queue.write_buffer(&slot.inputs, 0, as_bytes(packed_inputs));
        }

        let mut enc = g.device.create_command_encoder(&Default::default());
        if units > 0 {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &slot.bind, &[]);
            pass.dispatch_workgroups((units as u32).div_ceil(64), 1, 1);
            drop(pass);
            let out_bytes = (units * self.mlp.out_words() * 4) as u64;
            enc.copy_buffer_to_buffer(&slot.outputs, 0, &slot.readback, 0, out_bytes);
        }
        g.queue.submit([enc.finish()]);
        slot.pending_units = units;
        slot.pending_tick = tick;
        slot.in_flight = true;
    }

    /// Map and read back slot `slot_idx` (must be `in_flight`), returning `(tick, packed_outputs)`
    /// or `Err` if device poll or `map_async` fails. Always clears `slot.in_flight`.
    pub fn try_readback_slot(
        &mut self,
        g: &Gpu,
        slot_idx: usize,
    ) -> Result<(u64, Vec<u32>), String> {
        let slot = &mut self.slots[slot_idx];
        assert!(slot.in_flight, "ring slot {slot_idx} not in flight");
        let units = slot.pending_units;
        let tick = slot.pending_tick;
        let out_words = units * self.mlp.out_words();
        if out_words == 0 {
            slot.in_flight = false;
            return Ok((tick, Vec::new()));
        }
        let bytes = (out_words * 4) as u64;
        let (tx, rx) = std::sync::mpsc::channel();
        slot.readback
            .slice(0..bytes)
            .map_async(wgpu::MapMode::Read, move |r| {
                let _ = tx.send(r);
            });
        if let Err(e) = g.try_wait() {
            slot.readback.unmap();
            slot.in_flight = false;
            return Err(format!("gpu poll failed: {e}"));
        }
        match rx.recv() {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                slot.readback.unmap();
                slot.in_flight = false;
                return Err(format!("gpu map_async failed: {e}"));
            }
            Err(e) => {
                slot.readback.unmap();
                slot.in_flight = false;
                return Err(format!("gpu map_async channel closed: {e}"));
            }
        }
        let view = slot.readback.slice(0..bytes).get_mapped_range();
        let res: Vec<u32> = view
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        drop(view);
        slot.readback.unmap();
        slot.in_flight = false;
        Ok((tick, res))
    }

    /// Release an in-flight slot without mapping when the GPU path has already been disabled.
    pub fn cancel_slot(&mut self, slot_idx: usize) {
        if let Some(slot) = self.slots.get_mut(slot_idx) {
            slot.in_flight = false;
        }
    }

    /// Map and read back slot `slot_idx` (must be `in_flight`), returning `(tick, packed_outputs)`.
    pub fn readback_slot(&mut self, g: &Gpu, slot_idx: usize) -> (u64, Vec<u32>) {
        self.try_readback_slot(g, slot_idx)
            .expect("gpu readback_slot")
    }

    /// Convenience synchronous execution (used by conformance tests & `lag = 0` benchmarks).
    /// Honors the process-global [`GPU_ML_VERIFIED_OK`] latch (`docs/13-gpu.md:110`): if tripped
    /// or if readback fails, falls back cleanly to [`cpu_eval_batch`]. Automatically chunks
    /// batches larger than `max_units` without panicking.
    pub fn eval_sync(&mut self, g: &Gpu, units: usize, packed_inputs: &[u32]) -> Vec<u32> {
        assert_eq!(packed_inputs.len(), units * self.mlp.in_words);
        if !gpu_ml_verified_ok() {
            return cpu_eval_batch(&self.mlp, units, packed_inputs);
        }
        if units <= self.max_units {
            self.submit_slot(g, 0, 0, units, packed_inputs);
            return match self.try_readback_slot(g, 0) {
                Ok((_, out)) => out,
                Err(_) => {
                    disable_gpu_ml_globally();
                    cpu_eval_batch(&self.mlp, units, packed_inputs)
                }
            };
        }
        let mut out = Vec::with_capacity(units * self.mlp.out_words());
        let mut offset = 0usize;
        while offset < units {
            let chunk = (units - offset).min(self.max_units);
            let start = offset * self.mlp.in_words;
            let end = (offset + chunk) * self.mlp.in_words;
            self.submit_slot(g, 0, 0, chunk, &packed_inputs[start..end]);
            match self.try_readback_slot(g, 0) {
                Ok((_, part)) => out.extend(part),
                Err(_) => {
                    disable_gpu_ml_globally();
                    return cpu_eval_batch(&self.mlp, units, packed_inputs);
                }
            }
            offset += chunk;
        }
        out
    }
}

fn startup_probe_inputs(in_dim: usize, in_words: usize, units: usize) -> Vec<u32> {
    let mut raw = vec![0i8; units * in_dim];
    for u in 0..units {
        for k in 0..in_dim {
            let idx = u * in_dim + k;
            raw[idx] = match u {
                0 => 127,
                1 => -127,
                2 => {
                    if k % 2 == 0 {
                        127
                    } else {
                        -127
                    }
                }
                3 => i8::MIN,
                _ => {
                    let mut x = 0xA5A5_1337u32 ^ (idx as u32).wrapping_mul(0x9E37_79B9);
                    x ^= x >> 16;
                    x = x.wrapping_mul(0x85EB_CA6B);
                    x ^= x >> 13;
                    ((x % 255) as i32 - 127) as i8
                }
            };
        }
    }
    let packed = pack_inputs_i8(units, in_dim, &raw);
    debug_assert_eq!(packed.len(), units * in_words);
    packed
}

fn verify_gpu_startup(g: &Gpu, runner: &mut GpuBatchMlp) -> bool {
    let probe_units = runner.max_units().min(16).max(1);
    let mlp = runner.mlp().clone();
    let probe_inputs = startup_probe_inputs(mlp.in_dim, mlp.in_words, probe_units);
    let expected = cpu_eval_batch(&mlp, probe_units, &probe_inputs);
    let got = runner.eval_sync(g, probe_units, &probe_inputs);
    got == expected
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FaultInjection {
    None,
    ArmOnNextVerify,
    Active,
    FailNextReadback,
}

/// Distinguishes normal headless/no-adapter operation from real device or conformance failures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuStatus {
    /// Verified GPU compute path is active.
    Active,
    /// No GPU device was provided to the runner (normal CPU-only mode).
    NoAdapter,
    /// Global `GPU_ML_VERIFIED_OK` latch was disabled before or during execution.
    DisabledGlobally,
    /// Startup conformance batch diverged from CPU reference.
    StartupMismatch,
    /// Periodic conformance verification diverged from CPU reference.
    VerifyMismatch,
    /// Device handle was dropped or poll/map readback returned an error.
    ReadbackError,
}

enum QueuedBatch {
    Cpu {
        tick: u64,
        outputs: Vec<u32>,
    },
    Gpu {
        slot_idx: usize,
        tick: u64,
        units: usize,
        /// Retained for every in-flight GPU batch so if verification fails on an earlier
        /// tick (or GPU becomes unavailable), all remaining in-flight entries re-evaluate
        /// cleanly via `cpu_eval_batch` instead of returning unverified GPU outputs.
        raw_inputs: Vec<u32>,
        verify_this_tick: bool,
    },
}

/// Deterministic `lag_ticks`-pipelined batch runner (`ADR-089`, `ADR-092`, `docs/13-gpu.md`).
///
/// Whether running on CPU-only (headless / small batch `< min_batch_for_gpu` / oversized batch
/// `> max_units`) or on Vulkan GPU, outputs arrive on the EXACT same tick `submit_tick + lag_ticks`
/// and are guaranteed bit-identical.
///
/// Lag policy (`docs/13-gpu.md`): `lag_ticks = 1..=2` applies strictly to advisory/tactical ML
/// inference outside same-tick collision, passability, rock connectivity, and combat damage.
///
/// Verification contract:
/// - `new()` executes a real startup GPU-vs-CPU conformance batch whenever a GPU is supplied,
///   so `verify_every == 0` ("startup conformance only") genuinely verifies parity before any
///   GPU output is trusted.
/// - Any real hardware mismatch flips the process-global [`GPU_ML_VERIFIED_OK`] flag to `false`
///   (`docs/13-gpu.md:110`) and re-evaluates BOTH the mismatching tick and every already-in-flight
///   `QueuedBatch::Gpu` entry on [`cpu_eval_batch`].
pub struct PipelinedBatchRunner {
    mlp: PackedMlp,
    lag_ticks: usize,
    min_batch_for_gpu: usize,
    max_units: usize,
    verify_every: u64,
    gpu: Option<GpuBatchMlp>,
    local_gpu_ok: bool,
    startup_verified: bool,
    status: GpuStatus,
    next_slot: usize,
    gpu_batches_since_verify: u64,
    gpu_fallback_recomputes: u64,
    fault_injection: FaultInjection,
    queue: VecDeque<QueuedBatch>,
}

impl PipelinedBatchRunner {
    pub fn new(
        g: Option<&Gpu>,
        mlp: PackedMlp,
        lag_ticks: usize,
        min_batch_for_gpu: usize,
        max_units: usize,
        verify_every: u64,
    ) -> Self {
        assert!((1..=2).contains(&lag_ticks));
        let ring_slots = lag_ticks + 1;
        let mut gpu = None;
        let mut local_gpu_ok = false;
        let mut startup_verified = false;
        let mut status = if g.is_none() {
            GpuStatus::NoAdapter
        } else if !gpu_ml_verified_ok() {
            GpuStatus::DisabledGlobally
        } else {
            GpuStatus::NoAdapter
        };

        if max_units >= 1 && gpu_ml_verified_ok() {
            if let Some(dev) = g {
                let mut runner = GpuBatchMlp::new(dev, mlp.clone(), max_units, ring_slots);
                if verify_gpu_startup(dev, &mut runner) {
                    gpu = Some(runner);
                    local_gpu_ok = true;
                    startup_verified = true;
                    status = GpuStatus::Active;
                } else {
                    status = GpuStatus::StartupMismatch;
                    disable_gpu_ml_globally();
                }
            }
        }

        Self {
            mlp,
            lag_ticks,
            min_batch_for_gpu,
            max_units,
            verify_every,
            gpu,
            local_gpu_ok,
            startup_verified,
            status,
            next_slot: 0,
            gpu_batches_since_verify: 0,
            gpu_fallback_recomputes: 0,
            fault_injection: FaultInjection::None,
            queue: VecDeque::with_capacity(ring_slots),
        }
    }

    pub fn gpu_path_active(&self) -> bool {
        self.gpu.is_some() && self.local_gpu_ok && gpu_ml_verified_ok()
    }

    /// Current runner status, distinguishing normal `NoAdapter` CPU mode from real GPU/readback faults.
    pub fn status(&self) -> GpuStatus {
        if self.status == GpuStatus::Active && !gpu_ml_verified_ok() {
            GpuStatus::DisabledGlobally
        } else {
            self.status
        }
    }

    /// Returns `true` if `new()` ran and passed the startup GPU-vs-CPU conformance batch.
    pub fn startup_verified(&self) -> bool {
        self.startup_verified
    }

    /// Number of in-flight GPU batches that were recomputed on CPU due to mismatch or missing GPU.
    pub fn gpu_fallback_recomputes(&self) -> u64 {
        self.gpu_fallback_recomputes
    }

    /// Instance-local fault injection hook for testing delayed-mismatch lockstep fallback
    /// without poisoning the process-global [`GPU_ML_VERIFIED_OK`] flag for parallel tests.
    ///
    /// Once armed, the next verified GPU batch readback is corrupted (simulating a broken GPU),
    /// tripping local fallback and corrupting all subsequent in-flight readbacks on this runner
    /// so tests can prove every remaining in-flight GPU entry is discarded and recomputed on CPU.
    pub fn force_mismatch_on_next_verify(&mut self) {
        self.fault_injection = FaultInjection::ArmOnNextVerify;
    }

    /// Instance-local fault injection hook simulating a `poll` / `map_async` readback error on the
    /// next popped GPU batch without poisoning global [`GPU_ML_VERIFIED_OK`] for parallel tests.
    pub fn force_readback_error_on_next_pop(&mut self) {
        self.fault_injection = FaultInjection::FailNextReadback;
    }

    /// Submit tick `tick`'s batch and return the ready output from `tick - lag_ticks` (if any).
    pub fn step(
        &mut self,
        g: Option<&Gpu>,
        tick: u64,
        units: usize,
        packed_inputs: &[u32],
    ) -> Option<(u64, Vec<u32>)> {
        assert_eq!(packed_inputs.len(), units * self.mlp.in_words);

        let use_gpu = self.gpu_path_active()
            && units >= self.min_batch_for_gpu
            && units <= self.max_units
            && g.is_some();

        if use_gpu {
            let slot_idx = self.next_slot;
            let ring_len = self.lag_ticks + 1;
            self.next_slot = (self.next_slot + 1) % ring_len;
            let dev = g.expect("gpu present");
            self.gpu
                .as_mut()
                .expect("gpu runner")
                .submit_slot(dev, slot_idx, tick, units, packed_inputs);
            let verify_this_tick = self.verify_every > 0
                && (tick % self.verify_every == 0
                    || self.gpu_batches_since_verify >= self.verify_every);
            if verify_this_tick {
                self.gpu_batches_since_verify = 0;
            } else if self.verify_every > 0 {
                self.gpu_batches_since_verify = self.gpu_batches_since_verify.saturating_add(1);
            }
            self.queue.push_back(QueuedBatch::Gpu {
                slot_idx,
                tick,
                units,
                raw_inputs: packed_inputs.to_vec(),
                verify_this_tick,
            });
        } else {
            let outputs = cpu_eval_batch(&self.mlp, units, packed_inputs);
            self.queue.push_back(QueuedBatch::Cpu { tick, outputs });
        }

        if self.queue.len() <= self.lag_ticks {
            return None;
        }
        Some(self.pop_oldest(g))
    }

    /// Drain remaining pipelined batches at end of simulation.
    pub fn flush(&mut self, g: Option<&Gpu>) -> Vec<(u64, Vec<u32>)> {
        let mut drained = Vec::with_capacity(self.queue.len());
        while !self.queue.is_empty() {
            drained.push(self.pop_oldest(g));
        }
        drained
    }

    fn pop_oldest(&mut self, g: Option<&Gpu>) -> (u64, Vec<u32>) {
        match self.queue.pop_front().expect("nonempty pipeline queue") {
            QueuedBatch::Cpu { tick, outputs } => (tick, outputs),
            QueuedBatch::Gpu {
                slot_idx,
                tick,
                units,
                raw_inputs,
                verify_this_tick,
            } => {
                // Bypass map_async completely if GPU was already disabled locally or globally.
                if !self.gpu_path_active() {
                    if let Some(gpu_runner) = self.gpu.as_mut() {
                        gpu_runner.cancel_slot(slot_idx);
                    }
                    self.gpu = None;
                    if self.status == GpuStatus::Active {
                        self.status = GpuStatus::DisabledGlobally;
                    }
                    self.gpu_fallback_recomputes = self.gpu_fallback_recomputes.saturating_add(1);
                    return (tick, cpu_eval_batch(&self.mlp, units, &raw_inputs));
                }

                // Never panic if GPU is unavailable on pop: drop GPU runner and recompute on CPU.
                let (Some(dev), Some(gpu_runner)) = (g, self.gpu.as_mut()) else {
                    self.gpu = None;
                    self.local_gpu_ok = false;
                    self.status = GpuStatus::ReadbackError;
                    self.gpu_fallback_recomputes = self.gpu_fallback_recomputes.saturating_add(1);
                    return (tick, cpu_eval_batch(&self.mlp, units, &raw_inputs));
                };

                if self.fault_injection == FaultInjection::FailNextReadback {
                    gpu_runner.cancel_slot(slot_idx);
                    self.gpu = None;
                    self.local_gpu_ok = false;
                    self.status = GpuStatus::ReadbackError;
                    self.fault_injection = FaultInjection::None;
                    self.gpu_fallback_recomputes = self.gpu_fallback_recomputes.saturating_add(1);
                    return (tick, cpu_eval_batch(&self.mlp, units, &raw_inputs));
                }

                let (got_tick, mut got_out) = match gpu_runner.try_readback_slot(dev, slot_idx) {
                    Ok(pair) => pair,
                    Err(_) => {
                        self.gpu = None;
                        self.local_gpu_ok = false;
                        self.status = GpuStatus::ReadbackError;
                        disable_gpu_ml_globally();
                        self.gpu_fallback_recomputes =
                            self.gpu_fallback_recomputes.saturating_add(1);
                        return (tick, cpu_eval_batch(&self.mlp, units, &raw_inputs));
                    }
                };
                assert_eq!(got_tick, tick);

                let mut fault_injected = false;
                match self.fault_injection {
                    FaultInjection::None | FaultInjection::FailNextReadback => {}
                    FaultInjection::ArmOnNextVerify => {
                        if verify_this_tick {
                            self.fault_injection = FaultInjection::Active;
                            fault_injected = true;
                            for w in &mut got_out {
                                *w ^= 0xA5A5_5A5A;
                            }
                        }
                    }
                    FaultInjection::Active => {
                        fault_injected = true;
                        for w in &mut got_out {
                            *w ^= 0xA5A5_5A5A;
                        }
                    }
                }

                if verify_this_tick {
                    let expected = cpu_eval_batch(&self.mlp, units, &raw_inputs);
                    if got_out != expected || (fault_injected && units == 0) {
                        self.local_gpu_ok = false;
                        self.status = GpuStatus::VerifyMismatch;
                        if !fault_injected {
                            // ADR-092 / docs/13-gpu.md:110: real hardware mismatch disables
                            // the verified GPU ML path globally across all runners.
                            disable_gpu_ml_globally();
                        }
                        self.gpu_fallback_recomputes =
                            self.gpu_fallback_recomputes.saturating_add(1);
                        return (tick, expected);
                    }
                }

                (tick, got_out)
            }
        }
    }
}
