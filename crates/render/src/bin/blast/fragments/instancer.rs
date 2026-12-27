//! Persistent CPU->GPU slot table & 200 Hz smooth-motion tracker for bulk `chunk.is_none()` fragments.
use super::{Mat3, Quat, Scene};
use bevy::platform::collections::HashMap;
use render::fragment_gpu::{FragmentGpuInput, GpuActiveMotion, GpuFragmentSlot};
use sim_core::{burst::Fragment, damage::V3};

// The last two tones are valid botanical colours. Keep paint separate
// even when an authored finish happens to use 0xfe as its first byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ColourSource {
    Base,
    Foliage(u8),
    Paint([u8; 2]),
}

fn colour_source(material: u16, paint: Option<[u8; 3]>, tone: u8) -> ColourSource {
    match (material, paint) {
        (13 | 14 | 16, _) => ColourSource::Base,
        (_, Some([_, finish, part])) => ColourSource::Paint([finish, part]),
        (4, None) => ColourSource::Foliage(tone),
        _ => ColourSource::Base,
    }
}

#[test]
fn active_foliage_keeps_all_tones_distinct_from_painted_and_hot_fragments() {
    use render::world_props::pack::FOLIAGE_TONE_TINTS;
    let base = super::material_colour(4);
    let mut keys = Vec::new();
    for (tone, tint) in FOLIAGE_TONE_TINTS.into_iter().enumerate() {
        let tone = tone as u8;
        let key = colour_source(4, None, tone);
        assert!(keys.iter().all(|previous| key != *previous));
        keys.push(key);
        assert_ne!(key, colour_source(4, Some([0, 0xfe, tone]), tone));
        let leaf = super::tinted_foliage_colour(tone);
        assert_eq!(leaf[3], base[3]);
        for channel in 0..3 {
            assert_eq!(leaf[channel], base[channel] * tint[channel]);
        }
    }
    assert_eq!(colour_source(13, Some([2, 1, 0]), 3), ColourSource::Base);
    assert_eq!(colour_source(4, Some([0, 4, 2]), 5), ColourSource::Paint([4, 2]));
}

#[derive(Clone, Copy)]
struct SlotCpuMeta {
    alive: bool,
    seen_mark: u32,
    resting: bool,
    landing: bool,
    position: V3,
    basis: [V3; 3],
    rot: Quat,
    shape: u64,
    side: u8,
    mm: u16,
    material: u16,
    paint: Option<[u8; 3]>,
    foliage_tone: u8,
    mesh_id: u32,
    local_radius: f32,
    colour_id: u16,
    active_idx: u32,
    live_idx: u32,
}

#[derive(Default)]
pub struct Instancer {
    id_to_slot: HashMap<u64, u32>,
    free_slots: Vec<u32>,
    slot_meta: Vec<SlotCpuMeta>,
    live_slots: Vec<(u64, u32)>,
    next_live_slots: Vec<(u64, u32)>,
    new_birth_indices: Vec<usize>,
    active_motion: Vec<GpuActiveMotion>,
    chunk_indices: Vec<usize>,
    colour_cache: HashMap<(u8, u16, ColourSource), u16>,
    generation: Option<u64>,
    last_mode: u8,
    last_look_id: Option<u8>,
    seen_counter: u32,
    last_synced: Option<(u32, u64, u8, u8, bool, u64, usize)>,
    #[cfg(test)]
    pub(super) last_hashmap_probes: usize,
}

#[inline]
fn basis_quat(f: &Fragment) -> Quat {
    let cols = f.basis.map(|v| super::pos([v.x, v.y, v.z]));
    Quat::from_mat3(&Mat3::from_cols(cols[0], cols[1], cols[2])).normalize()
}

#[inline]
fn pos_f64(v: V3) -> [f64; 3] {
    [v.x.to_f64_lossy(), v.y.to_f64_lossy(), v.z.to_f64_lossy()]
}

#[inline]
fn align_quat_hemisphere(prev: Quat, curr: Quat) -> [f32; 4] {
    let aligned = if prev.dot(curr) < 0.0 { -prev } else { prev };
    aligned.to_array()
}

fn safe_birth_prev_pos(
    scene: &Scene,
    curr_f64: [f64; 3],
    vel_f64: [f64; 3],
    world_radius: f32,
) -> [f64; 3] {
    let bottom_margin = f64::from((world_radius * 0.5).min(0.48));
    let mut safe_prev = curr_f64;
    for step in 1..=4 {
        let t = step as f64 * 0.25;
        let cand = [
            curr_f64[0] - vel_f64[0] * t,
            curr_f64[1] - vel_f64[1] * t,
            curr_f64[2] - vel_f64[2] * t,
        ];
        if cand[1] < 0.0 {
            break;
        }
        let ix = cand[0].floor() as i32;
        let iy = cand[1].floor() as i32;
        let iy_bot = (cand[1] - bottom_margin).floor() as i32;
        let iz = cand[2].floor() as i32;
        if iy < 0 || iy_bot < 0 {
            break;
        }
        if ix >= 0 && iz >= 0 {
            let ux = ix as u32;
            let uz = iz as u32;
            if scene.sim.world.solid(ux, iy as u32, uz)
                || scene.sim.world.solid(ux, iy_bot as u32, uz)
            {
                break;
            }
        }
        safe_prev = cand;
    }
    safe_prev
}

impl Instancer {
    #[inline]
    pub fn live_count(&self) -> usize {
        self.live_slots.len()
    }

    #[inline]
    pub fn chunk_indices(&self) -> &[usize] {
        &self.chunk_indices
    }

    fn resolve_colour(
        colour_cache: &mut HashMap<(u8, u16, ColourSource), u16>,
        gpu: &mut FragmentGpuInput,
        scene: &Scene,
        f: &Fragment,
        foliage_tone: u8,
        mode: u8,
        look_id: u8,
    ) -> u16 {
        if mode > 0 {
            let c = super::super::laboratory::fragment_metric_colour(f, &scene.sim, mode);
            return gpu.palette.intern(c);
        }
        let source = colour_source(f.material, f.paint, foliage_tone);
        let cache_key = (look_id, f.material, source);
        if let Some(&id) = colour_cache.get(&cache_key) {
            return id;
        }
        let mut c = super::piece_colour_with_tone(f, foliage_tone);
        // Opaque shader reads RGB for the legacy path. Only an unpainted
        // natural surface may sample a terrain scan. Metric colours bypass this.
        if f.paint.is_none() && matches!(f.material, 1 | 6 | 7 | 8) {
            c[3] = 0.;
        }
        let id = gpu.palette.intern(c);
        colour_cache.insert(cache_key, id);
        id
    }

    /// Synchronize `chunk.is_none()` fragments into `FragmentGpuInput` and return the
    /// indices of `chunk.is_some()` detached unit sections.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn sync<'a>(
        &'a mut self,
        scene: &Scene,
        mode: u8,
        alpha: f32,
        gpu: &mut FragmentGpuInput,
    ) -> &'a [usize] {
        self.sync_with_change(scene, false, mode, alpha, gpu)
    }

    pub fn sync_with_change<'a>(
        &'a mut self,
        scene: &Scene,
        paused_scene_changed: bool,
        mode: u8,
        alpha: f32,
        gpu: &mut FragmentGpuInput,
    ) -> &'a [usize] {
        let fragments = &scene.sim.matter.debris.fragments;
        let look_id = render::look::active() as u8;
        let sync_key = (
            scene.sim.tick,
            scene.generation,
            mode,
            look_id,
            scene.paused,
            scene.sim.matter.debris.render_seq(),
            fragments.len(),
        );
        if !paused_scene_changed && self.last_synced == Some(sync_key) {
            gpu.set_frame_params(alpha, mode);
            return &self.chunk_indices;
        }

        let generation_changed = self.generation.is_some_and(|g| g != scene.generation);
        if generation_changed {
            const CAP_FLOOR: usize = render::fragment_gpu::INITIAL_SLOTS_CAPACITY;
            self.id_to_slot.clear();
            if self.id_to_slot.capacity() > CAP_FLOOR {
                self.id_to_slot.shrink_to(CAP_FLOOR);
            }
            self.free_slots.clear();
            if self.free_slots.capacity() > CAP_FLOOR {
                self.free_slots.shrink_to(CAP_FLOOR);
            }
            self.slot_meta.clear();
            if self.slot_meta.capacity() > CAP_FLOOR {
                self.slot_meta.shrink_to(CAP_FLOOR);
            }
            self.live_slots.clear();
            if self.live_slots.capacity() > CAP_FLOOR {
                self.live_slots.shrink_to(CAP_FLOOR);
            }
            self.next_live_slots.clear();
            if self.next_live_slots.capacity() > CAP_FLOOR {
                self.next_live_slots.shrink_to(CAP_FLOOR);
            }
            self.new_birth_indices.clear();
            self.active_motion.clear();
            self.chunk_indices.clear();
            if self.colour_cache.capacity() > 4096 {
                self.colour_cache.clear();
                self.colour_cache.shrink_to(1024);
            }
            gpu.clear_slots();
        } else {
            gpu.begin_sync();
        }
        self.generation = Some(scene.generation);

        let recolor_all = mode != self.last_mode || self.last_look_id != Some(look_id);
        self.last_mode = mode;
        self.last_look_id = Some(look_id);
        let recolor_dynamic = mode == 1;

        self.seen_counter = self.seen_counter.wrapping_add(1).max(1);
        let cur_mark = self.seen_counter;

        let same_tick_refresh = !generation_changed
            && !scene.paused
            && self.last_synced.is_some_and(|prev| {
                prev.0 == sync_key.0 && prev.5 == sync_key.5 && prev.6 == sync_key.6
            });
        let prev_active_motion = if same_tick_refresh {
            std::mem::take(&mut self.active_motion)
        } else {
            self.active_motion.clear();
            Vec::new()
        };

        self.chunk_indices.clear();
        self.next_live_slots.clear();
        self.next_live_slots.reserve(fragments.len());
        self.new_birth_indices.clear();
        #[cfg(test)]
        {
            self.last_hashmap_probes = 0;
        }

        // Phase 1: Update surviving slots and record newly born fragment indices.
        let mut cursor = 0usize;
        for (index, f) in fragments.iter().enumerate() {
            if f.chunk.is_some() {
                self.chunk_indices.push(index);
                continue;
            }

            let existing_slot = if self
                .live_slots
                .get(cursor)
                .is_some_and(|&(cid, _)| cid == f.id)
            {
                let s = self.live_slots[cursor].1;
                cursor += 1;
                Some(s)
            } else {
                let end = cursor.saturating_add(16).min(self.live_slots.len());
                let window = &self.live_slots[cursor..end];
                if let Some(offset) = window.iter().position(|&(cid, _)| cid == f.id) {
                    let s = window[offset].1;
                    cursor += offset + 1;
                    Some(s)
                } else {
                    #[cfg(test)]
                    {
                        self.last_hashmap_probes += 1;
                    }
                    if let Some(&s) = self.id_to_slot.get(&f.id) {
                        let prev_live_idx = self.slot_meta[s as usize].live_idx as usize;
                        if prev_live_idx >= cursor {
                            let next_frag_id = fragments
                                .get(index + 1)
                                .filter(|nf| nf.chunk.is_none())
                                .map(|nf| nf.id);
                            if next_frag_id.is_some()
                                && self
                                    .live_slots
                                    .get(prev_live_idx + 1)
                                    .map(|&(cid, _)| cid)
                                    == next_frag_id
                            {
                                cursor = prev_live_idx + 1;
                            }
                        }
                        Some(s)
                    } else {
                        None
                    }
                }
            };

            let Some(slot_idx) = existing_slot else {
                self.new_birth_indices.push(index);
                continue;
            };

            let new_live_idx = self.next_live_slots.len() as u32;
            let meta = &mut self.slot_meta[slot_idx as usize];
            meta.seen_mark = cur_mark;
            meta.live_idx = new_live_idx;
            self.next_live_slots.push((f.id, slot_idx));

            if f.resting
                && meta.resting
                && !meta.landing
                && !recolor_all
                && !recolor_dynamic
                && f.velocity == V3::ZERO
                && meta.position == f.position
                && meta.basis == f.basis
                && meta.shape == f.shape
                && meta.side == f.side
                && meta.mm == f.mm
                && meta.material == f.material
                && meta.paint == f.paint
            {
                continue;
            }

            let geom_changed = meta.shape != f.shape || meta.side != f.side || meta.mm != f.mm;
            let shape_key_changed = meta.shape != f.shape
                || meta.side != f.side
                || meta.material != f.material
                || meta.paint != f.paint;
            if shape_key_changed {
                let variant = super::rubble_variant(f);
                let (mesh_id, r) = gpu.mega_mesh.ensure_shape(f.shape, f.side, variant);
                meta.mesh_id = mesh_id;
                meta.local_radius = r;
            }

            if recolor_all
                || recolor_dynamic
                || (mode == 6
                    && (!f.resting || f.velocity != V3::ZERO || meta.active_idx != u32::MAX))
                || meta.material != f.material
                || meta.paint != f.paint
            {
                if meta.material != f.material && f.material == 4 {
                    meta.foliage_tone = super::woodland_foliage_tone(
                        scene.sim.layout.as_ref(),
                        f.position.x.to_int_trunc(),
                        f.position.z.to_int_trunc(),
                    );
                }
                meta.colour_id = Self::resolve_colour(
                    &mut self.colour_cache,
                    gpu,
                    scene,
                    f,
                    meta.foliage_tone,
                    mode,
                    look_id,
                );
            }

            let curr_rot = if meta.basis == f.basis {
                meta.rot
            } else {
                basis_quat(f)
            };
            let scale = render::model::fragment_scale(f);
            let world_radius = meta.local_radius * scale;
            let moved = meta.position != f.position || meta.basis != f.basis;

            let (active_idx, next_landing) = if !f.resting {
                if moved && !scene.paused {
                    let prev_f64 = pos_f64(meta.position);
                    let curr_f64 = pos_f64(f.position);
                    let dx = (curr_f64[0] - prev_f64[0]) as f32;
                    let dy = (curr_f64[1] - prev_f64[1]) as f32;
                    let dz = (curr_f64[2] - prev_f64[2]) as f32;
                    let a_idx = self.active_motion.len() as u32;
                    self.active_motion.push(GpuActiveMotion {
                        delta_pos: [dx, dy, dz, 0.0],
                        rot_prev: align_quat_hemisphere(meta.rot, curr_rot),
                    });
                    (a_idx, false)
                } else if same_tick_refresh
                    && !moved
                    && (meta.active_idx as usize) < prev_active_motion.len()
                {
                    let a_idx = self.active_motion.len() as u32;
                    self.active_motion
                        .push(prev_active_motion[meta.active_idx as usize]);
                    (a_idx, false)
                } else {
                    (u32::MAX, false)
                }
            } else if !meta.resting && !geom_changed && moved && !scene.paused {
                // Landing tick: finish smooth 0..1 interpolation, sleeping on the next tick.
                let prev_f64 = pos_f64(meta.position);
                let curr_f64 = pos_f64(f.position);
                let dx = (curr_f64[0] - prev_f64[0]) as f32;
                let dy = (curr_f64[1] - prev_f64[1]) as f32;
                let dz = (curr_f64[2] - prev_f64[2]) as f32;
                let a_idx = self.active_motion.len() as u32;
                self.active_motion.push(GpuActiveMotion {
                    delta_pos: [dx, dy, dz, 0.0],
                    rot_prev: align_quat_hemisphere(meta.rot, curr_rot),
                });
                (a_idx, true)
            } else if same_tick_refresh
                && !moved
                && meta.landing
                && (meta.active_idx as usize) < prev_active_motion.len()
            {
                let a_idx = self.active_motion.len() as u32;
                self.active_motion
                    .push(prev_active_motion[meta.active_idx as usize]);
                (a_idx, true)
            } else {
                // Exact-join snap (`geom_changed`), already-resting edit, or post-landing sleep.
                (u32::MAX, false)
            };

            meta.resting = f.resting;
            meta.landing = next_landing;
            meta.position = f.position;
            meta.basis = f.basis;
            meta.rot = curr_rot;
            meta.shape = f.shape;
            meta.side = f.side;
            meta.mm = f.mm;
            meta.material = f.material;
            meta.paint = f.paint;
            meta.active_idx = active_idx;

            let pos_f32 = super::pos([f.position.x, f.position.y, f.position.z]);
            let gpu_slot = GpuFragmentSlot {
                pos_scale: [pos_f32.x, pos_f32.y, pos_f32.z, scale],
                rot_curr: curr_rot.to_array(),
                meta: [
                    meta.mesh_id,
                    u32::from(meta.colour_id) | (u32::from(f.material) << 16),
                    active_idx,
                    world_radius.to_bits(),
                ],
            };
            gpu.set_slot(slot_idx, gpu_slot);
        }

        // Phase 2: Reclaim retired slots BEFORE allocating new births on the same tick
        // so same-tick compaction + spawn reuses slots immediately without bumping `high_water`.
        for &(old_id, old_slot) in &self.live_slots {
            let meta = &mut self.slot_meta[old_slot as usize];
            if meta.alive && meta.seen_mark != cur_mark {
                meta.alive = false;
                meta.active_idx = u32::MAX;
                self.id_to_slot.remove(&old_id);
                gpu.set_slot(old_slot, GpuFragmentSlot::FREE);
                self.free_slots.push(old_slot);
            }
        }

        // Phase 3: Allocate slots for newly spawned fragments (popping reclaimed slots first).
        for &index in &self.new_birth_indices {
            let f = &fragments[index];
            let slot_idx = self.free_slots.pop().unwrap_or_else(|| {
                let s = self.slot_meta.len() as u32;
                self.slot_meta.push(SlotCpuMeta {
                    alive: false,
                    seen_mark: 0,
                    resting: true,
                    landing: false,
                    position: V3::ZERO,
                    basis: sim_core::burst::IDENTITY,
                    rot: Quat::IDENTITY,
                    shape: 0,
                    side: 1,
                    mm: 100,
                    material: 0,
                    paint: None,
                    foliage_tone: 1,
                    mesh_id: 0,
                    local_radius: 0.0,
                    colour_id: 0,
                    active_idx: u32::MAX,
                    live_idx: 0,
                });
                s
            });

            let foliage_tone = if f.material == 4 {
                super::woodland_foliage_tone(
                    scene.sim.layout.as_ref(),
                    f.position.x.to_int_trunc(),
                    f.position.z.to_int_trunc(),
                )
            } else {
                1
            };
            let variant = super::rubble_variant(f);
            let (mesh_id, local_radius) = gpu.mega_mesh.ensure_shape(f.shape, f.side, variant);
            let colour_id = Self::resolve_colour(
                &mut self.colour_cache,
                gpu,
                scene,
                f,
                foliage_tone,
                mode,
                look_id,
            );
            let curr_rot = basis_quat(f);
            let scale = render::model::fragment_scale(f);
            let world_radius = local_radius * scale;

            let active_idx =
                if !f.resting && f.velocity != V3::ZERO && !generation_changed && !scene.paused {
                    let curr_f64 = pos_f64(f.position);
                    let vel_f64 = pos_f64(f.velocity);
                    let prev_f64 = safe_birth_prev_pos(scene, curr_f64, vel_f64, world_radius);
                    let dx = (curr_f64[0] - prev_f64[0]) as f32;
                    let dy = (curr_f64[1] - prev_f64[1]) as f32;
                    let dz = (curr_f64[2] - prev_f64[2]) as f32;
                    if dx != 0.0 || dy != 0.0 || dz != 0.0 {
                        let a_idx = self.active_motion.len() as u32;
                        self.active_motion.push(GpuActiveMotion {
                            delta_pos: [dx, dy, dz, 0.0],
                            rot_prev: curr_rot.to_array(),
                        });
                        a_idx
                    } else {
                        u32::MAX
                    }
                } else {
                    u32::MAX
                };

            let live_idx = self.next_live_slots.len() as u32;
            self.slot_meta[slot_idx as usize] = SlotCpuMeta {
                alive: true,
                seen_mark: cur_mark,
                resting: f.resting,
                landing: false,
                position: f.position,
                basis: f.basis,
                rot: curr_rot,
                shape: f.shape,
                side: f.side,
                mm: f.mm,
                material: f.material,
                paint: f.paint,
                foliage_tone,
                mesh_id,
                local_radius,
                colour_id,
                active_idx,
                live_idx,
            };
            self.id_to_slot.insert(f.id, slot_idx);
            self.next_live_slots.push((f.id, slot_idx));

            let pos_f32 = super::pos([f.position.x, f.position.y, f.position.z]);
            let gpu_slot = GpuFragmentSlot {
                pos_scale: [pos_f32.x, pos_f32.y, pos_f32.z, scale],
                rot_curr: curr_rot.to_array(),
                meta: [
                    mesh_id,
                    u32::from(colour_id) | (u32::from(f.material) << 16),
                    active_idx,
                    world_radius.to_bits(),
                ],
            };
            gpu.set_slot(slot_idx, gpu_slot);
        }

        std::mem::swap(&mut self.live_slots, &mut self.next_live_slots);

        gpu.set_active_motion_slice(&self.active_motion);
        gpu.set_frame_params(alpha, mode);

        self.last_synced = Some(sync_key);
        &self.chunk_indices
    }
}
