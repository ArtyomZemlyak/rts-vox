//! GPU compute/indirect 6-way lit combat VFX system (`32,768` particles, `<= 2.5 MiB` VRAM).
//!
//! Pure presentation layer (`docs/13-gpu.md` render mode): receives fire/smoke/spark/dust/
//! debris-trail spawn descriptors from Main World (`GpuVfxQueue`), simulates curl-noise
//! turbulence, buoyancy/gravity, quadratic air drag, ground bounce/slide, frustum culling,
//! and `draw_indirect` compaction on the GPU (`vfx_sim.wgsl`), and shades with an analytical
//! 6-way directional lightmap basis + Henyey-Greenstein scattering + soft depth fade
//! (`vfx_draw.wgsl`). Never writes back to simulation state.

use crate::gas::{GasCamera, GasInput, GasSystems};
use bevy::core_pipeline::prepass::ViewPrepassTextures;
use bevy::core_pipeline::{Core3d, Core3dSystems};
use bevy::post_process::bloom::bloom;
use bevy::prelude::*;
use bevy::render::camera::ExtractedCamera;
use bevy::render::diagnostic::RecordDiagnostics;
use bevy::render::extract_component::ExtractComponentPlugin;
use bevy::render::extract_resource::{ExtractResource, ExtractResourcePlugin};
use bevy::render::render_resource::binding_types::*;
use bevy::render::render_resource::*;
use bevy::render::renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery};
use bevy::render::view::{ExtractedView, ViewTarget};
use bevy::render::{Render, RenderApp, RenderStartup, RenderSystems};
use bevy::shader::Shader;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};

/// Render-schedule system set for the GPU combat VFX pass.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum GpuVfxSystems {
    Render,
}

/// Persistent GPU particle ring capacity (`32,768` slots; power of two for bitmask wrap).
pub const MAX_PARTICLES: u32 = 32_768;
/// Power-of-two ring bitmask (`MAX_PARTICLES - 1`), guaranteeing zero modulo wrap.
pub const RING_MASK: u32 = MAX_PARTICLES - 1;
/// Maximum particles uploaded per frame from Main World into the GPU staging spawn buffer.
pub const MAX_SPAWNS_PER_FRAME: usize = 2_048;
/// Maximum retained unacknowledged Main-World spawns if RenderWorld is lagging or headless.
const MAX_PENDING_SPAWNS: usize = 8_192;

/// Number of indirect draw buckets (`0`: 6-way lit alpha-blended, `1`: additive sparks/embers).
pub const INDIRECT_BUCKETS: usize = 2;

/// GPU particle visual and physical archetype.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParticleArchetype {
    DenseSmoke = 0,
    Fireball = 1,
    HotSpark = 2,
    GroundDust = 3,
    DebrisTrail = 4,
    SteamVapor = 5,
    ColdVapor = 6,
    FuelFlame = 7,
    WreckJet = 8,
}

/// GPU particle blend bucket selection.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParticleBlend {
    /// Premultiplied alpha 6-way directional lit shading (`fs_vfx_lit`).
    AlphaLit = 0,
    /// Order-independent additive HDR incandescent shading (`fs_vfx_add`).
    Additive = 1,
}

/// Compact 64-byte aligned GPU particle (`4 x 16 B`, `32,768 * 64 B = 2.00 MiB`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GpuParticle {
    /// `xyz` = world position, `w` = age in seconds.
    pub pos_age: [f32; 4],
    /// `xyz` = world velocity (units/s), `w` = lifetime in seconds (`<= 0.0` = inactive).
    pub vel_life: [f32; 4],
    /// `x` = start radius, `y` = end radius, `z` = ground bounce/slide floor Y (`-1000.0` disables), `w` = air drag.
    pub size_phys: [f32; 4],
    /// `x` = packed `(r16, g16)` in `[0..16]`, `y` = packed `(b16, a16)` in `[0..16, 0..2]`,
    /// `z` = `arch | (blend << 8) | (stretch_u8 << 16) | (bounce_u8 << 24)`, `w` = deterministic seed.
    pub color_meta: [u32; 4],
}

#[inline]
fn pack_hdr_u16(v: f32) -> u32 {
    ((v.clamp(0.0, 16.0) / 16.0) * 65535.0).round() as u32
}

#[inline]
fn pack_alpha_u16(a: f32) -> u32 {
    ((a.clamp(0.0, 2.0) / 2.0) * 65535.0).round() as u32
}

impl GpuParticle {
    /// Packs a particle with HDR linear colour (`[0..16]`), alpha (`[0..2]`), velocity stretch
    /// (`[1..12]`), and ground bounce restitution (`[0..1]`) into 64 bytes with zero NaN bitcasts.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        pos: Vec3,
        vel: Vec3,
        life: f32,
        start_radius: f32,
        end_radius: f32,
        floor_y: f32,
        drag: f32,
        color_rgba: [f32; 4],
        archetype: ParticleArchetype,
        blend: ParticleBlend,
        max_stretch: f32,
        bounce: f32,
        seed: u32,
    ) -> Self {
        let rg = pack_hdr_u16(color_rgba[0]) | (pack_hdr_u16(color_rgba[1]) << 16);
        let ba = pack_hdr_u16(color_rgba[2]) | (pack_alpha_u16(color_rgba[3]) << 16);
        let stretch_u8 = (((max_stretch.clamp(1.0, 12.0) - 1.0) / 11.0) * 255.0).round() as u32;
        let bounce_u8 = (bounce.clamp(0.0, 1.0) * 255.0).round() as u32;
        let meta = u32::from(archetype as u8)
            | (u32::from(blend as u8) << 8)
            | (stretch_u8 << 16)
            | (bounce_u8 << 24);
        Self {
            pos_age: [pos.x, pos.y, pos.z, 0.0],
            vel_life: [vel.x, vel.y, vel.z, life.max(0.01)],
            size_phys: [
                start_radius.max(0.05),
                end_radius.max(0.05),
                floor_y,
                drag.max(0.0),
            ],
            color_meta: [rg, ba, meta, seed],
        }
    }

    #[inline]
    pub fn with_age(mut self, age: f32) -> Self {
        self.pos_age[3] = age.max(0.0);
        self
    }

    /// Advances an aged particle along its GPU physics trajectory (buoyancy/gravity,
    /// quadratic drag, and ground bounce/slide) for replay restoration so aged puffs
    /// appear along their flight path instead of piling up at their birth origin.
    /// Returns `None` if `age >= life`.
    pub fn advance_for_age(mut self, age: f32, gravity: f32) -> Option<Self> {
        let life = self.vel_life[3];
        if !age.is_finite() || !life.is_finite() || life <= 0.0 || age >= life {
            return None;
        }
        let age = age.max(0.0);
        if age <= 1e-6 {
            self.pos_age[3] = 0.0;
            return Some(self);
        }
        let meta = self.color_meta[2];
        let arch = meta & 255;
        let bounce = ((meta >> 24) & 255) as f32 / 255.0;
        let seed = self.color_meta[3];
        let floor_y = self.size_phys[2];
        let drag = self.size_phys[3].max(0.0);
        let gravity = gravity.max(1.0);

        let steps = (age / 0.05).ceil().clamp(1.0, 128.0) as u32;
        let dt = age / steps as f32;
        let mut pos = Vec3::new(self.pos_age[0], self.pos_age[1], self.pos_age[2]);
        let mut vel = Vec3::new(self.vel_life[0], self.vel_life[1], self.vel_life[2]);
        let mut cur_age = 0.0f32;

        for _ in 0..steps {
            cur_age += dt;
            let t = (cur_age / life.max(1e-4)).clamp(0.0, 1.0);
            let accel_y = if arch == ParticleArchetype::DenseSmoke as u32 {
                7.2 + (2.1 - 7.2) * t
            } else if arch == ParticleArchetype::Fireball as u32
                || arch == ParticleArchetype::FuelFlame as u32
                || arch == ParticleArchetype::WreckJet as u32
            {
                14.5 + (3.2 - 14.5) * t
            } else if arch == ParticleArchetype::HotSpark as u32 {
                -gravity
            } else if arch == ParticleArchetype::GroundDust as u32 {
                1.8 + (-3.2 - 1.8) * t
            } else if arch == ParticleArchetype::DebrisTrail as u32 {
                3.4 + (1.4 - 3.4) * t
            } else if arch == ParticleArchetype::SteamVapor as u32 {
                5.5 + (2.4 - 5.5) * t
            } else {
                1.6
            };

            vel.y += accel_y * dt;
            let speed = vel.length();
            let damp = 1.0 / (1.0 + drag * dt * (1.0 + 0.035 * speed));
            vel *= damp;
            pos += vel * dt;

            if floor_y > -500.0 {
                let radius = self.size_phys[0] + (self.size_phys[1] - self.size_phys[0]) * t;
                let contact_y = floor_y
                    + if arch == ParticleArchetype::HotSpark as u32 {
                        0.14
                    } else {
                        radius * 0.22
                    };
                if pos.y < contact_y && vel.y < 0.0 {
                    pos.y = contact_y;
                    if bounce > 0.02 {
                        vel.y = -vel.y * bounce;
                        vel.x *= 0.72;
                        vel.z *= 0.72;
                    } else {
                        let spill = (-vel.y * 0.35).min(6.0);
                        let seed_ang = (seed & 4095) as f32 * (std::f32::consts::TAU / 4096.0);
                        vel.x = vel.x * 0.88 + seed_ang.cos() * spill;
                        vel.z = vel.z * 0.88 + seed_ang.sin() * spill;
                        vel.y = 0.0;
                    }
                }
            }
        }

        self.pos_age = [pos.x, pos.y, pos.z, age];
        self.vel_life = [vel.x, vel.y, vel.z, life];
        Some(self)
    }

    #[inline]
    pub fn to_words(self) -> [u32; 16] {
        [
            self.pos_age[0].to_bits(),
            self.pos_age[1].to_bits(),
            self.pos_age[2].to_bits(),
            self.pos_age[3].to_bits(),
            self.vel_life[0].to_bits(),
            self.vel_life[1].to_bits(),
            self.vel_life[2].to_bits(),
            self.vel_life[3].to_bits(),
            self.size_phys[0].to_bits(),
            self.size_phys[1].to_bits(),
            self.size_phys[2].to_bits(),
            self.size_phys[3].to_bits(),
            self.color_meta[0],
            self.color_meta[1],
            self.color_meta[2],
            self.color_meta[3],
        ]
    }
}

/// Computes total GPU VRAM bytes allocated for the persistent VFX buffers.
pub const fn vfx_pool_vram_bytes() -> usize {
    let particles = (MAX_PARTICLES as usize) * std::mem::size_of::<GpuParticle>();
    let visible = (MAX_PARTICLES as usize) * INDIRECT_BUCKETS * std::mem::size_of::<u32>();
    let spawns = MAX_SPAWNS_PER_FRAME * std::mem::size_of::<GpuParticle>();
    let indirect = INDIRECT_BUCKETS * 16 * 2;
    particles + visible + spawns + indirect
}

/// Computes the ring destination slot for `(ring_head, offset)` modulo `MAX_PARTICLES`.
#[inline]
pub const fn ring_slot(ring_head: u32, offset: u32) -> u32 {
    ring_head.wrapping_add(offset) & RING_MASK
}

/// Evaluates the quad corner for `vertex_index` in `0..6` mirroring `vfx_draw.wgsl::vs_vfx`:
/// Tri 0 = `(BL, BR, TR)`, Tri 1 = `(BL, TR, TL)` covering `[-1, 1]^2` with zero overlap.
#[inline]
pub const fn vfx_quad_corner(vertex_index: u32) -> [f32; 2] {
    if vertex_index == 1 {
        [1.0, -1.0]
    } else if vertex_index == 2 || vertex_index == 4 {
        [1.0, 1.0]
    } else if vertex_index == 5 {
        [-1.0, 1.0]
    } else {
        [-1.0, -1.0]
    }
}

/// Builds the two initial 16-byte `DrawIndirectArgs` templates (`vertex_count = 6`, `instance_count = 0`).
pub const fn make_indirect_init_words() -> [u32; INDIRECT_BUCKETS * 4] {
    [
        6, 0, 0, 0, // bucket 0: 6-way lit alpha-blended quads
        6, 0, 0, 0, // bucket 1: additive hot sparks/embers (uses dynamic bucket_offset, first_instance = 0)
    ]
}

/// Main-world GPU VFX spawn queue with pipelined-safe acknowledgement.
#[derive(Resource)]
pub struct GpuVfxQueue {
    uploaded_serial: Arc<AtomicU64>,
    next_serial: u64,
    pending: Vec<(u64, GpuParticle)>,
    sim_time: f32,
    gravity: f32,
    clear_epoch: u64,
    generation: u64,
}

impl Default for GpuVfxQueue {
    fn default() -> Self {
        Self {
            uploaded_serial: Arc::new(AtomicU64::new(0)),
            next_serial: 1,
            pending: Vec::with_capacity(512),
            sim_time: 0.0,
            gravity: 38.0,
            clear_epoch: 1,
            generation: 0,
        }
    }
}

impl GpuVfxQueue {
    /// Retires acknowledged spawns, updates presentation clock/gravity, and bumps
    /// `clear_epoch` whenever the scene generation resets or rewinds in time.
    pub fn begin_frame(&mut self, sim_time: f32, gravity: f32, generation: u64) {
        let ack = self.uploaded_serial.load(Ordering::Acquire);
        if !self.pending.is_empty() {
            self.pending.retain(|&(serial, _)| serial > ack);
        }
        if generation != self.generation || sim_time + 1e-3 < self.sim_time {
            self.pending.clear();
            self.generation = generation;
            self.clear_epoch = self.clear_epoch.wrapping_add(1);
        }
        self.sim_time = sim_time;
        self.gravity = gravity.max(1.0);
    }

    /// Explicitly clears all active GPU particles (e.g. scene reset / replay restore).
    pub fn clear(&mut self) {
        self.pending.clear();
        self.clear_epoch = self.clear_epoch.wrapping_add(1);
    }

    /// Enqueues a single particle for GPU simulation and 6-way lit or additive rendering.
    #[inline]
    pub fn push(&mut self, particle: GpuParticle) {
        if self.pending.len() >= MAX_PENDING_SPAWNS {
            let drop_n = self.pending.len() + 1 - MAX_PENDING_SPAWNS;
            self.pending.drain(..drop_n);
        }
        let serial = self.next_serial;
        self.next_serial = self.next_serial.wrapping_add(1);
        self.pending.push((serial, particle));
    }

    /// Convenience helper for spawning a rich 6-way lit explosion white flash + fireball +
    /// smoke + spark burst, advancing sub-particles by `age` on replay restore.
    pub fn push_explosion_burst(
        &mut self,
        at: Vec3,
        scale: f32,
        floor_y: f32,
        seed: u32,
        age: f32,
    ) {
        let s = scale.clamp(0.4, 3.0);
        let gravity = self.gravity;
        let age = age.max(0.0);
        // Crisp initial white-hot detonation flash (additive HDR core ~[21.6, 16.7, 8.9]).
        if let Some(flash) = GpuParticle::new(
            at + Vec3::Y * (2.5 * s),
            Vec3::Y * (2.5 * s),
            0.11,
            6.2 * s,
            9.5 * s,
            floor_y,
            2.0,
            [16.0, 12.4, 6.6, 0.92],
            ParticleArchetype::Fireball,
            ParticleBlend::Additive,
            1.0,
            0.0,
            seed.wrapping_add(7),
        )
        .advance_for_age(age, gravity)
        {
            self.push(flash);
        }
        // Core boiling fireballs (6-way lit with blackbody inner core).
        for i in 0..6u32 {
            let h = hash_u32(seed.wrapping_add(i.wrapping_mul(31)));
            let ang = (i as f32 + h * 0.65) * (std::f32::consts::TAU / 6.0);
            let radial = Vec3::new(ang.cos(), 0.0, ang.sin());
            let h2 = hash_u32(seed.wrapping_add(i.wrapping_mul(53) + 7));
            if let Some(p) = GpuParticle::new(
                at + radial * (1.5 * s) + Vec3::Y * (1.2 + h2 * 2.5) * s,
                radial * (6.0 + h * 14.0) * s + Vec3::Y * (10.0 + h2 * 16.0) * s,
                0.42 + h2 * 0.45,
                2.8 * s,
                (7.5 + h * 4.5) * s,
                floor_y,
                1.6,
                [0.24, 0.16, 0.11, 0.92],
                ParticleArchetype::Fireball,
                ParticleBlend::AlphaLit,
                1.0,
                0.0,
                seed.wrapping_add(i * 17),
            )
            .advance_for_age(age, gravity)
            {
                self.push(p);
            }
        }
        // Dense billowing charcoal smoke plumes (6-way lit).
        for i in 0..8u32 {
            let h = hash_u32(seed.wrapping_add(i.wrapping_mul(41) + 19));
            let h2 = hash_u32(seed.wrapping_add(i.wrapping_mul(73) + 29));
            let ang = (i as f32 + h) * (std::f32::consts::TAU / 8.0);
            let radial = Vec3::new(ang.cos(), 0.0, ang.sin());
            let shade = 0.09 + h2 * 0.07;
            if let Some(p) = GpuParticle::new(
                at + radial * (2.5 * s) + Vec3::Y * (1.8 + h * 2.5) * s,
                radial * (9.0 + h * 16.0) * s + Vec3::Y * (8.0 + h2 * 13.0) * s,
                1.4 + h2 * 1.4,
                3.2 * s,
                (10.0 + h * 6.0) * s,
                floor_y,
                1.25,
                [shade, shade * 0.96, shade * 0.92, 0.62],
                ParticleArchetype::DenseSmoke,
                ParticleBlend::AlphaLit,
                1.0,
                0.0,
                seed.wrapping_add(100 + i * 23),
            )
            .advance_for_age(age, gravity)
            {
                self.push(p);
            }
        }
        // Velocity-stretched bouncing hot sparks (additive HDR).
        for i in 0..10u32 {
            let h = hash_u32(seed.wrapping_add(i.wrapping_mul(61) + 3));
            let h2 = hash_u32(seed.wrapping_add(i.wrapping_mul(89) + 11));
            let ang = (i as f32 + h * 0.9) * (std::f32::consts::TAU / 10.0);
            let radial = Vec3::new(ang.cos(), 0.0, ang.sin());
            if let Some(p) = GpuParticle::new(
                at + radial * (1.0 * s) + Vec3::Y * 1.0,
                radial * (24.0 + h * 48.0) * s + Vec3::Y * (16.0 + h2 * 36.0) * s,
                0.35 + h2 * 0.42,
                (0.32 + h * 0.35) * s.min(1.8),
                0.14 * s.min(1.8),
                floor_y,
                0.32,
                [10.5, 6.2, 2.2, 0.95],
                ParticleArchetype::HotSpark,
                ParticleBlend::Additive,
                7.5,
                0.42,
                seed.wrapping_add(200 + i * 37),
            )
            .advance_for_age(age, gravity)
            {
                self.push(p);
            }
        }
    }

    #[inline]
    pub fn gravity(&self) -> f32 {
        self.gravity
    }

    #[inline]
    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    #[inline]
    pub fn clear_epoch(&self) -> u64 {
        self.clear_epoch
    }

    #[inline]
    pub fn sim_time(&self) -> f32 {
        self.sim_time
    }
}

#[inline]
fn hash_u32(mut n: u32) -> f32 {
    n = (n ^ (n >> 16)).wrapping_mul(0x7feb_352d);
    n = (n ^ (n >> 15)).wrapping_mul(0x846c_a68b);
    (n ^ (n >> 16)) as f32 / u32::MAX as f32
}

#[derive(Resource)]
struct ExtractedGpuVfx {
    uploaded_serial: Arc<AtomicU64>,
    max_serial: u64,
    spawns: Vec<[u32; 16]>,
    max_spawn_life: f32,
    sim_time: f32,
    gravity: f32,
    clear_epoch: u64,
}

impl ExtractResource for ExtractedGpuVfx {
    type Source = GpuVfxQueue;

    fn extract_resource(source: &GpuVfxQueue) -> Self {
        let ack = source.uploaded_serial.load(Ordering::Acquire);
        let mut spawns = Vec::new();
        let mut max_serial = ack;
        let mut max_spawn_life = 0.0f32;
        for &(serial, p) in &source.pending {
            if serial <= ack {
                continue;
            }
            if spawns.len() >= MAX_SPAWNS_PER_FRAME {
                break;
            }
            max_serial = max_serial.max(serial);
            let remaining = (p.vel_life[3] - p.pos_age[3]).max(0.1);
            max_spawn_life = max_spawn_life.max(remaining);
            spawns.push(p.to_words());
        }
        Self {
            uploaded_serial: source.uploaded_serial.clone(),
            max_serial,
            spawns,
            max_spawn_life,
            sim_time: source.sim_time,
            gravity: source.gravity,
            clear_epoch: source.clear_epoch,
        }
    }
}

fn le_particle_words_bytes(words: &[[u32; 16]]) -> Cow<'_, [u8]> {
    #[cfg(target_endian = "little")]
    {
        Cow::Borrowed(bytemuck::cast_slice(words))
    }
    #[cfg(target_endian = "big")]
    {
        Cow::Owned(
            words
                .iter()
                .flatten()
                .flat_map(|w| w.to_le_bytes())
                .collect(),
        )
    }
}

fn le_u32_bytes(words: &[u32]) -> Cow<'_, [u8]> {
    #[cfg(target_endian = "little")]
    {
        Cow::Borrowed(bytemuck::cast_slice(words))
    }
    #[cfg(target_endian = "big")]
    {
        Cow::Owned(words.iter().flat_map(|w| w.to_le_bytes()).collect())
    }
}

#[derive(Clone, Copy, Default, ShaderType)]
struct ShaderParticle {
    pos_age: Vec4,
    vel_life: Vec4,
    size_phys: Vec4,
    color_meta: UVec4,
}

#[derive(Clone, Copy, Default, ShaderType)]
struct ShaderIndirectArgs {
    vertex_count: u32,
    instance_count: u32,
    first_vertex: u32,
    first_instance: u32,
}

#[derive(Clone, Copy, Default, ShaderType)]
struct VfxSimUniform {
    clip_from_world: Mat4,
    frustum_planes: [Vec4; 6],
    camera_pos_ortho: Vec4,
    camera_fwd_time: Vec4,
    section: Vec4,
    time_params: Vec4,
    counts: UVec4,
}

#[derive(Clone, Copy, Default, ShaderType)]
struct VfxDrawUniform {
    world_from_clip: Mat4,
    clip_from_world: Mat4,
    camera_pos_ortho: Vec4,
    camera_fwd_time: Vec4,
    sun_dir_intensity: Vec4,
    key_rgb: Vec4,
    sky_up: Vec4,
    sky_down: Vec4,
    section: Vec4,
    viewport_rect: Vec4,
    viewport_bucket: UVec4,
}

struct VfxDrawSpecializer {
    additive: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, SpecializerKey)]
struct VfxPipelineKey {
    format: TextureFormat,
}

impl Specializer<RenderPipeline> for VfxDrawSpecializer {
    type Key = VfxPipelineKey;

    fn specialize(
        &self,
        key: VfxPipelineKey,
        d: &mut RenderPipelineDescriptor,
    ) -> Result<Canonical<VfxPipelineKey>, BevyError> {
        let blend = if self.additive {
            BlendState {
                color: BlendComponent {
                    src_factor: BlendFactor::One,
                    dst_factor: BlendFactor::One,
                    operation: BlendOperation::Add,
                },
                alpha: BlendComponent {
                    src_factor: BlendFactor::Zero,
                    dst_factor: BlendFactor::One,
                    operation: BlendOperation::Add,
                },
            }
        } else {
            BlendState::PREMULTIPLIED_ALPHA_BLENDING
        };
        d.fragment_mut()?.set_target(
            0,
            ColorTargetState {
                format: key.format,
                blend: Some(blend),
                write_mask: ColorWrites::ALL,
            },
        );
        Ok(key)
    }
}

#[derive(Resource)]
struct GpuVfxShaders {
    sim: Handle<Shader>,
    draw: Handle<Shader>,
}

#[derive(Clone, Copy)]
struct GlobalVfxStep {
    sim_offset: u32,
    spawn_count: u32,
    do_clear: bool,
    dt: f32,
    active: bool,
}

#[derive(Clone, Copy)]
enum BitonicStepDispatch {
    Global(u32),
    LocalMerge(u32),
}

type StaticCullKey = (Entity, [u32; 16], [u32; 4], [u32; 4], u32);

#[derive(Component, Clone, Copy)]
struct GpuVfxViewDraw {
    lit_pipeline: CachedRenderPipelineId,
    add_pipeline: CachedRenderPipelineId,
    cull_offset: u32,
    lit_offset: u32,
    add_offset: u32,
    sort_n: u32,
    viewport: Option<[f32; 6]>,
    skip_cull_and_sort: bool,
    active: bool,
}

#[derive(Resource)]
struct GpuVfxPipeline {
    sim_layout: BindGroupLayoutDescriptor,
    draw_layout: BindGroupLayoutDescriptor,
    clear_pipeline: CachedComputePipelineId,
    spawn_pipeline: CachedComputePipelineId,
    integrate_pipeline: CachedComputePipelineId,
    cull_pipeline: CachedComputePipelineId,
    clamp_pad_pipeline: CachedComputePipelineId,
    bitonic_local_pipeline: CachedComputePipelineId,
    bitonic_global_pipeline: CachedComputePipelineId,
    bitonic_merge_pipeline: CachedComputePipelineId,
    lit_variants: Variants<RenderPipeline, VfxDrawSpecializer>,
    add_variants: Variants<RenderPipeline, VfxDrawSpecializer>,

    spawn_buf: Buffer,
    particles_buf: Buffer,
    indirect_buf: Buffer,
    indirect_init_buf: Buffer,
    visible_indices_buf: Buffer,

    sim_uniforms: DynamicUniformBuffer<VfxSimUniform>,
    draw_uniforms: DynamicUniformBuffer<VfxDrawUniform>,
    cached_sim_group: Option<([BufferId; 5], BindGroup)>,
    cached_draw_groups:
        std::sync::Mutex<HashMap<Entity, ([BufferId; 3], TextureViewId, BindGroup)>>,

    _fallback_depth_tex: Texture,
    fallback_depth_view: TextureView,

    ring_head: u32,
    last_sim_time: f32,
    clear_epoch: u64,
    pending_clear: bool,
    active_ttl: f32,
    live_upper_bound: u32,
    global_step: Option<GlobalVfxStep>,
    bitonic_steps: Vec<BitonicStepDispatch>,
    last_static_cull: Option<StaticCullKey>,
    stepped_this_frame: std::sync::atomic::AtomicBool,
}

/// Bind group layout for `vfx_sim.wgsl` (4 SSBOs <= 8, 0 textures <= 16).
pub fn vfx_sim_bind_group_layout() -> BindGroupLayoutDescriptor {
    BindGroupLayoutDescriptor::new(
        "gpu vfx sim",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::COMPUTE,
            (
                uniform_buffer::<VfxSimUniform>(true),
                storage_buffer_read_only::<Vec<ShaderParticle>>(false),
                storage_buffer::<Vec<ShaderParticle>>(false),
                storage_buffer::<Vec<ShaderIndirectArgs>>(false),
                storage_buffer::<Vec<u32>>(false),
            ),
        ),
    )
}

/// Bind group layout for `vfx_draw.wgsl` (2 SSBOs <= 8, 1 depth texture <= 16).
pub fn vfx_draw_bind_group_layout() -> BindGroupLayoutDescriptor {
    BindGroupLayoutDescriptor::new(
        "gpu vfx draw",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::VERTEX,
            (
                (
                    0,
                    uniform_buffer::<VfxDrawUniform>(true)
                        .visibility(ShaderStages::VERTEX_FRAGMENT),
                ),
                (1, storage_buffer_read_only::<Vec<ShaderParticle>>(false)),
                (2, storage_buffer_read_only::<Vec<u32>>(false)),
                (3, texture_depth_2d().visibility(ShaderStages::FRAGMENT)),
            ),
        ),
    )
}

/// Self-contained plugin registering the GPU compute/indirect 6-way lit combat VFX pass.
pub struct GpuVfxPlugin;

impl Plugin for GpuVfxPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<GpuVfxQueue>()
            .add_plugins(ExtractResourcePlugin::<ExtractedGpuVfx>::default());
        if !app.is_plugin_added::<ExtractComponentPlugin<GasCamera>>() {
            app.add_plugins(ExtractComponentPlugin::<GasCamera>::default());
        }

        let Some(mut shaders) = app.world_mut().get_resource_mut::<Assets<Shader>>() else {
            return;
        };
        let sim = shaders.add(Shader::from_wgsl(
            include_str!("vfx_sim.wgsl"),
            "render/src/vfx_sim.wgsl",
        ));
        let draw = shaders.add(Shader::from_wgsl(
            crate::gas::world_shader_source("vfx_draw.wgsl", include_str!("vfx_draw.wgsl")),
            "render/src/vfx_draw.wgsl",
        ));

        let Some(r) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        r.insert_resource(GpuVfxShaders { sim, draw })
            .add_systems(RenderStartup, init_vfx_gpu)
            .add_systems(
                Render,
                prepare_vfx_gpu.in_set(RenderSystems::PrepareBindGroups),
            )
            .add_systems(
                Core3d,
                draw_vfx_gpu
                    .in_set(GpuVfxSystems::Render)
                    .after(GasSystems::Composite)
                    .after(crate::nuclear_volume::NuclearVolumetricSystems::Render)
                    .before(Core3dSystems::EarlyPostProcess)
                    .before(bloom)
                    .before(bevy::core_pipeline::tonemapping::tonemapping),
            );
    }
}

fn init_vfx_gpu(
    mut commands: Commands,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    cache: Res<PipelineCache>,
    shaders: Res<GpuVfxShaders>,
) {
    let sim_layout = vfx_sim_bind_group_layout();
    let clear_pipeline = cache.queue_compute_pipeline(ComputePipelineDescriptor {
        label: Some("gpu vfx clear".into()),
        layout: vec![sim_layout.clone()],
        shader: shaders.sim.clone(),
        entry_point: Some("clear_particles".into()),
        zero_initialize_workgroup_memory: true,
        ..default()
    });
    let spawn_pipeline = cache.queue_compute_pipeline(ComputePipelineDescriptor {
        label: Some("gpu vfx spawn".into()),
        layout: vec![sim_layout.clone()],
        shader: shaders.sim.clone(),
        entry_point: Some("spawn_particles".into()),
        zero_initialize_workgroup_memory: true,
        ..default()
    });
    let integrate_pipeline = cache.queue_compute_pipeline(ComputePipelineDescriptor {
        label: Some("gpu vfx integrate".into()),
        layout: vec![sim_layout.clone()],
        shader: shaders.sim.clone(),
        entry_point: Some("integrate_particles".into()),
        zero_initialize_workgroup_memory: true,
        ..default()
    });
    let cull_pipeline = cache.queue_compute_pipeline(ComputePipelineDescriptor {
        label: Some("gpu vfx cull and compact".into()),
        layout: vec![sim_layout.clone()],
        shader: shaders.sim.clone(),
        entry_point: Some("cull_and_compact".into()),
        zero_initialize_workgroup_memory: true,
        ..default()
    });
    let clamp_pad_pipeline = cache.queue_compute_pipeline(ComputePipelineDescriptor {
        label: Some("gpu vfx clamp and pad lit".into()),
        layout: vec![sim_layout.clone()],
        shader: shaders.sim.clone(),
        entry_point: Some("clamp_and_pad_lit".into()),
        zero_initialize_workgroup_memory: true,
        ..default()
    });
    let bitonic_local_pipeline = cache.queue_compute_pipeline(ComputePipelineDescriptor {
        label: Some("gpu vfx bitonic local 512".into()),
        layout: vec![sim_layout.clone()],
        shader: shaders.sim.clone(),
        entry_point: Some("bitonic_local_512".into()),
        zero_initialize_workgroup_memory: true,
        ..default()
    });
    let bitonic_global_pipeline = cache.queue_compute_pipeline(ComputePipelineDescriptor {
        label: Some("gpu vfx bitonic global".into()),
        layout: vec![sim_layout.clone()],
        shader: shaders.sim.clone(),
        entry_point: Some("bitonic_global_step".into()),
        zero_initialize_workgroup_memory: true,
        ..default()
    });
    let bitonic_merge_pipeline = cache.queue_compute_pipeline(ComputePipelineDescriptor {
        label: Some("gpu vfx bitonic local merge 512".into()),
        layout: vec![sim_layout.clone()],
        shader: shaders.sim.clone(),
        entry_point: Some("bitonic_local_merge_512".into()),
        zero_initialize_workgroup_memory: true,
        ..default()
    });

    let draw_layout = vfx_draw_bind_group_layout();
    let lit_desc = RenderPipelineDescriptor {
        label: Some("gpu vfx 6-way lit".into()),
        layout: vec![draw_layout.clone()],
        vertex: VertexState {
            shader: shaders.draw.clone(),
            entry_point: Some("vs_vfx".into()),
            buffers: vec![],
            ..default()
        },
        fragment: Some(FragmentState {
            shader: shaders.draw.clone(),
            entry_point: Some("fs_vfx_lit".into()),
            targets: vec![Some(ColorTargetState {
                format: TextureFormat::Rgba16Float,
                blend: Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: ColorWrites::ALL,
            })],
            ..default()
        }),
        primitive: PrimitiveState {
            topology: PrimitiveTopology::TriangleList,
            cull_mode: None,
            ..default()
        },
        depth_stencil: None,
        ..default()
    };
    let mut add_desc = lit_desc.clone();
    add_desc.label = Some("gpu vfx additive sparks".into());
    if let Some(fs) = add_desc.fragment.as_mut() {
        fs.entry_point = Some("fs_vfx_add".into());
    }

    let spawn_buf = device.create_buffer(&BufferDescriptor {
        label: Some("gpu vfx spawn queue"),
        size: (MAX_SPAWNS_PER_FRAME * std::mem::size_of::<GpuParticle>()) as u64,
        usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let particles_buf = device.create_buffer(&BufferDescriptor {
        label: Some("gpu vfx particle pool (32768)"),
        size: (MAX_PARTICLES as u64) * (std::mem::size_of::<GpuParticle>() as u64),
        usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let indirect_buf = device.create_buffer(&BufferDescriptor {
        label: Some("gpu vfx indirect args"),
        size: (INDIRECT_BUCKETS * 16) as u64,
        usage: BufferUsages::STORAGE | BufferUsages::INDIRECT | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let indirect_init_buf = device.create_buffer(&BufferDescriptor {
        label: Some("gpu vfx indirect init"),
        size: (INDIRECT_BUCKETS * 16) as u64,
        usage: BufferUsages::COPY_SRC | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let init_words = make_indirect_init_words();
    queue.write_buffer(&indirect_init_buf, 0, le_u32_bytes(&init_words).as_ref());

    let visible_indices_buf = device.create_buffer(&BufferDescriptor {
        label: Some("gpu vfx visible indices"),
        size: (MAX_PARTICLES as u64) * (INDIRECT_BUCKETS as u64) * 4,
        usage: BufferUsages::STORAGE,
        mapped_at_creation: false,
    });

    // 1x1 reverse-Z far (0.0) fallback depth texture for cameras without DepthPrepass.
    let fallback_depth_tex = device.create_texture(&TextureDescriptor {
        label: Some("gpu vfx fallback depth"),
        size: Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::Depth32Float,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let fallback_depth_view = fallback_depth_tex.create_view(&TextureViewDescriptor::default());

    commands.insert_resource(GpuVfxPipeline {
        sim_layout,
        draw_layout,
        clear_pipeline,
        spawn_pipeline,
        integrate_pipeline,
        cull_pipeline,
        clamp_pad_pipeline,
        bitonic_local_pipeline,
        bitonic_global_pipeline,
        bitonic_merge_pipeline,
        lit_variants: Variants::new(VfxDrawSpecializer { additive: false }, lit_desc),
        add_variants: Variants::new(VfxDrawSpecializer { additive: true }, add_desc),
        spawn_buf,
        particles_buf,
        indirect_buf,
        indirect_init_buf,
        visible_indices_buf,
        sim_uniforms: DynamicUniformBuffer::default(),
        draw_uniforms: DynamicUniformBuffer::default(),
        cached_sim_group: None,
        cached_draw_groups: std::sync::Mutex::new(HashMap::new()),
        _fallback_depth_tex: fallback_depth_tex,
        fallback_depth_view,
        ring_head: 0,
        last_sim_time: 0.0,
        clear_epoch: 0,
        pending_clear: false,
        active_ttl: 0.0,
        live_upper_bound: 0,
        global_step: None,
        bitonic_steps: Vec::new(),
        last_static_cull: None,
        stepped_this_frame: std::sync::atomic::AtomicBool::new(false),
    });
}

/// Extracts 6 normalized reverse-Z frustum planes (`a*x + b*y + c*z + d >= 0` inside).
pub fn extract_frustum_planes_reverse_z(clip_from_world: Mat4) -> [Vec4; 6] {
    let r0 = clip_from_world.row(0);
    let r1 = clip_from_world.row(1);
    let r2 = clip_from_world.row(2);
    let r3 = clip_from_world.row(3);
    let norm = |p: Vec4| -> Vec4 {
        let len = p.truncate().length();
        if len > 1e-8 {
            p / len
        } else {
            Vec4::new(0.0, 0.0, 0.0, 1.0)
        }
    };
    [
        norm(r3 + r0), // left
        norm(r3 - r0), // right
        norm(r3 + r1), // bottom
        norm(r3 - r1), // top
        norm(r3 - r2), // reverse-Z near (w - z >= 0)
        norm(r2),      // reverse-Z far (z >= 0)
    ]
}

#[allow(clippy::too_many_arguments)]
fn prepare_vfx_gpu(
    mut commands: Commands,
    mut pipeline: ResMut<GpuVfxPipeline>,
    extracted: Res<ExtractedGpuVfx>,
    gas: Option<Res<GasInput>>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    cache: Res<PipelineCache>,
    views: Query<
        (
            Entity,
            &ExtractedView,
            Option<&ExtractedCamera>,
            Option<&bevy::render::camera::TemporalJitter>,
            Option<&ViewPrepassTextures>,
        ),
        With<GasCamera>,
    >,
) -> Result<(), BevyError> {
    pipeline.sim_uniforms.clear();
    pipeline.draw_uniforms.clear();
    pipeline.bitonic_steps.clear();
    pipeline.global_step = None;
    pipeline.stepped_this_frame.store(false, Ordering::Release);

    // Prune per-view draw bind-group cache for despawned cameras.
    let active_entities: HashSet<Entity> = views.iter().map(|(e, ..)| e).collect();
    {
        let mut guard = pipeline
            .cached_draw_groups
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.retain(|e, _| active_entities.contains(e));
    }

    // Always specialize render pipelines for live views so async compilation progresses
    // even while compute pipelines are still warming up.
    let mut specialized_views = Vec::new();
    for (view_entity, view, camera, jitter, prepass) in &views {
        let key = VfxPipelineKey {
            format: view.target_format,
        };
        let lit_pipeline = pipeline.lit_variants.specialize(&cache, key)?;
        let add_pipeline = pipeline.add_variants.specialize(&cache, key)?;
        specialized_views.push((
            view_entity,
            view,
            camera,
            jitter,
            prepass,
            lit_pipeline,
            add_pipeline,
        ));
    }

    if extracted.clear_epoch != pipeline.clear_epoch {
        pipeline.pending_clear = true;
    }

    // Defer committing clear_epoch, ring_head, last_sim_time, spawn_buf, and uploaded_serial
    // until at least one view is active and every compute pipeline is compiled & ready.
    let compute_ready = cache.get_compute_pipeline(pipeline.clear_pipeline).is_some()
        && cache.get_compute_pipeline(pipeline.spawn_pipeline).is_some()
        && cache
            .get_compute_pipeline(pipeline.integrate_pipeline)
            .is_some()
        && cache.get_compute_pipeline(pipeline.cull_pipeline).is_some()
        && cache
            .get_compute_pipeline(pipeline.clamp_pad_pipeline)
            .is_some()
        && cache
            .get_compute_pipeline(pipeline.bitonic_local_pipeline)
            .is_some()
        && cache
            .get_compute_pipeline(pipeline.bitonic_global_pipeline)
            .is_some()
        && cache
            .get_compute_pipeline(pipeline.bitonic_merge_pipeline)
            .is_some();

    if specialized_views.is_empty() || !compute_ready {
        pipeline.last_static_cull = None;
        for (view_entity, _, _, _, _, lit_pipeline, add_pipeline) in specialized_views {
            commands.entity(view_entity).insert(GpuVfxViewDraw {
                lit_pipeline,
                add_pipeline,
                cull_offset: 0,
                lit_offset: 0,
                add_offset: 0,
                sort_n: 0,
                viewport: None,
                skip_cull_and_sort: false,
                active: false,
            });
        }
        return Ok(());
    }

    let do_clear = pipeline.pending_clear || extracted.clear_epoch != pipeline.clear_epoch;
    pipeline.pending_clear = false;
    pipeline.clear_epoch = extracted.clear_epoch;
    if do_clear {
        pipeline.ring_head = 0;
        pipeline.active_ttl = 0.0;
        pipeline.live_upper_bound = 0;
        pipeline.last_sim_time = extracted.sim_time;
        pipeline.last_static_cull = None;
    }

    let spawn_count = extracted.spawns.len().min(MAX_SPAWNS_PER_FRAME) as u32;
    let spawn_ring_head = pipeline.ring_head;
    if spawn_count > 0 {
        queue.write_buffer(
            &pipeline.spawn_buf,
            0,
            le_particle_words_bytes(&extracted.spawns[..spawn_count as usize]).as_ref(),
        );
        pipeline.ring_head = ring_slot(pipeline.ring_head, spawn_count);
        pipeline.live_upper_bound = pipeline
            .live_upper_bound
            .saturating_add(spawn_count)
            .min(MAX_PARTICLES);
        pipeline.active_ttl = pipeline.active_ttl.max(extracted.max_spawn_life + 0.5);
        pipeline.last_static_cull = None;
        extracted
            .uploaded_serial
            .store(extracted.max_serial, Ordering::Release);
    } else if extracted.max_serial > 0 {
        extracted
            .uploaded_serial
            .store(extracted.max_serial, Ordering::Release);
    }

    let dt = if do_clear {
        0.0
    } else {
        (extracted.sim_time - pipeline.last_sim_time).clamp(0.0, 0.1)
    };
    pipeline.last_sim_time = extracted.sim_time;
    if dt > 0.0 {
        pipeline.last_static_cull = None;
        if pipeline.active_ttl > 0.0 {
            pipeline.active_ttl = (pipeline.active_ttl - dt).max(0.0);
            if pipeline.active_ttl == 0.0 && spawn_count == 0 {
                pipeline.live_upper_bound = 0;
            }
        }
    }
    let active = do_clear || spawn_count > 0 || pipeline.active_ttl > 0.0;
    let has_live_particles = pipeline.live_upper_bound > 0 && !(do_clear && spawn_count == 0);
    let sort_n = if active && has_live_particles {
        pipeline
            .live_upper_bound
            .next_power_of_two()
            .clamp(512, MAX_PARTICLES)
    } else {
        0
    };

    let gas_params = gas.as_ref().map(|g| &g.params);
    let sun_vec = gas_params.map_or(Vec4::new(-0.55, 0.6, -0.55, 1.5), |p| p.sun);
    let sun_dir = sun_vec.truncate().normalize_or(Vec3::Y);
    let key_rgb = gas_params.map_or(Vec4::new(1.0, 0.89, 0.74, 1.0), |p| p.key_rgb);
    let sky_raw = gas_params.map_or(Vec4::new(0.28, 0.38, 0.50, 1.0), |p| p.sky);
    let sky_up = (sky_raw.truncate() * 0.85).extend(1.0);
    let sky_down = (sky_raw.truncate() * Vec3::new(0.48, 0.32, 0.18)).extend(1.0);
    let section = gas_params.map_or(Vec4::ZERO, |p| p.section);

    // 1. Shared global simulation uniform (executed strictly once per frame via stepped_this_frame).
    let global_sim_offset = pipeline.sim_uniforms.push(&VfxSimUniform {
        clip_from_world: Mat4::IDENTITY,
        frustum_planes: [Vec4::ZERO; 6],
        camera_pos_ortho: Vec4::ZERO,
        camera_fwd_time: Vec4::new(0.0, 0.0, -1.0, extracted.sim_time),
        section,
        time_params: Vec4::new(dt, extracted.sim_time, 1.0, extracted.gravity),
        counts: UVec4::new(
            spawn_count,
            spawn_ring_head,
            MAX_PARTICLES,
            u32::from(do_clear),
        ),
    });
    pipeline.global_step = Some(GlobalVfxStep {
        sim_offset: global_sim_offset,
        spawn_count,
        do_clear,
        dt,
        active,
    });

    // 2. Shared outer bitonic sort uniform offsets (k >= 1024 up to sort_n).
    if sort_n > 512 {
        let mut k = 1024u32;
        while k <= sort_n {
            let mut j = k >> 1;
            while j >= 512 {
                let off = pipeline.sim_uniforms.push(&VfxSimUniform {
                    clip_from_world: Mat4::IDENTITY,
                    frustum_planes: [Vec4::ZERO; 6],
                    camera_pos_ortho: Vec4::ZERO,
                    camera_fwd_time: Vec4::ZERO,
                    section: Vec4::ZERO,
                    time_params: Vec4::ZERO,
                    counts: UVec4::new(k, j, MAX_PARTICLES, sort_n),
                });
                pipeline.bitonic_steps.push(BitonicStepDispatch::Global(off));
                j >>= 1;
            }
            let merge_off = pipeline.sim_uniforms.push(&VfxSimUniform {
                clip_from_world: Mat4::IDENTITY,
                frustum_planes: [Vec4::ZERO; 6],
                camera_pos_ortho: Vec4::ZERO,
                camera_fwd_time: Vec4::ZERO,
                section: Vec4::ZERO,
                time_params: Vec4::ZERO,
                counts: UVec4::new(k, 0, MAX_PARTICLES, sort_n),
            });
            pipeline
                .bitonic_steps
                .push(BitonicStepDispatch::LocalMerge(merge_off));
            if k == MAX_PARTICLES {
                break;
            }
            k <<= 1;
        }
    }

    let single_view = specialized_views.len() == 1;
    if !single_view || !active || sort_n == 0 {
        pipeline.last_static_cull = None;
    }

    // 3. Per-view cull/compact + draw uniforms.
    for (view_entity, view, camera, jitter, prepass, lit_pipeline, add_pipeline) in specialized_views
    {
        let sampled = crate::gas::temporal::sampled_projection(view, jitter);
        let world_from_clip = view.world_from_view.to_matrix() * sampled.inverse();
        let clip_from_world = if jitter.is_some() {
            world_from_clip.inverse()
        } else {
            view.clip_from_world
                .unwrap_or_else(|| world_from_clip.inverse())
        };
        let is_ortho = if view.clip_from_view.w_axis.w.abs() > 0.5 {
            1.0
        } else {
            0.0
        };
        let viewport_w = view.viewport.z.max(1);
        let viewport_h = view.viewport.w.max(1);
        let viewport_rect = Vec4::new(
            view.viewport.x as f32,
            view.viewport.y as f32,
            viewport_w as f32,
            viewport_h as f32,
        );
        let pass_viewport = camera.and_then(|c| c.viewport.as_ref()).and_then(|vp| {
            (vp.physical_size.x > 0 && vp.physical_size.y > 0).then_some([
                vp.physical_position.x as f32,
                vp.physical_position.y as f32,
                vp.physical_size.x as f32,
                vp.physical_size.y as f32,
                vp.depth.start,
                vp.depth.end,
            ])
        });
        let proj_px_scale = 0.5 * (viewport_h as f32) * view.clip_from_view.y_axis.y.abs();
        let cam_pos = view.world_from_view.translation();
        let cam_fwd = Vec3::from(view.world_from_view.forward());
        let has_depth = u32::from(prepass.and_then(|p| p.depth_view()).is_some());

        let cull_key: StaticCullKey = (
            view_entity,
            clip_from_world.to_cols_array().map(f32::to_bits),
            section.to_array().map(f32::to_bits),
            view.viewport.to_array(),
            sort_n,
        );
        let skip_cull_and_sort = if single_view && active && sort_n > 0 {
            let hit = pipeline.last_static_cull == Some(cull_key);
            pipeline.last_static_cull = Some(cull_key);
            hit
        } else {
            false
        };

        let cull_offset = pipeline.sim_uniforms.push(&VfxSimUniform {
            clip_from_world,
            frustum_planes: extract_frustum_planes_reverse_z(clip_from_world),
            camera_pos_ortho: cam_pos.extend(is_ortho),
            camera_fwd_time: cam_fwd.extend(extracted.sim_time),
            section,
            time_params: Vec4::new(0.0, extracted.sim_time, proj_px_scale, extracted.gravity),
            counts: UVec4::new(0, 0, MAX_PARTICLES, sort_n),
        });

        let base_draw = VfxDrawUniform {
            world_from_clip,
            clip_from_world,
            camera_pos_ortho: cam_pos.extend(is_ortho),
            camera_fwd_time: cam_fwd.extend(extracted.sim_time),
            sun_dir_intensity: sun_dir.extend(sun_vec.w),
            key_rgb,
            sky_up,
            sky_down,
            section,
            viewport_rect,
            viewport_bucket: UVec4::new(viewport_w, viewport_h, 0, has_depth),
        };
        let lit_offset = pipeline.draw_uniforms.push(&base_draw);
        let mut add_draw = base_draw;
        add_draw.viewport_bucket.z = MAX_PARTICLES;
        let add_offset = pipeline.draw_uniforms.push(&add_draw);

        commands.entity(view_entity).insert(GpuVfxViewDraw {
            lit_pipeline,
            add_pipeline,
            cull_offset,
            lit_offset,
            add_offset,
            sort_n,
            viewport: pass_viewport,
            skip_cull_and_sort,
            active,
        });
    }

    pipeline.sim_uniforms.write_buffer(&device, &queue);
    pipeline.draw_uniforms.write_buffer(&device, &queue);

    if let (Some(sim_buf), Some(sim_binding)) = (
        pipeline.sim_uniforms.buffer(),
        pipeline.sim_uniforms.binding(),
    ) {
        let key = [
            sim_buf.id(),
            pipeline.spawn_buf.id(),
            pipeline.particles_buf.id(),
            pipeline.indirect_buf.id(),
            pipeline.visible_indices_buf.id(),
        ];
        if pipeline
            .cached_sim_group
            .as_ref()
            .is_none_or(|(old, _)| *old != key)
        {
            let bg = device.create_bind_group(
                "gpu vfx sim",
                &cache.get_bind_group_layout(&pipeline.sim_layout),
                &BindGroupEntries::sequential((
                    sim_binding,
                    pipeline.spawn_buf.as_entire_binding(),
                    pipeline.particles_buf.as_entire_binding(),
                    pipeline.indirect_buf.as_entire_binding(),
                    pipeline.visible_indices_buf.as_entire_binding(),
                )),
            );
            pipeline.cached_sim_group = Some((key, bg));
        }
    }

    Ok(())
}

fn draw_vfx_gpu(
    view: ViewQuery<
        (
            Entity,
            &ViewTarget,
            Option<&ViewPrepassTextures>,
            &GpuVfxViewDraw,
        ),
        With<GasCamera>,
    >,
    pipeline: Res<GpuVfxPipeline>,
    cache: Res<PipelineCache>,
    mut ctx: RenderContext,
) {
    let (view_entity, target, prepass, draw_info) = view.into_inner();
    if !draw_info.active {
        return;
    }
    let (
        Some(clear_pipe),
        Some(spawn_pipe),
        Some(integrate_pipe),
        Some(cull_pipe),
        Some(clamp_pad_pipe),
        Some(bitonic_local_pipe),
        Some(bitonic_global_pipe),
        Some(bitonic_merge_pipe),
        Some((_, sim_group)),
    ) = (
        cache.get_compute_pipeline(pipeline.clear_pipeline),
        cache.get_compute_pipeline(pipeline.spawn_pipeline),
        cache.get_compute_pipeline(pipeline.integrate_pipeline),
        cache.get_compute_pipeline(pipeline.cull_pipeline),
        cache.get_compute_pipeline(pipeline.clamp_pad_pipeline),
        cache.get_compute_pipeline(pipeline.bitonic_local_pipeline),
        cache.get_compute_pipeline(pipeline.bitonic_global_pipeline),
        cache.get_compute_pipeline(pipeline.bitonic_merge_pipeline),
        pipeline.cached_sim_group.as_ref(),
    )
    else {
        return;
    };

    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let sim_span = diagnostics.time_span(ctx.command_encoder(), "gpu-vfx-sim");

    // 1. Global simulation step (clear + spawn + physics integration): strictly ONCE per frame
    // regardless of camera count or Core3d execution order, and BEFORE checking render pipelines
    // so committed clears/spawns are never silently lost during render shader warmup.
    if let Some(step) = pipeline.global_step {
        if step.active && !pipeline.stepped_this_frame.swap(true, Ordering::AcqRel) {
            if step.do_clear {
                let mut pass = ctx
                    .command_encoder()
                    .begin_compute_pass(&ComputePassDescriptor {
                        label: Some("gpu vfx clear"),
                        timestamp_writes: None,
                    });
                pass.set_pipeline(clear_pipe);
                pass.set_bind_group(0, sim_group, &[step.sim_offset]);
                pass.dispatch_workgroups(MAX_PARTICLES / 64, 1, 1);
            }
            if step.spawn_count > 0 {
                let mut pass = ctx
                    .command_encoder()
                    .begin_compute_pass(&ComputePassDescriptor {
                        label: Some("gpu vfx spawn"),
                        timestamp_writes: None,
                    });
                pass.set_pipeline(spawn_pipe);
                pass.set_bind_group(0, sim_group, &[step.sim_offset]);
                pass.dispatch_workgroups(step.spawn_count.div_ceil(64), 1, 1);
            }
            if step.dt > 0.0 && !(step.do_clear && step.spawn_count == 0) {
                let mut pass = ctx
                    .command_encoder()
                    .begin_compute_pass(&ComputePassDescriptor {
                        label: Some("gpu vfx integrate"),
                        timestamp_writes: None,
                    });
                pass.set_pipeline(integrate_pipe);
                pass.set_bind_group(0, sim_group, &[step.sim_offset]);
                pass.dispatch_workgroups(MAX_PARTICLES / 64, 1, 1);
            }
        }
    }

    if draw_info.sort_n == 0 {
        sim_span.end(ctx.command_encoder());
        return;
    }

    // 2. Per-view frustum cull, indirect compaction, and deterministic back-to-front
    // bitonic sort for AlphaLit (skipped cleanly when paused & camera static in single-view).
    if !draw_info.skip_cull_and_sort {
        let sort_n = draw_info.sort_n;
        ctx.command_encoder().copy_buffer_to_buffer(
            &pipeline.indirect_init_buf,
            0,
            &pipeline.indirect_buf,
            0,
            (INDIRECT_BUCKETS * 16) as u64,
        );
        {
            let mut pass = ctx
                .command_encoder()
                .begin_compute_pass(&ComputePassDescriptor {
                    label: Some("gpu vfx cull and compact"),
                    timestamp_writes: None,
                });
            pass.set_pipeline(cull_pipe);
            pass.set_bind_group(0, sim_group, &[draw_info.cull_offset]);
            pass.dispatch_workgroups(MAX_PARTICLES / 64, 1, 1);
        }
        {
            let mut pass = ctx
                .command_encoder()
                .begin_compute_pass(&ComputePassDescriptor {
                    label: Some("gpu vfx clamp and pad lit"),
                    timestamp_writes: None,
                });
            pass.set_pipeline(clamp_pad_pipe);
            pass.set_bind_group(0, sim_group, &[draw_info.cull_offset]);
            pass.dispatch_workgroups(sort_n / 64, 1, 1);
        }
        {
            let mut pass = ctx
                .command_encoder()
                .begin_compute_pass(&ComputePassDescriptor {
                    label: Some("gpu vfx bitonic local 512"),
                    timestamp_writes: None,
                });
            pass.set_pipeline(bitonic_local_pipe);
            pass.set_bind_group(0, sim_group, &[draw_info.cull_offset]);
            pass.dispatch_workgroups(sort_n / 512, 1, 1);
        }
        for &step in &pipeline.bitonic_steps {
            match step {
                BitonicStepDispatch::Global(off) => {
                    let mut pass =
                        ctx.command_encoder()
                            .begin_compute_pass(&ComputePassDescriptor {
                                label: Some("gpu vfx bitonic global"),
                                timestamp_writes: None,
                            });
                    pass.set_pipeline(bitonic_global_pipe);
                    pass.set_bind_group(0, sim_group, &[off]);
                    pass.dispatch_workgroups((sort_n / 2) / 64, 1, 1);
                }
                BitonicStepDispatch::LocalMerge(off) => {
                    let mut pass =
                        ctx.command_encoder()
                            .begin_compute_pass(&ComputePassDescriptor {
                                label: Some("gpu vfx bitonic local merge"),
                                timestamp_writes: None,
                            });
                    pass.set_pipeline(bitonic_merge_pipe);
                    pass.set_bind_group(0, sim_group, &[off]);
                    pass.dispatch_workgroups(sort_n / 512, 1, 1);
                }
            }
        }
    }
    sim_span.end(ctx.command_encoder());

    let (Some(lit_pipe), Some(add_pipe), Some(draw_buf), Some(draw_binding)) = (
        cache.get_render_pipeline(draw_info.lit_pipeline),
        cache.get_render_pipeline(draw_info.add_pipeline),
        pipeline.draw_uniforms.buffer(),
        pipeline.draw_uniforms.binding(),
    ) else {
        return;
    };

    let depth_view = prepass
        .and_then(|p| p.depth_view())
        .unwrap_or(&pipeline.fallback_depth_view);

    let buf_key = [
        draw_buf.id(),
        pipeline.particles_buf.id(),
        pipeline.visible_indices_buf.id(),
    ];
    let depth_id = depth_view.id();
    let draw_group = {
        let mut guard = pipeline
            .cached_draw_groups
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some((_, _, hit)) = guard
            .get(&view_entity)
            .filter(|(bk, did, _)| *bk == buf_key && *did == depth_id)
        {
            hit.clone()
        } else {
            let bg = ctx.render_device().create_bind_group(
                "gpu vfx draw",
                &cache.get_bind_group_layout(&pipeline.draw_layout),
                &BindGroupEntries::with_indices((
                    (0, draw_binding),
                    (1, pipeline.particles_buf.as_entire_binding()),
                    (2, pipeline.visible_indices_buf.as_entire_binding()),
                    (3, depth_view),
                )),
            );
            guard.insert(view_entity, (buf_key, depth_id, bg.clone()));
            bg
        }
    };

    let draw_span = diagnostics.time_span(ctx.command_encoder(), "gpu-vfx-draw");
    {
        let mut pass = ctx
            .command_encoder()
            .begin_render_pass(&RenderPassDescriptor {
                label: Some("gpu vfx 6-way lit and sparks"),
                color_attachments: &[Some(target.get_unsampled_color_attachment())],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        if let Some(vp) = draw_info.viewport {
            pass.set_viewport(vp[0], vp[1], vp[2], vp[3], vp[4], vp[5]);
        }
        // Pass A: 6-way directional lit smoke / fireballs / ground dust / debris trails.
        pass.set_pipeline(lit_pipe);
        pass.set_bind_group(0, &draw_group, &[draw_info.lit_offset]);
        pass.draw_indirect(&pipeline.indirect_buf, 0);

        // Pass B: velocity-stretched additive hot sparks & flashes on top.
        pass.set_pipeline(add_pipe);
        pass.set_bind_group(0, &draw_group, &[draw_info.add_offset]);
        pass.draw_indirect(&pipeline.indirect_buf, 16);
    }
    draw_span.end(ctx.command_encoder());
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::shader::{ShaderCache, ValidateShader};

    #[test]
    fn particle_struct_alignment_size_and_vram_budget() {
        assert_eq!(MAX_PARTICLES, 32_768);
        assert!(MAX_PARTICLES.is_power_of_two());
        assert_eq!(std::mem::size_of::<GpuParticle>(), 64);
        assert_eq!(std::mem::size_of::<[u32; 16]>(), 64);
        assert_eq!(ShaderParticle::min_size().get(), 64);
        assert_eq!(ShaderIndirectArgs::min_size().get(), 16);
        assert_eq!(VfxSimUniform::min_size().get() % 16, 0);
        assert_eq!(VfxDrawUniform::min_size().get() % 16, 0);
        assert!(
            vfx_pool_vram_bytes() <= (25 * 1024 * 1024) / 10,
            "GPU VFX pool VRAM {} bytes exceeded 2.5 MiB budget",
            vfx_pool_vram_bytes()
        );
    }

    #[test]
    fn ring_wrap_and_overflow_safety_cover_32768_slots_without_oob() {
        assert_eq!(ring_slot(0, 0), 0);
        assert_eq!(ring_slot(MAX_PARTICLES - 1, 1), 0);
        assert_eq!(ring_slot(MAX_PARTICLES - 10, 25), 15);
        assert_eq!(ring_slot(u32::MAX, 1), 0);
        for offset in 0..40_000u32 {
            let slot = ring_slot(30_000, offset);
            assert!(slot < MAX_PARTICLES);
        }

        // Queue overflow drops oldest pending items cleanly without unbounded growth.
        let mut q = GpuVfxQueue::default();
        for i in 0..(MAX_PENDING_SPAWNS + 500) {
            q.push(GpuParticle::new(
                Vec3::new(i as f32, 10.0, 0.0),
                Vec3::Y,
                1.0,
                1.0,
                2.0,
                0.0,
                0.5,
                [1.0, 0.5, 0.2, 0.8],
                ParticleArchetype::DenseSmoke,
                ParticleBlend::AlphaLit,
                1.0,
                0.0,
                i as u32,
            ));
        }
        assert_eq!(q.pending_len(), MAX_PENDING_SPAWNS);

        // Extraction is capped at MAX_SPAWNS_PER_FRAME and pipelined ack drains cleanly.
        let e1 = ExtractedGpuVfx::extract_resource(&q);
        assert_eq!(e1.spawns.len(), MAX_SPAWNS_PER_FRAME);
        e1.uploaded_serial.store(e1.max_serial, Ordering::Release);
        q.begin_frame(1.0, 38.0, 0);
        assert_eq!(q.pending_len(), MAX_PENDING_SPAWNS - MAX_SPAWNS_PER_FRAME);

        // Scene generation change clears pending queue and bumps clear_epoch.
        let prev_epoch = q.clear_epoch();
        q.begin_frame(0.0, 38.0, 1);
        assert_eq!(q.pending_len(), 0);
        assert_ne!(q.clear_epoch(), prev_epoch);
    }

    #[test]
    fn indirect_draw_args_layout_matches_quad_buckets() {
        let init = make_indirect_init_words();
        assert_eq!(init.len(), INDIRECT_BUCKETS * 4);
        // Bucket 0: alpha-blended 6-way lit quads (6 verts, 0 instances initially, first_instance = 0).
        assert_eq!(&init[0..4], &[6, 0, 0, 0]);
        // Bucket 1: additive hot sparks/embers (6 verts, 0 instances initially, first_instance = 0).
        assert_eq!(&init[4..8], &[6, 0, 0, 0]);
    }

    #[test]
    fn vfx_bind_group_layouts_respect_stage_slot_budgets() {
        for (name, layout, want_tex, want_ssbo) in [
            ("vfx_sim", vfx_sim_bind_group_layout(), 0usize, 4usize),
            ("vfx_draw", vfx_draw_bind_group_layout(), 1usize, 2usize),
        ] {
            let tex = layout
                .entries
                .iter()
                .filter(|e| matches!(e.ty, BindingType::Texture { .. }))
                .count();
            let ssbo = layout
                .entries
                .iter()
                .filter(|e| {
                    matches!(
                        e.ty,
                        BindingType::Buffer {
                            ty: BufferBindingType::Storage { .. },
                            ..
                        }
                    )
                })
                .count();
            assert_eq!(tex, want_tex, "{name} sampled textures");
            assert_eq!(ssbo, want_ssbo, "{name} storage buffers");
            assert!(tex <= 16, "{name} exceeded 16 sampled textures");
            assert!(ssbo <= 8, "{name} exceeded 8 storage buffers");
        }
    }

    #[test]
    fn vfx_wgsl_shaders_are_self_contained_and_validate_in_naga() {
        let sources = [
            ("vfx_sim.wgsl", include_str!("vfx_sim.wgsl")),
            ("vfx_draw.wgsl", include_str!("vfx_draw.wgsl")),
        ];
        let mut cache = ShaderCache::<(), ()>::new(
            (),
            WgpuFeatures::empty(),
            DownlevelFlags::all(),
            |_, _, _| Ok(()),
        );
        for (i, (name, src)) in sources.iter().enumerate() {
            assert!(src.contains(&format!(
                "const ARCH_WRECK_JET: u32 = {}u;",
                ParticleArchetype::WreckJet as u8
            )));
            for banned in ["#import", "#ifdef", "#ifndef", "#{", "i64", "%", "normalize("] {
                assert!(
                    !src.contains(banned),
                    "{name} contains banned construct: {banned}"
                );
            }
            let id = AssetId::<Shader>::Uuid {
                uuid: bevy::asset::uuid::Uuid::from_u128(0x7420_0000_u128 + i as u128),
            };
            let mut shader = Shader::from_wgsl(*src, *name);
            shader.validate_shader = ValidateShader::Enabled;
            cache.set_shader(id, shader);
            cache
                .get(i, id, &[])
                .unwrap_or_else(|err| panic!("{name} failed naga validation: {err:?}"));
        }
    }

    #[test]
    fn vfx_quad_corners_cover_unit_square_cleanly_with_zero_overlap() {
        let corners: [[f32; 2]; 6] = std::array::from_fn(|i| vfx_quad_corner(i as u32));
        // v0,v3 = BL; v1 = BR; v2,v4 = TR; v5 = TL
        assert_eq!(corners[0], [-1.0, -1.0]);
        assert_eq!(corners[1], [1.0, -1.0]);
        assert_eq!(corners[2], [1.0, 1.0]);
        assert_eq!(corners[3], [-1.0, -1.0]);
        assert_eq!(corners[4], [1.0, 1.0]);
        assert_eq!(corners[5], [-1.0, 1.0]);

        let tri_signed_area2 = |a: [f32; 2], b: [f32; 2], c: [f32; 2]| -> f32 {
            (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
        };
        let a0 = tri_signed_area2(corners[0], corners[1], corners[2]);
        let a1 = tri_signed_area2(corners[3], corners[4], corners[5]);
        assert_eq!(a0, 4.0, "tri 0 must have area 2.0 (2*area = 4.0)");
        assert_eq!(a1, 4.0, "tri 1 must have area 2.0 (2*area = 4.0)");

        // Every non-diagonal interior point in (-1, 1)^2 must be covered by EXACTLY 1 triangle.
        let in_tri = |p: [f32; 2], a: [f32; 2], b: [f32; 2], c: [f32; 2]| -> bool {
            let e0 = tri_signed_area2(a, b, p);
            let e1 = tri_signed_area2(b, c, p);
            let e2 = tri_signed_area2(c, a, p);
            e0 >= -1e-6 && e1 >= -1e-6 && e2 >= -1e-6
        };
        for iy in 0..32 {
            let y = -1.0 + (iy as f32 + 0.5) * (2.0 / 32.0);
            for ix in 0..32 {
                let x = -1.0 + (ix as f32 + 0.5) * (2.0 / 32.0);
                if (x - y).abs() < 1e-4 {
                    continue;
                }
                let hits = usize::from(in_tri([x, y], corners[0], corners[1], corners[2]))
                    + usize::from(in_tri([x, y], corners[3], corners[4], corners[5]));
                assert_eq!(
                    hits, 1,
                    "quad point ({x}, {y}) covered {hits} times (expected exactly 1)"
                );
            }
        }

        // Guard against reintroducing the broken `vertex_index == 1u || vertex_index == 3u` shader bug.
        let draw_src = include_str!("vfx_draw.wgsl");
        assert!(
            draw_src.contains("if vertex_index == 1u {"),
            "vfx_draw.wgsl must use clean 2-triangle quad topology"
        );
        assert!(
            !draw_src.contains("vertex_index == 1u || vertex_index == 3u"),
            "vfx_draw.wgsl must not reintroduce broken v3=BR topology"
        );
    }

    #[test]
    fn bitonic_depth_sort_is_deterministic_and_permutation_invariant() {
        let run_bitonic = |buf: &mut [u32], sort_n: usize| {
            assert!(sort_n.is_power_of_two() && sort_n >= 512 && buf.len() == sort_n);
            // Stage 1: bitonic_local_512 per 512-element tile.
            for wg in 0..(sort_n / 512) {
                let base = wg * 512;
                for k_shift in 1u32..=9u32 {
                    let k = 1usize << k_shift;
                    for j_shift in (0..k_shift).rev() {
                        let j = 1usize << j_shift;
                        let low_mask = j - 1;
                        for tid in 0..256usize {
                            let idx_a = ((tid & !low_mask) << 1) | (tid & low_mask);
                            let idx_b = idx_a | j;
                            let ascending = ((base + idx_a) & k) == 0;
                            let va = buf[base + idx_a];
                            let vb = buf[base + idx_b];
                            if (va > vb) == ascending {
                                buf[base + idx_a] = vb;
                                buf[base + idx_b] = va;
                            }
                        }
                    }
                }
            }
            // Stage 2: outer k >= 1024 stages.
            let mut k = 1024usize;
            while k <= sort_n {
                let mut j = k >> 1;
                while j >= 512 {
                    let low_mask = j - 1;
                    for pair_id in 0..(sort_n >> 1) {
                        let idx_a = ((pair_id & !low_mask) << 1) | (pair_id & low_mask);
                        let idx_b = idx_a | j;
                        let ascending = (idx_a & k) == 0;
                        let va = buf[idx_a];
                        let vb = buf[idx_b];
                        if (va > vb) == ascending {
                            buf[idx_a] = vb;
                            buf[idx_b] = va;
                        }
                    }
                    j >>= 1;
                }
                for wg in 0..(sort_n / 512) {
                    let base = wg * 512;
                    let ascending = (base & k) == 0;
                    for j_shift in (0..=8u32).rev() {
                        let j = 1usize << j_shift;
                        let low_mask = j - 1;
                        for tid in 0..256usize {
                            let idx_a = ((tid & !low_mask) << 1) | (tid & low_mask);
                            let idx_b = idx_a | j;
                            let va = buf[base + idx_a];
                            let vb = buf[base + idx_b];
                            if (va > vb) == ascending {
                                buf[base + idx_a] = vb;
                                buf[base + idx_b] = va;
                            }
                        }
                    }
                }
                k <<= 1;
            }
        };

        for count in [0usize, 1, 17, 512, 513, 1024, 2500, 4096] {
            let sort_n = count.max(1).next_power_of_two().clamp(512, MAX_PARTICLES as usize);
            let mut keys_a = vec![u32::MAX; sort_n];
            let mut keys_b = vec![u32::MAX; sort_n];
            for i in 0..count {
                // Deliberately include identical depth bins across distinct particle indices.
                let depth_u17 = ((i * 2654435761) >> 18) as u32 & 131_071;
                let key = (depth_u17 << 15) | (i as u32 & RING_MASK);
                keys_a[i] = key;
                keys_b[count - 1 - i] = key;
            }
            run_bitonic(&mut keys_a, sort_n);
            run_bitonic(&mut keys_b, sort_n);

            assert_eq!(
                keys_a, keys_b,
                "racy input permutations must sort to bit-for-bit identical order for count={count}"
            );
            assert!(keys_a[..count].windows(2).all(|w| w[0] < w[1]));
            assert!(keys_a[count..].iter().all(|&v| v == u32::MAX));
        }
    }

    #[test]
    fn explosion_burst_restores_white_flash_and_advances_aged_particles() {
        let mut q0 = GpuVfxQueue::default();
        q0.begin_frame(0.0, 38.0, 1);
        q0.push_explosion_burst(Vec3::new(100.0, 20.0, 100.0), 1.0, 16.0, 42, 0.0);
        // 1 white flash + 6 fireballs + 8 smoke + 10 sparks = 25 particles at age 0.
        assert_eq!(q0.pending_len(), 25);
        let has_white_flash = q0.pending.iter().any(|(_, p)| {
            let blend = (p.color_meta[2] >> 8) & 255;
            let arch = p.color_meta[2] & 255;
            blend == ParticleBlend::Additive as u32
                && arch == ParticleArchetype::Fireball as u32
                && p.vel_life[3] <= 0.15
        });
        assert!(has_white_flash, "push_explosion_burst must include initial white flash");

        // At age = 0.20s, the 0.11s white flash has expired and remaining puffs have risen.
        let mut q_aged = GpuVfxQueue::default();
        q_aged.begin_frame(0.20, 38.0, 1);
        q_aged.push_explosion_burst(Vec3::new(100.0, 20.0, 100.0), 1.0, 16.0, 42, 0.20);
        assert_eq!(q_aged.pending_len(), 24, "expired initial flash must be dropped on restore");
        assert!(q_aged.pending.iter().all(|(_, p)| (p.pos_age[3] - 0.20).abs() < 1e-5));
        // Compare first fireball height: aged fireball must be strictly higher than birth position.
        let y0 = q0.pending[1].1.pos_age[1];
        let y_aged = q_aged.pending[0].1.pos_age[1];
        assert!(
            y_aged > y0 + 0.5,
            "aged restored fireball must advance along trajectory ({y_aged} vs {y0})"
        );
    }
}
