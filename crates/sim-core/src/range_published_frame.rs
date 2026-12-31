//! Bounded, reusable per-tick publication frame from an authoritative
//! [`BlastRange`] (`SimWorker`) onto a client read-replica (`Main`).
//!
//! Keeps simulation-field mutations strictly inside `sim-core`, reuses
//! fragment `Box<Chunk>` allocations by `(id, hash)` and undamaged `UnitBody`
//! volumes by revision key, and replays authoritative voxel edits in `O(|edits|)`.

use super::{
    battle, build_plans, economy, fire, heat_exchange, matter, motion::Motion, motion_tuning,
    thermal, water, weapons, BlastRange, CollapseWork, RangeShield, RangeUnit, ShieldHit,
    SnapshotLimits,
};
use crate::{
    burst::{chunk::Chunk, Fragment},
    economy::Bank,
    heat::Heat,
    matter::{Container, ContainerId, SINKS},
};
use fx::Fx;
use modding::{
    explosion::ExplosionConfig,
    range::{RangeUnitDef, RangeUnitKind},
};
use std::{collections::BTreeMap, sync::Arc};
use voxel::{
    bodies::Bodies,
    store::Paletted,
    unit::{Status, UnitBody},
    Edit,
};

type UnitBodyKey = (
    RangeUnitKind,
    u64,
    u8,
    bool,
    u64,
    u64,
    usize,
    usize,
    usize,
    usize,
);

#[inline]
fn chunk_cache_key(c: &Chunk) -> u64 {
    use nav::vehicle::support::mix;
    let mut h = mix(c.hash(), u64::from(c.turret_y));
    if let Some(body) = &c.body {
        h = mix(h, body.edit_rev());
        h = mix(h, u64::from(body.mm));
        h = mix(
            h,
            u64::from(body.vol.nx)
                | (u64::from(body.vol.ny) << 16)
                | (u64::from(body.vol.nz) << 32),
        );
        h = mix(h, u64::from(body.vol.solid_count()));
    }
    h
}

#[derive(Clone)]
pub struct PublishedUnit {
    kind: RangeUnitKind,
    motion: Motion,
    pose: crate::damage::Frame,
    turret_delta: i32,
    turret_pitch: i32,
    at: [i32; 3],
    absorbed: u32,
    last_push: Option<([i32; 3], [i32; 3], u32, u64)>,
    detached: usize,
    revision: u64,
    geom_rev: u64,
    status: Status,
    mobility: crate::mobility::Mobility,
    integrity: crate::integrity::Report,
    seg_frames: Vec<crate::damage::Frame>,
    arm_targets: Option<[[i32; 3]; 4]>,
    skoba_form: u8,
    legacy_commander: bool,
    seg_detached: usize,
    body_key: Option<UnitBodyKey>,
    body: Option<UnitBody>,
    removed: Vec<[u8; 3]>,
    dents: BTreeMap<[u8; 3], u32>,
    seg_removed: Vec<(u8, [u8; 3])>,
    seg_dents: BTreeMap<(u8, [u8; 3]), u32>,
    seg_gone: Vec<bool>,
    seg_shed: Vec<u8>,
}

impl PublishedUnit {
    #[inline]
    fn key_of(src: &RangeUnit) -> UnitBodyKey {
        let vol_sig = u64::from(src.body.vol.solid_count())
            | (u64::from(src.body.mm) << 24)
            | (u64::from(src.body.vol.nx) << 40)
            | (u64::from(src.body.vol.ny) << 48)
            | (u64::from(src.body.vol.nz) << 56);
        (
            src.kind,
            src.revision,
            src.skoba_form,
            src.legacy_commander,
            vol_sig,
            src.cache_geometry_fingerprint(),
            src.removed.len(),
            src.dents.len(),
            src.seg_removed.len(),
            src.seg_dents.len(),
        )
    }

    fn from_unit(src: &RangeUnit) -> Self {
        Self {
            kind: src.kind,
            motion: src.motion.clone(),
            pose: src.pose,
            turret_delta: src.turret_delta,
            turret_pitch: src.turret_pitch,
            at: src.at,
            absorbed: src.absorbed,
            last_push: src.last_push,
            detached: src.detached,
            revision: src.revision,
            geom_rev: src.geom_rev,
            status: src.status,
            mobility: src.mobility,
            integrity: src.integrity,
            seg_frames: src.seg_frames.clone(),
            arm_targets: src.arm_targets,
            skoba_form: src.skoba_form,
            legacy_commander: src.legacy_commander,
            seg_detached: src.seg_detached,
            body_key: Some(Self::key_of(src)),
            body: Some(src.body.clone()),
            removed: src.removed.clone(),
            dents: src.dents.clone(),
            seg_removed: src.seg_removed.clone(),
            seg_dents: src.seg_dents.clone(),
            seg_gone: src.seg_gone.clone(),
            seg_shed: src.seg_shed.clone(),
        }
    }

    fn export_from(&mut self, src: &RangeUnit) {
        self.kind = src.kind;
        self.motion.clone_from(&src.motion);
        self.pose = src.pose;
        self.turret_delta = src.turret_delta;
        self.turret_pitch = src.turret_pitch;
        self.at = src.at;
        self.absorbed = src.absorbed;
        self.last_push = src.last_push;
        self.detached = src.detached;
        self.revision = src.revision;
        self.geom_rev = src.geom_rev;
        self.status = src.status;
        self.mobility = src.mobility;
        self.integrity = src.integrity;
        self.seg_frames.clone_from(&src.seg_frames);
        self.arm_targets = src.arm_targets;
        self.skoba_form = src.skoba_form;
        self.legacy_commander = src.legacy_commander;
        self.seg_detached = src.seg_detached;
        // The shedding queue can advance independently of the cached body.
        self.seg_shed.clone_from(&src.seg_shed);

        let key = Self::key_of(src);
        if self.body_key != Some(key) || self.body.is_none() {
            self.body_key = Some(key);
            self.body = Some(src.body.clone());
            self.removed.clone_from(&src.removed);
            self.dents.clone_from(&src.dents);
            self.seg_removed.clone_from(&src.seg_removed);
            self.seg_dents.clone_from(&src.seg_dents);
            self.seg_gone.clone_from(&src.seg_gone);
        }
    }

    fn apply_to(&self, dst: &mut RangeUnit, force_body: bool) {
        let kind_changed = dst.kind != self.kind;
        if kind_changed {
            *dst = RangeUnit::of_kind(self.kind, self.at);
        }
        let dst_key = Self::key_of(dst);
        if force_body || kind_changed || Some(dst_key) != self.body_key {
            if let Some(body) = &self.body {
                dst.body = body.clone();
            }
            dst.removed.clone_from(&self.removed);
            dst.dents.clone_from(&self.dents);
            dst.seg_removed.clone_from(&self.seg_removed);
            dst.seg_dents.clone_from(&self.seg_dents);
            dst.seg_gone.clone_from(&self.seg_gone);
        }
        dst.kind = self.kind;
        dst.motion.clone_from(&self.motion);
        dst.pose = self.pose;
        dst.turret_delta = self.turret_delta;
        dst.turret_pitch = self.turret_pitch;
        dst.at = self.at;
        dst.absorbed = self.absorbed;
        dst.last_push = self.last_push;
        dst.detached = self.detached;
        dst.revision = self.revision;
        dst.geom_rev = self.geom_rev;
        dst.status = self.status;
        dst.mobility = self.mobility;
        dst.integrity = self.integrity;
        dst.seg_frames.clone_from(&self.seg_frames);
        dst.arm_targets = self.arm_targets;
        dst.skoba_form = self.skoba_form;
        dst.legacy_commander = self.legacy_commander;
        dst.seg_detached = self.seg_detached;
        dst.seg_shed.clone_from(&self.seg_shed);
    }
}

#[derive(Default)]
struct PublishedEconomy {
    mats: Option<modding::Registry>,
    ground: ContainerId,
    banks: Vec<Bank>,
    sites: Vec<u32>,
    totals: [u64; 6],
    ledger_len: usize,
    ledger_sunk: [u64; SINKS.len()],
    ledger_initial: u64,
    non_debris_ids: Vec<ContainerId>,
    sparse_containers: Vec<(ContainerId, Container)>,
}

#[derive(Default)]
pub struct PublishedSimFrame {
    cached_epoch: u64,
    rail_receipts: super::rail::RailReceipts,
    surface_seeded: bool,
    pub tick: u32,
    worker_counts: [usize; 2],
    config: Option<ExplosionConfig>,
    weapon_configured: bool,
    shell: Option<[Fx; 3]>,
    velocity: [Fx; 3],
    impact: Option<[i32; 3]>,
    impact_tick: u32,
    explosion_or_section_busy: bool,
    impact_pressure: Option<u32>,
    removed: usize,
    removed_materials: [usize; 16],
    fire_tick: u32,
    player: bool,
    patrols_running: bool,
    attack: Option<usize>,
    auto_attack: bool,
    manual_route: bool,
    aim: Option<[i32; 3]>,
    turret: Option<crate::turret::Traverse>,
    navigation: Option<modding::navigation::Navigation>,
    collapsed_cells: u64,
    collapse_work: CollapseWork,
    coarse_work: u64,
    rubble_print_work: nav::vehicle::RubblePrintWork,
    world_edits: Vec<Edit>,
    world_chunks: Vec<(usize, Arc<Paletted>)>,
    world_queued: usize,
    surface_changed: Vec<[i32; 3]>,
    surface_deltas: Vec<([i32; 3], Option<u32>)>,
    surface_full: Option<BTreeMap<[i32; 3], u32>>,
    surface_work_empty: bool,
    surface_work_len: usize,
    gun: Option<PublishedUnit>,
    units: Vec<PublishedUnit>,
    motion_defaults: Vec<motion_tuning::Values>,
    layout_units: Option<(Vec<RangeUnitDef>, Vec<u8>)>,
    foundation_source: super::foundation::Source,
    unloading_bays: Vec<(u16, usize, [i32; 2])>,
    battle_phase: Option<battle::Phase>,
    expedition: Option<super::expedition::Progress>,
    frontier: Option<super::frontier::Progress>,
    industry_work: Vec<super::frontier::IndustryWork>,
    colony_view: Option<std::sync::Arc<super::colony::ColonyView>>,
    battle_autonomous: bool,
    battle_ai_tuning: Option<modding::battle_ai::Tuning>,
    battle_ai_next_tick: u32,
    battle_wave_held: [usize; 2],
    battle_actors: Vec<battle::Actor>,
    battle_rounds: Vec<battle::Round>,
    battle_impacts: Vec<battle::Impact>,
    battle_traces: Vec<weapons::Trace>,
    battle_flame_traces: Vec<weapons::Trace>,
    battle_lasers: Vec<weapons::Trace>,
    battle_walker_lasers: Vec<weapons::Trace>,
    battle_razlom_lasers: Vec<weapons::WaveTrace>,
    battle_lightning: Vec<weapons::Trace>,
    battle_configs: Option<[ExplosionConfig; 10]>,
    battle_wave_progress: Vec<battle::WaveProgress>,
    battle_fire_trace: Option<Vec<battle::FireGate>>,
    battle_shot_audit: Option<Box<battle::ShotLog>>,
    fragments: Vec<Fragment>,
    chunk_cache: Vec<(u64, u64, Box<Chunk>)>,
    reusable_chunks: Vec<(u64, u64, Option<Box<Chunk>>)>,
    chunk_slots: Vec<u32>,
    corpses: BTreeMap<u32, Fragment>,
    corpse_chunk_cache: Vec<((u32, u64), u64, Box<Chunk>)>,
    debris_render_seq: u64,
    debris_counts: (usize, usize),
    debris_scalars: (u64, u64, u64, u64, u64, u64, u64, [usize; 2], usize),
    matter_admission: matter::AdmissionProfile,
    matter_fragment_box: u8,
    matter_economy: PublishedEconomy,
    matter_tuning: Option<modding::tuning::Blast>,
    matter_energy_mj: [u64; 3],
    matter_bodies: Vec<u32>,
    matter_body_quanta: Vec<Vec<u64>>,
    matter_body_masses: Vec<Vec<u64>>,
    matter_felling_pending: usize,
    matter_pulverized_visual: Vec<([u32; 3], u16)>,
    kinetic_pending: usize,
    kinetic_stats: ([u64; 3], [u64; 3]),
    shields: Vec<RangeShield>,
    shield_hits: Vec<ShieldHit>,
    streams: Option<weapons::Streams>,
    combustion: Option<fire::Combustion>,
    heat_exchange: Option<heat_exchange::Exchange>,
    thermals: Option<thermal::Thermals>,
    heat_idle: bool,
    heat_totals: (u64, [u64; 16], u64, u64),
    heat_burned_visual: Vec<[u32; 3]>,
    heat: Heat,
    bodies: Option<Bodies>,
    mining: economy::PublishedMining,
    economic_power: Option<(u32, Vec<Option<(u64, u64)>>)>,
    build_plans: build_plans::Plans,
    spawned: Vec<economy::produce::Spawned>,
    water_idle: bool,
    water: Option<water::Water>,
    rail: Option<super::rail::PublishedRail>,
}

impl PublishedSimFrame {
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub fn world_edits(&self) -> &[Edit] {
        &self.world_edits
    }

    fn bind_epoch(&mut self, epoch: u64) {
        if self.cached_epoch != epoch {
            self.cached_epoch = epoch;
            self.surface_seeded = false;
            self.surface_full = None;
            self.surface_work_len = 0;
            self.world_chunks.clear();
            self.gun = None;
            self.units.clear();
            self.fragments.clear();
            self.chunk_cache.clear();
            self.reusable_chunks.clear();
            self.chunk_slots.clear();
            self.corpses.clear();
            self.corpse_chunk_cache.clear();
            self.water = None;
        }
    }
}

fn clone_fragment_reusing_chunk(
    src: &Fragment,
    cache: &mut [(u64, u64, Option<Box<Chunk>>)],
) -> Fragment {
    let chunk = src.chunk.as_ref().map(|src_chunk| {
        let h = chunk_cache_key(src_chunk);
        if let Ok(pos) = cache.binary_search_by_key(&src.id, |entry| entry.0) {
            if cache[pos].1 == h {
                if let Some(reused) = cache[pos].2.take() {
                    return reused;
                }
            }
        }
        src_chunk.clone()
    });
    Fragment {
        id: src.id,
        position: src.position,
        velocity: src.velocity,
        material: src.material,
        paint: src.paint,
        mm: src.mm,
        basis: src.basis,
        mass_g: src.mass_g,
        count: src.count,
        shape: src.shape,
        side: src.side,
        chunk,
        held: src.held,
        resting: src.resting,
    }
}

impl BlastRange {
    /// Resumes publication after the worker takes ownership back from the
    /// client. The current tick's visuals have already been presented.
    pub fn resume_client_replica(&mut self, epoch: u64) {
        self.matter.last_published_visual_key = Some((epoch, self.tick));
        self.set_replica_mode(true);
        self.enable_client_outbox(true);
    }

    /// Creates a lightweight client read-replica without building a duplicate
    /// world-scale `CollapseLayer` or spawning Rayon pools.
    pub fn build_replica(&self) -> Result<Self, String> {
        let mut replica = if let Some(world) = self.world.pristine_reader_for_navigation(
            self.config.edits_per_tick,
            Self::initial_navigation().fell.materials,
        ) {
            Self::build_in_world_observed_for(
                self.config,
                self.layout.clone(),
                self.extended,
                self.witness,
                world,
                true,
                self.foundation_source,
                self.units.iter().enumerate().filter_map(|(i, u)| {
                    u.motion.root_grid.clone().map(|grid| (i, grid))
                }).collect(),
                super::SceneInit::Published, // The worker supplies rails, roster and water.
                &mut |_| {},
            )?
        } else {
            let mut reader = self.fork_for_worker()?;
            reader.world.compact_reader();
            reader
        };
        let [physics, navigation] = self.worker_counts();
        replica.set_replica_mode(true);
        replica.set_physics_workers(physics);
        replica.set_navigation_workers(navigation);
        let mut frame = PublishedSimFrame::new();
        self.export_published_frame_for_epoch(1, &mut frame);
        replica.apply_published_frame_inner(&mut frame, true);
        replica.enable_client_outbox(true);
        Ok(replica)
    }

    /// Creates an authoritative worker copy with identical state hash and worker counts.
    pub fn fork_for_worker(&self) -> Result<Self, String> {
        let bytes = self.snapshot();
        let limits = SnapshotLimits::DEFAULT.allowing_live(self.size, bytes.len());
        let mut copy = Self::restore_with_limits(self.config, &bytes, limits)
            .map_err(|e| e.to_string())?;
        if !self.weapon_configured {
            copy.config = self.config;
        }
        let [physics, navigation] = self.worker_counts();
        copy.set_physics_workers(physics);
        copy.set_navigation_workers(navigation);
        // Exclusive check-in forks the same world. The original object becomes
        // the replica, so both ends must continue from its receipt cursor.
        // Snapshots intentionally omit this transport history. Share the log
        // only on this in-memory handoff, never the outbox or pending sites.
        copy.battle.rail_receipts.clone_from(&self.battle.rail_receipts);
        debug_assert_eq!(copy.state_hash(), self.state_hash());
        Ok(copy)
    }

    /// Initial pressure at a placed charge or single-gun impact. The firing
    /// configuration may already have reverted to its nominal energy. Publish
    /// only the scalar needed by the first rendered step, never a wave copy.
    pub fn impact_pressure(&self) -> Option<u32> {
        let at = self.impact?;
        if self.tick.checked_sub(self.impact_tick)? > 1 {
            return None;
        }
        if self.replica_mode {
            return self.published_impact_pressure;
        }
        let wave = &self.explosion.as_ref().filter(|e| e.at == at)?.wave;
        Some(wave.pressure_at([wave.size() / 2; 3]))
    }

    /// Exports one coherent presentation/replica frame on the worker thread,
    /// recycling heap allocations from `out` wherever unchanged within the same epoch.
    pub fn export_published_frame(&self, out: &mut PublishedSimFrame) {
        let epoch = out.cached_epoch.max(1);
        self.export_published_frame_for_epoch(epoch, out);
    }

    pub fn export_published_frame_for_epoch(&self, epoch: u64, out: &mut PublishedSimFrame) {
        out.bind_epoch(epoch);
        out.tick = self.tick;
        out.rail_receipts.clone_from(&self.battle.rail_receipts);
        out.worker_counts = self.worker_counts();
        out.config = Some(self.config);
        out.weapon_configured = self.weapon_configured;
        out.shell = self.shell;
        out.velocity = self.velocity;
        out.impact = self.impact;
        out.impact_tick = self.impact_tick;
        out.impact_pressure = self.impact_pressure();
        out.explosion_or_section_busy = self
            .explosion
            .as_ref()
            .is_some_and(|e| !e.wave.finished() || !e.pending.is_empty())
            || self.units.iter().any(|u| u.section.is_some());
        out.removed = self.removed;
        out.removed_materials = self.removed_materials;
        out.fire_tick = self.fire_tick;
        out.player = self.player;
        out.patrols_running = self.patrols_running;
        out.attack = self.attack;
        out.auto_attack = self.auto_attack;
        out.manual_route = self.manual_route;
        out.aim = self.aim;
        out.turret = Some(self.turret);
        out.navigation = Some(self.navigation);
        out.collapsed_cells = self.collapsed_cells;
        out.collapse_work = self.collapse_work;
        out.coarse_work = self.coarse_work;
        out.rubble_print_work = self.rubble_print_work;

        out.world_edits.clear();
        out.world_edits.extend_from_slice(self.world.edits());
        self.world
            .collect_edited_chunks(&out.world_edits, &mut out.world_chunks);
        out.world_queued = self.world.queued();

        out.surface_changed.clone_from(&self.surface_changed);
        out.surface_deltas.clear();
        out.surface_work_empty = self.surface_work.is_empty();
        out.surface_work_len = self.surface_work.len();
        if !out.surface_seeded {
            out.surface_seeded = true;
            out.surface_full = (!self.surface_work.is_empty()).then(|| self.surface_work.clone());
        } else {
            out.surface_full = None;
            for &p in &self.surface_changed {
                out.surface_deltas
                    .push((p, self.surface_work.get(&p).copied()));
            }
        }

        match &mut out.gun {
            Some(gun) => gun.export_from(&self.gun),
            None => out.gun = Some(PublishedUnit::from_unit(&self.gun)),
        }
        out.rail = self.rails.as_ref().map(|r| {
            r.publish_with_economy(
                &self.matter.economy.ledger,
                self.mining.as_ref().map(|m| m.data()), Some(self),
            )
        });
        if out.units.len() > self.units.len() {
            out.units.truncate(self.units.len());
        }
        for (i, src) in self.units.iter().enumerate() {
            if let Some(rail) = &mut out.rail {
                if let Some((w,s)) = src.custom_rail_form() {
                    rail.custom_bodies.push((i,w,s));
                }
            }
            if i < out.units.len() {
                out.units[i].export_from(src);
            } else {
                out.units.push(PublishedUnit::from_unit(src));
            }
        }
        out.motion_defaults.clone_from(&self.motion_defaults);
        out.foundation_source = self.foundation_source;
        match (&mut out.layout_units, &self.layout) {
            (Some((du, dy)), Some(l)) => {
                du.clone_from(&l.units);
                dy.clone_from(&l.unit_yaws);
            }
            (slot @ None, Some(l)) => {
                *slot = Some((l.units.clone(), l.unit_yaws.clone()));
            }
            (slot, None) => {
                *slot = None;
            }
        }
        out.unloading_bays.clear();
        if self.mining.as_ref().and_then(|m| m.haul()).is_some() {
            for (id, u) in self.units.iter().enumerate() {
                if u.kind == RangeUnitKind::Crawler {
                    if let Some((dock, bay)) = self.crawler_unloading_bay(id) {
                        out.unloading_bays.push((id as u16, dock, bay));
                    }
                }
            }
        }

        out.battle_phase = Some(self.battle.phase);
        out.expedition = self.expedition;
        out.frontier = self.frontier;
        out.industry_work.clone_from(&self.industry_work);
        out.colony_view.clone_from(&self.colony_view);
        out.battle_autonomous = self.battle.autonomous;
        out.battle_ai_tuning = Some(self.battle.ai.tuning);
        out.battle_ai_next_tick = self.battle.ai.next_tick;
        out.battle_wave_held = self.battle.wave_held;
        out.battle_actors.clone_from(&self.battle.actors);
        out.battle_rounds.clone_from(&self.battle.rounds);
        out.battle_impacts.clone_from(&self.battle.impacts);
        out.battle_traces.clone_from(&self.battle.traces);
        out.battle_flame_traces.clone_from(&self.battle.flame_traces);
        out.battle_lasers.clone_from(&self.battle.lasers);
        out.battle_walker_lasers
            .clone_from(&self.battle.walker_lasers);
        out.battle_razlom_lasers
            .clone_from(&self.battle.razlom_lasers);
        out.battle_lightning.clone_from(&self.battle.lightning);
        out.battle_configs = Some([
            self.battle.laser_config,
            self.battle.shell_config,
            self.battle.kinetic_config,
            self.battle.bullet_config,
            self.battle.flame_config,
            self.battle.canister_config,
            self.battle.siege_config,
            self.battle.nuclear_config,
            self.battle.energy_config,
            self.battle.anni_config,
        ]);
        out.battle_wave_progress.clear();
        out.battle_wave_progress.extend(self.battle.wave_progress());
        out.battle_fire_trace.clone_from(&self.battle.fire_trace);
        out.battle_shot_audit.clone_from(&self.battle.shot_audit);

        // Fast-path: within one epoch, `Fragment::id` in `Bursts::fragments` is
        // strictly increasing (appended monotonically, removed only via `retain`),
        // so `src_frags[0].id == out.fragments[0].id` and
        // `src_frags[old_len - 1].id == out.fragments[old_len - 1].id` proves `1:1`
        // ID alignment across `0..old_len`, skipping writes on unchanged resting pieces.
        let src_frags = &self.matter.debris.fragments;
        let old_len = out.fragments.len();
        let prefix_aligned = old_len <= src_frags.len()
            && (old_len == 0
                || (src_frags[0].id == out.fragments[0].id
                    && src_frags[old_len - 1].id == out.fragments[old_len - 1].id));
        out.chunk_slots.clear();
        if prefix_aligned {
            for (idx, (dst, src)) in out.fragments[..old_len]
                .iter_mut()
                .zip(&src_frags[..old_len])
                .enumerate()
            {
                if dst.id != src.id {
                    let chunk = src.chunk.clone();
                    *dst = Fragment { chunk, ..*src };
                    if dst.chunk.is_some() {
                        out.chunk_slots.push(idx as u32);
                    }
                    continue;
                }
                if src.chunk.is_some() {
                    out.chunk_slots.push(idx as u32);
                }
                let same_chunk = match (&dst.chunk, &src.chunk) {
                    (None, None) => true,
                    (Some(a), Some(b)) => chunk_cache_key(a) == chunk_cache_key(b),
                    _ => false,
                };
                if dst.resting
                    && src.resting
                    && same_chunk
                    && dst.count == src.count
                    && dst.shape == src.shape
                    && dst.position == src.position
                    && dst.material == src.material
                    && dst.paint == src.paint
                    && dst.mm == src.mm
                    && dst.side == src.side
                    && dst.mass_g == src.mass_g
                    && dst.held == src.held
                    && dst.basis == src.basis
                {
                    continue;
                }
                let chunk = match (&mut dst.chunk, &src.chunk) {
                    (_, None) => None,
                    (Some(_), Some(_)) if same_chunk => dst.chunk.take(),
                    (_, Some(src_c)) => Some(src_c.clone()),
                };
                *dst = Fragment {
                    id: src.id,
                    position: src.position,
                    velocity: src.velocity,
                    material: src.material,
                    paint: src.paint,
                    mm: src.mm,
                    basis: src.basis,
                    mass_g: src.mass_g,
                    count: src.count,
                    shape: src.shape,
                    side: src.side,
                    chunk,
                    held: src.held,
                    resting: src.resting,
                };
            }
            if src_frags.len() > old_len {
                out.fragments
                    .reserve(src_frags.len().saturating_sub(out.fragments.capacity()));
                for (offset, src) in src_frags[old_len..].iter().enumerate() {
                    if src.chunk.is_some() {
                        out.chunk_slots.push((old_len + offset) as u32);
                    }
                    out.fragments.push(src.clone());
                }
            }
        } else {
            out.chunk_cache.clear();
            for mut old in out.fragments.drain(..) {
                if let Some(c) = old.chunk.take() {
                    let h = chunk_cache_key(&c);
                    out.chunk_cache.push((old.id, h, c));
                }
            }
            out.chunk_cache.sort_by_key(|entry| entry.0);
            out.reusable_chunks.clear();
            out.reusable_chunks
                .extend(out.chunk_cache.drain(..).map(|(id, h, c)| (id, h, Some(c))));
            out.fragments
                .reserve(src_frags.len().saturating_sub(out.fragments.capacity()));
            for (idx, src) in src_frags.iter().enumerate() {
                if src.chunk.is_some() {
                    out.chunk_slots.push(idx as u32);
                }
                out.fragments
                    .push(clone_fragment_reusing_chunk(src, &mut out.reusable_chunks));
            }
        }

        // Sync corpses reusing unchanged `Box<Chunk>` allocations keyed by `(slot_key, frag_id)`.
        out.corpse_chunk_cache.clear();
        for (&id, old) in &mut out.corpses {
            if let Some(c) = old.chunk.take() {
                let h = chunk_cache_key(&c);
                out.corpse_chunk_cache.push(((id, old.id), h, c));
            }
        }
        out.corpses.clear();
        out.corpse_chunk_cache.sort_by_key(|entry| entry.0);
        let mut corpse_reusable: Vec<((u32, u64), u64, Option<Box<Chunk>>)> = out
            .corpse_chunk_cache
            .drain(..)
            .map(|(k, h, c)| (k, h, Some(c)))
            .collect();
        for (&id, src) in &self.matter.debris.corpses {
            let chunk = src.chunk.as_ref().map(|src_chunk| {
                let h = chunk_cache_key(src_chunk);
                if let Ok(pos) =
                    corpse_reusable.binary_search_by_key(&(id, src.id), |entry| entry.0)
                {
                    if corpse_reusable[pos].1 == h {
                        if let Some(reused) = corpse_reusable[pos].2.take() {
                            return reused;
                        }
                    }
                }
                src_chunk.clone()
            });
            out.corpses.insert(
                id,
                Fragment {
                    chunk,
                    id: src.id,
                    position: src.position,
                    velocity: src.velocity,
                    material: src.material,
                    paint: src.paint,
                    mm: src.mm,
                    basis: src.basis,
                    mass_g: src.mass_g,
                    count: src.count,
                    shape: src.shape,
                    side: src.side,
                    held: src.held,
                    resting: src.resting,
                },
            );
        }

        let d = &self.matter.debris;
        out.debris_render_seq = d.render_seq();
        out.debris_counts = (d.claims(), d.pending());
        out.debris_scalars = (
            d.removed,
            d.spent_mj,
            d.motion_mj,
            d.body_motion_mj,
            d.body_removed,
            d.wakeups,
            d.dusted,
            d.settled_query_words,
            d.settled_queries,
        );
        out.matter_admission = self.matter.admission;
        out.matter_fragment_box = self.matter.fragment_box;
        {
            let src_ec = &self.matter.economy;
            let dst_ec = &mut out.matter_economy;
            match &mut dst_ec.mats {
                Some(m) => m.clone_from(&src_ec.mats),
                None => dst_ec.mats = Some(src_ec.mats.clone()),
            }
            dst_ec.ground = src_ec.ground;
            dst_ec.banks.clone_from(&src_ec.banks);
            dst_ec.sites.clone_from(&src_ec.sites);
            dst_ec.totals = [
                src_ec.mined,
                src_ec.delivered,
                src_ec.spent,
                src_ec.reclaimed,
                src_ec.built,
                src_ec.produced,
            ];
            dst_ec.ledger_len = src_ec.ledger.container_len();
            let (sunk, initial) = src_ec.ledger.sunk_and_initial();
            dst_ec.ledger_sunk = sunk;
            dst_ec.ledger_initial = initial;
            dst_ec.non_debris_ids.clear();
            dst_ec.non_debris_ids.push(src_ec.ground);
            dst_ec
                .non_debris_ids
                .extend(src_ec.banks.iter().map(|b| b.stock));
            dst_ec
                .non_debris_ids
                .extend(src_ec.sites.iter().copied());
            dst_ec
                .non_debris_ids
                .extend(self.matter.bodies.iter().copied());
            dst_ec
                .non_debris_ids
                .extend(self.combustion.fuel_containers());
            if let Some(m) = &self.mining {
                m.push_non_debris_containers(&mut dst_ec.non_debris_ids);
            }
            if let Some(r) = &self.rails {
                for esc in r.build_escrow.into_iter().flatten() {
                    dst_ec.non_debris_ids.push(esc);
                }
                for l in &r.loaders {
                    dst_ec.non_debris_ids.push(l.buffer);
                }
                for dep in &r.depots {
                    for ord in &dep.queue {
                        if let Some(esc) = ord.escrow {
                            dst_ec.non_debris_ids.push(esc);
                        }
                    }
                }
                for t in r.trains.iter().flatten() {
                    for car in &t.cars {
                        if let Some(cid) = car.cargo {
                            dst_ec.non_debris_ids.push(cid);
                        }
                    }
                }
            }
            for s in &self.spawned {
                dst_ec.non_debris_ids.push(s.body);
                if let Some(t) = s.tank {
                    dst_ec.non_debris_ids.push(t);
                }
            }
            dst_ec.sparse_containers.clear();
            for &id in &dst_ec.non_debris_ids {
                dst_ec
                    .sparse_containers
                    .push((id, *src_ec.ledger.get(id)));
            }
        }
        out.matter_tuning = Some(self.matter.tuning);
        out.matter_energy_mj = [
            self.matter.remaining_mj,
            self.matter.supplied_mj,
            self.matter.spent_mj,
        ];
        out.matter_bodies.clone_from(&self.matter.bodies);
        out.matter_body_quanta.clone_from(&self.matter.body_quanta);
        out.matter_body_masses.clone_from(&self.matter.body_masses);
        out.matter_felling_pending = self.matter.felling_pending();
        out.matter_pulverized_visual
            .clone_from(&self.matter.pulverized_visual);

        out.kinetic_pending = self.pending_kinetic_impacts();
        out.kinetic_stats = (self.kinetic.stats, self.kinetic.direct_stats);

        out.shields.clone_from(&self.shields);
        out.shield_hits.clone_from(&self.shield_hits);
        match &mut out.streams {
            Some(s) => s.clone_from(&self.streams),
            None => out.streams = Some(self.streams.clone()),
        }
        match &mut out.combustion {
            Some(c) => c.clone_from(&self.combustion),
            None => out.combustion = Some(self.combustion.clone()),
        }
        match &mut out.heat_exchange {
            Some(hx) => hx.clone_from(&self.heat_exchange),
            None => out.heat_exchange = Some(self.heat_exchange.clone()),
        }
        match &mut out.thermals {
            Some(th) => th.clone_from(&self.thermals),
            None => out.thermals = Some(self.thermals.clone()),
        }

        out.heat_totals = (
            self.heat.burned_total,
            self.heat.burned_by_material,
            self.heat.melted_total,
            self.heat.capped_heat,
        );
        out.heat_burned_visual
            .clone_from(&self.heat.burned_visual);
        if self.heat.hot() == 0
            && self.heat.ignited.is_empty()
            && self.heat.burned.is_empty()
            && self.heat.melting.is_empty()
        {
            out.heat_idle = true;
        } else {
            out.heat_idle = false;
            out.heat.clone_from(&self.heat);
        }

        match &mut out.bodies {
            Some(b) => b.clone_from(&self.bodies),
            None => out.bodies = Some(self.bodies.clone()),
        }
        out.mining.export_from(self.mining.as_ref());
        out.economic_power.clone_from(&self.economic_power);
        out.build_plans.clone_from(&self.build_plans);
        out.spawned.clone_from(&self.spawned);

        if self.water.is_empty()
            && !self.water.has_state()
            && self.water.revision() == 0
            && self.water.vapor_events.is_empty()
            && self.water.wet_changed.is_empty()
        {
            out.water_idle = true;
        } else {
            out.water_idle = false;
            match &mut out.water {
                Some(w) => w.clone_from(&self.water),
                None => out.water = Some(self.water.clone()),
            }
        }
    }

    /// Applies a published frame onto the client read-replica (`Main`),
    /// swapping fragments and active water in constant time so the single-use
    /// frame carries the previous client buffers back to the worker.
    pub fn apply_published_frame(&mut self, frame: &mut PublishedSimFrame) {
        self.apply_published_frame_inner(frame, false);
    }

    fn apply_published_frame_inner(&mut self, frame: &mut PublishedSimFrame, bootstrap: bool) {
        // A previously queued frame can predate a click, even at the same
        // tick while paused. Retire only orders consumed by the worker.
        if let Some(error) = self.battle.rail_receipts.apply(
            &frame.rail_receipts, &mut self.battle.pending_rail_sites,
        ) {
            self.battle.rail_failure = Some(error);
        }
        self.tick = frame.tick;
        if frame.worker_counts[0] != 0 {
            let _ = self.set_physics_workers(frame.worker_counts[0]);
        }
        if frame.worker_counts[1] != 0 {
            let _ = self.set_navigation_workers(frame.worker_counts[1]);
        }
        if let Some(config) = frame.config {
            self.config = config;
        }
        self.weapon_configured = frame.weapon_configured;
        self.shell = frame.shell;
        self.velocity = frame.velocity;
        self.impact = frame.impact;
        self.impact_tick = frame.impact_tick;
        self.published_impact_pressure = frame.impact_pressure;
        self.published_explosion_or_section_busy = Some(frame.explosion_or_section_busy);
        let bays = self.published_unloading_bays.get_or_insert_with(Vec::new);
        bays.clone_from(&frame.unloading_bays);
        self.removed = frame.removed;
        self.removed_materials = frame.removed_materials;
        self.fire_tick = frame.fire_tick;
        self.player = frame.player;
        self.patrols_running = frame.patrols_running;
        self.attack = frame.attack;
        self.auto_attack = frame.auto_attack;
        self.manual_route = frame.manual_route;
        self.aim = frame.aim;
        if let Some(turret) = frame.turret {
            self.turret = turret;
        }
        if let Some(navigation) = frame.navigation {
            self.navigation = navigation;
        }
        self.collapsed_cells = frame.collapsed_cells;
        self.collapse_work = frame.collapse_work;
        self.coarse_work = frame.coarse_work;
        self.rubble_print_work = frame.rubble_print_work;

        self.world.apply_published_edits_with_chunks(
            &frame.world_edits,
            &frame.world_chunks,
            frame.world_queued,
        );
        frame.world_chunks.clear();

        self.surface_changed.clone_from(&frame.surface_changed);
        if frame.surface_work_empty {
            self.surface_work.clear();
            let _ = frame.surface_full.take();
        } else if let Some(full) = frame.surface_full.take() {
            self.surface_work = full;
        } else {
            for &(p, val) in &frame.surface_deltas {
                match val {
                    Some(w) => {
                        self.surface_work.insert(p, w);
                    }
                    None => {
                        self.surface_work.remove(&p);
                    }
                }
            }
            // Authoritative `surface_work` only drops entries outside `surface_changed`
            // when a cell is dug (`e.mat == 0`) or overwritten during melt/rebake.
            // Skip scanning up to 65K `world_edits` whenever lengths already match;
            // when extra dents remain, prune air cells in O(|surface_work|) first.
            if self.surface_work.len() > frame.surface_work_len && !frame.world_edits.is_empty() {
                if self.surface_work.len() * 4 <= frame.world_edits.len() {
                    self.surface_work.retain(|&p, _| {
                        p[0] >= 0
                            && p[1] >= 0
                            && p[2] >= 0
                            && self.world.solid(p[0] as u32, p[1] as u32, p[2] as u32)
                    });
                }
                if self.surface_work.len() > frame.surface_work_len {
                    for e in &frame.world_edits {
                        if e.mat == 0 {
                            self.surface_work
                                .remove(&[e.x as i32, e.y as i32, e.z as i32]);
                            if self.surface_work.len() <= frame.surface_work_len {
                                break;
                            }
                        }
                    }
                }
            }
        }

        if let Some(gun) = &frame.gun {
            gun.apply_to(&mut self.gun, bootstrap);
        }
        if self.units.len() > frame.units.len() {
            self.units.truncate(frame.units.len());
        }
        // Construct the correct initial hull before applying live dents.
        // Simply replacing the volume later leaves an incorrect original
        // shape, armour template and motion in a newly added roster slot.
        let mut forms = frame.rail.iter().flat_map(|r| &r.custom_bodies).copied().peekable();
        for (i, src) in frame.units.iter().enumerate() {
            let form = forms.next_if(|&(uid,_,_)| uid == i).map(|(_,w,s)| (w,s));
            if let Some(unit) = self.units.get_mut(i) {
                if unit.kind == src.kind && unit.custom_rail_form() == form {
                    src.apply_to(unit, bootstrap);
                    continue;
                }
            }
            let mut u = match form.and_then(|(w,s)| RangeUnit::custom_rail_body(src.kind,w,s)) {
                Some(body) => RangeUnit::with_body(src.kind, src.at, body),
                None => RangeUnit::of_kind(src.kind, src.at),
            };
            src.apply_to(&mut u, true);
            if i == self.units.len() {
                self.units.push(u);
            } else {
                self.units[i] = u;
            }
        }
        self.motion_defaults.clone_from(&frame.motion_defaults);
        self.foundation_source = frame.foundation_source;
        if let (Some((src_u, src_y)), Some(layout)) = (&frame.layout_units, &mut self.layout) {
            layout.units.clone_from(src_u);
            layout.unit_yaws.clone_from(src_y);
        }

        if let Some(phase) = frame.battle_phase {
            self.battle.phase = phase;
        }
        self.battle.autonomous = frame.battle_autonomous;
        self.expedition = frame.expedition;
        self.frontier = frame.frontier;
        self.industry_work.clone_from(&frame.industry_work);
        self.colony_view.clone_from(&frame.colony_view);
        if let Some(ai_tuning) = frame.battle_ai_tuning {
            self.battle.ai.tuning = ai_tuning;
        }
        self.battle.ai.next_tick = frame.battle_ai_next_tick;
        self.battle.wave_held = frame.battle_wave_held;
        self.battle.actors.clone_from(&frame.battle_actors);
        self.battle.rounds.clone_from(&frame.battle_rounds);
        self.battle.impacts.clone_from(&frame.battle_impacts);
        self.battle.traces.clone_from(&frame.battle_traces);
        self.battle.flame_traces.clone_from(&frame.battle_flame_traces);
        self.battle.lasers.clone_from(&frame.battle_lasers);
        self.battle
            .walker_lasers
            .clone_from(&frame.battle_walker_lasers);
        self.battle
            .razlom_lasers
            .clone_from(&frame.battle_razlom_lasers);
        self.battle.lightning.clone_from(&frame.battle_lightning);
        if let Some(cfgs) = frame.battle_configs {
            self.battle.laser_config = cfgs[0];
            self.battle.shell_config = cfgs[1];
            self.battle.kinetic_config = cfgs[2];
            self.battle.bullet_config = cfgs[3];
            self.battle.flame_config = cfgs[4];
            self.battle.canister_config = cfgs[5];
            self.battle.siege_config = cfgs[6];
            self.battle.nuclear_config = cfgs[7];
            self.battle.energy_config = cfgs[8];
            self.battle.anni_config = cfgs[9];
        }
        if !bootstrap {
            // Bump on every applied worker frame (including non-advancing `!done.advanced`
            // frames carrying deferred rail/build/order updates) so cached `UiSnapshot`
            // rosters never stay stale on the same tick.
            self.battle.ui_command_epoch = self.battle.ui_command_epoch.wrapping_add(1);
        }
        let published_waves = self
            .battle
            .published_wave_progress
            .get_or_insert_with(Vec::new);
        published_waves.clone_from(&frame.battle_wave_progress);
        self.battle.fire_trace.clone_from(&frame.battle_fire_trace);
        self.battle.shot_audit.clone_from(&frame.battle_shot_audit);

        std::mem::swap(&mut self.matter.debris.fragments, &mut frame.fragments);
        self.matter.debris.corpses.clone_from(&frame.corpses);
        self.matter.debris.set_published_replica_state(
            frame.debris_render_seq,
            Some(frame.debris_counts),
            &frame.chunk_slots,
        );
        let (
            removed,
            spent_mj,
            motion_mj,
            body_motion_mj,
            body_removed,
            wakeups,
            dusted,
            settled_query_words,
            settled_queries,
        ) = frame.debris_scalars;
        self.matter.debris.removed = removed;
        self.matter.debris.spent_mj = spent_mj;
        self.matter.debris.motion_mj = motion_mj;
        self.matter.debris.body_motion_mj = body_motion_mj;
        self.matter.debris.body_removed = body_removed;
        self.matter.debris.wakeups = wakeups;
        self.matter.debris.dusted = dusted;
        self.matter.debris.settled_query_words = settled_query_words;
        self.matter.debris.settled_queries = settled_queries;

        self.matter.admission = frame.matter_admission;
        self.matter.fragment_box = frame.matter_fragment_box;
        {
            let ec = &frame.matter_economy;
            if let Some(mats) = &ec.mats {
                self.matter.economy.mats.clone_from(mats);
            }
            self.matter.economy.ground = ec.ground;
            self.matter.economy.banks.clone_from(&ec.banks);
            self.matter.economy.sites.clone_from(&ec.sites);
            self.matter.economy.mined = ec.totals[0];
            self.matter.economy.delivered = ec.totals[1];
            self.matter.economy.spent = ec.totals[2];
            self.matter.economy.reclaimed = ec.totals[3];
            self.matter.economy.built = ec.totals[4];
            self.matter.economy.produced = ec.totals[5];
            self.matter.economy.ledger.apply_published_sparse(
                ec.ledger_len,
                ec.ledger_sunk,
                ec.ledger_initial,
                &ec.sparse_containers,
            );
        }
        if let Some(tuning) = frame.matter_tuning {
            self.matter.tuning = tuning;
        }
        self.matter.remaining_mj = frame.matter_energy_mj[0];
        self.matter.supplied_mj = frame.matter_energy_mj[1];
        self.matter.spent_mj = frame.matter_energy_mj[2];
        self.matter.bodies.clone_from(&frame.matter_bodies);
        self.matter
            .body_quanta
            .clone_from(&frame.matter_body_quanta);
        self.matter
            .body_masses
            .clone_from(&frame.matter_body_masses);
        self.matter.published_felling_pending = Some(frame.matter_felling_pending);
        let visual_key = (frame.cached_epoch, frame.tick);
        let fresh_visual_tick =
            !bootstrap && self.matter.last_published_visual_key != Some(visual_key);
        self.matter.last_published_visual_key = Some(visual_key);
        if fresh_visual_tick {
            for &item in &frame.matter_pulverized_visual {
                if self.matter.pulverized_visual.len() >= 512 {
                    break;
                }
                self.matter.pulverized_visual.push(item);
            }
        }

        self.kinetic.published_pending = Some(frame.kinetic_pending);
        self.kinetic.stats = frame.kinetic_stats.0;
        self.kinetic.direct_stats = frame.kinetic_stats.1;

        self.shields.clone_from(&frame.shields);
        self.shield_hits.clone_from(&frame.shield_hits);
        // A checkout/checkin can leave a complete but obsolete rail network
        // in the read replica. Its container IDs belong to the previous
        // ledger. After publication only the frame owns the train mapping.
        if self.is_replica() {
            self.rails = None;
        }
        self.published_rail.clone_from(&frame.rail);
        if let Some(s) = &frame.streams {
            self.streams.clone_from(s);
        }
        if let Some(c) = &frame.combustion {
            self.combustion.clone_from(c);
        }
        if let Some(hx) = &frame.heat_exchange {
            self.heat_exchange.clone_from(hx);
        }
        if let Some(th) = &frame.thermals {
            self.thermals.clone_from(th);
        }

        let mut burned_visual = std::mem::take(&mut self.heat.burned_visual);
        if frame.heat_idle {
            if self.heat.hot() != 0 {
                self.heat = Heat::default();
            }
            self.heat.ignited.clear();
            self.heat.burned.clear();
            self.heat.melting.clear();
            self.heat.burned_total = frame.heat_totals.0;
            self.heat.burned_by_material = frame.heat_totals.1;
            self.heat.melted_total = frame.heat_totals.2;
            self.heat.capped_heat = frame.heat_totals.3;
        } else {
            self.heat.clone_from(&frame.heat);
        }
        if fresh_visual_tick {
            for &p in &frame.heat_burned_visual {
                if burned_visual.len() >= 256 {
                    break;
                }
                burned_visual.push(p);
            }
        } else {
            self.heat.burned.clear();
        }
        self.heat.burned_visual = burned_visual;

        if let Some(b) = &frame.bodies {
            self.bodies.clone_from(b);
        }
        frame.mining.apply_to(&mut self.mining);
        self.economic_power.clone_from(&frame.economic_power);
        self.build_plans.clone_from(&frame.build_plans);
        self.spawned.clone_from(&frame.spawned);

        if frame.water_idle {
            if !self.water.is_empty() || self.water.has_state() || self.water.revision() != 0 {
                self.water = water::Water::for_layout(self.layout.as_ref());
            }
            self.water.vapor_events.clear();
            self.water.wet_changed.clear();
        } else if let Some(w) = &mut frame.water {
            // Export already cloned the authoritative grid, queues and events.
            // No water state is retained by revision across exports.
            std::mem::swap(&mut self.water, w);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blast::read_model::{
        geometry::{Cursor, Sampling, View as GeometryView},
        Inspection, View as RosterView,
    };
    use modding::range::RangeLayout;
    use std::num::NonZeroUsize;

    fn small_battle_arena() -> BlastRange {
        let config =
            ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.battle = true;
        layout.size = [640, 192, 640];
        layout.blocks.clear();
        layout.shields.clear();
        layout.course = None;
        layout.clear_min = [64, 64];
        layout.clear_max = [600, 600];
        layout.units = vec![
            modding::range::RangeUnitDef {
                weapon: None,
                kind: RangeUnitKind::Tank,
                at: [200, 16, 300],
                allied: true,
            },
            modding::range::RangeUnitDef {
                weapon: None,
                kind: RangeUnitKind::Artillery,
                at: [180, 16, 360],
                allied: true,
            },
            modding::range::RangeUnitDef {
                weapon: None,
                kind: RangeUnitKind::Tank,
                at: [420, 16, 300],
                allied: false,
            },
            modding::range::RangeUnitDef {
                weapon: None,
                kind: RangeUnitKind::Strider,
                at: [430, 16, 360],
                allied: false,
            },
        ];
        BlastRange::with_layout(config, layout).unwrap()
    }

    #[test]
    fn rail_sandbox_worker_checkin_keeps_receipt_cursor_without_replaying_orders() {
        use crate::blast::battle::commands::{Command, Outcome};

        let config =
            ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.size = [640, 128, 640];
        layout.ground_level = 16;
        layout.clear_min = [16, 16];
        layout.clear_max = [624, 624];
        layout.blocks.clear();
        layout.shields.clear();
        layout.course = None;
        layout.battle = true;
        layout.endless_battle = true;
        layout.economy = Some(modding::range_economy::RangeEconomy::stock());
        layout.units = [true, false].into_iter().map(|allied| RangeUnitDef {
            kind: RangeUnitKind::Base,
            allied,
            at: if allied { [100, 16, 100] } else { [540, 16, 540] },
            weapon: None,
        }).collect();
        let mut client = BlastRange::with_layout(config, layout).unwrap();
        client.start_battle().unwrap();
        let kind = RangeUnitKind::RailWagon;
        let at = [320, 16, 320];
        let order = Command::PlaceSandboxUnit { kind, allied: true, at, yaw: 0 };
        // A real rejection in the exclusive world, before there is a track.
        assert_eq!(client.execute_command(order), Outcome::Rejected);
        client.add_prebuilt_rail_for_test(&[[100, 16, 320], [540, 16, 320]], 1, true).unwrap();
        let before = client.state_hash();
        let mut worker = client.fork_for_worker().unwrap();
        assert_eq!(worker.state_hash(), before);
        worker.enable_client_outbox(false);
        client.resume_client_replica(1);
        assert!(client.take_client_outbox().is_empty());

        // Even an identical order in the pre-click frame cannot settle this
        // new request. Paused publication does not advance the tick.
        let mut frame = PublishedSimFrame::new();
        worker.export_published_frame_for_epoch(1, &mut frame);
        assert_eq!(client.execute_command(order), Outcome::Applied);
        let sent = client.take_client_outbox();
        assert_eq!(sent.len(), 1);
        client.apply_published_frame(&mut frame);
        assert_eq!(client.battle.pending_rail_sites.len(), 1);
        assert_eq!(client.rail_placement_failure(), None);
        assert!(client.take_client_outbox().is_empty());

        // A newly occupied berth rejects the second order. Without the
        // handoff the worker emits sequence 1 again and the site stays stuck.
        worker.place_sandbox_unit(RangeUnitKind::RailLoader, true, at, 0).unwrap();
        assert_eq!(worker.execute_command(sent[0]), Outcome::Rejected);
        worker.export_published_frame_for_epoch(1, &mut frame);
        client.apply_published_frame(&mut frame);
        assert!(client.battle.pending_rail_sites.is_empty());
        let failure = client.rail_placement_failure().expect("new rejection");
        assert_eq!((failure.0, failure.1), (2, kind));
        assert!(client.take_client_outbox().is_empty());
        worker.export_published_frame_for_epoch(1, &mut frame);
        client.apply_published_frame(&mut frame);
        assert_eq!(client.rail_placement_failure(), Some(failure));
    }

    #[test]
    fn published_water_moves_once_and_reused_frames_get_fresh_events() {
        let mut worker = small_battle_arena();
        let p = [240, 44, 245];
        assert!(worker.water.edit_volume(p, true));
        let mut reader = worker.build_replica().unwrap();
        let full = worker.water.tuning.units_per_voxel;
        assert_eq!(reader.water.amount(p), full);
        let mut frame = PublishedSimFrame::new();
        for (epoch, fill) in [(1, false), (1, true), (2, false)] {
            assert!(worker.water.edit_volume(p, fill));
            worker.water.vapor_events = vec![(p, epoch as u32)];
            let old = reader.water.amount(p);
            worker.export_published_frame_for_epoch(epoch, &mut frame);
            let events = frame.water.as_ref().unwrap().vapor_events.as_ptr();
            reader.apply_published_frame(&mut frame);
            assert_eq!(reader.water.vapor_events.as_ptr(), events);
            assert_eq!(reader.water.vapor_events, worker.water.vapor_events);
            assert_eq!(reader.water.amount(p), if fill { full } else { 0 });
            assert_eq!(reader.water.revision(), worker.water.revision());
            assert_eq!(frame.water.as_ref().unwrap().amount(p), old);
        }
        assert!(reader.water.is_empty() && !reader.water.has_state());
        assert_ne!(reader.water.revision(), 0);
        worker.water = water::Water::new();
        worker.export_published_frame_for_epoch(2, &mut frame);
        reader.apply_published_frame(&mut frame);
        assert!(reader.water.is_empty());
        assert_eq!(reader.water.revision(), worker.water.revision());
        assert!(reader.water.vapor_events.is_empty());
    }

    #[test]
    fn published_frame_keeps_first_step_pressure_without_copying_the_wave() {
        let mut worker = small_battle_arena();
        worker.start_free_control().unwrap();
        let mut replica = worker.build_replica().unwrap();
        let mut frame = PublishedSimFrame::new();
        assert_eq!(replica.impact_pressure(), None);
        let config = worker.config;
        assert!(worker.scenario_charge([200, 26, 300], 3500));
        let pressure = config.at_power(3500).energy;
        assert_eq!(worker.impact_pressure(), Some(pressure));
        for expected in [Some(pressure), None] {
            worker.step();
            let hash = worker.state_hash();
            worker.export_published_frame(&mut frame);
            replica.apply_published_frame(&mut frame);
            assert_eq!(worker.config.energy, config.energy);
            assert_eq!(worker.impact_pressure(), expected);
            assert_eq!(replica.impact_pressure(), expected);
            assert!(replica.explosion.is_none());
            assert_eq!(worker.state_hash(), hash);
        }
    }

    #[test]
    fn published_frame_keeps_read_models_terrain_and_chunk_allocations_in_sync() {
        let mut replica = small_battle_arena();
        replica.set_ai_vs_ai(true);
        replica.start_battle().unwrap();
        let mut worker = replica.fork_for_worker().unwrap();
        assert_eq!(worker.state_hash(), replica.state_hash());

        replica.set_replica_mode(true);
        replica.enable_client_outbox(true);

        let mut frame_a = PublishedSimFrame::new();
        let mut frame_b = PublishedSimFrame::new();
        let sampling = Sampling {
            stride: NonZeroUsize::new(1).unwrap(),
            per_unit: 8,
        };

        for step in 0..80 {
            worker.step();
            let f = if step % 2 == 0 {
                &mut frame_a
            } else {
                &mut frame_b
            };
            worker.export_published_frame(f);
            replica.apply_published_frame(f);

            assert_eq!(replica.tick, worker.tick);
            assert_eq!(replica.world.edits(), worker.world.edits());
            assert_eq!(replica.world.queued(), worker.world.queued());
            assert_eq!(replica.surface_work, worker.surface_work);
            assert_eq!(replica.surface_changed, worker.surface_changed);
            assert_eq!(
                RosterView::new(&replica, 1),
                RosterView::new(&worker, 1),
                "RosterView diverged at step {step}"
            );
            assert_eq!(
                Inspection::new(&replica, 1),
                Inspection::new(&worker, 1),
                "Inspection diverged at step {step}"
            );
            let mut geo_rep = GeometryView::default();
            let mut geo_wrk = GeometryView::default();
            geo_rep.update(
                &replica,
                1,
                Cursor {
                    generation: 1,
                    counts: &[],
                },
                sampling,
            );
            geo_wrk.update(
                &worker,
                1,
                Cursor {
                    generation: 1,
                    counts: &[],
                },
                sampling,
            );
            assert_eq!(geo_rep, geo_wrk, "GeometryView diverged at step {step}");
            assert_eq!(
                replica.battle.wave_progress().collect::<Vec<_>>(),
                worker.battle.wave_progress().collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn client_outbox_routes_new_upgrade_and_quota_commands_without_continuations() {
        let mut replica = small_battle_arena();
        replica.set_replica_mode(true);
        replica.enable_client_outbox(true);

        let _ = replica.upgrade_kil(0);
        let _ = replica.upgrade_crawler_drones(0);
        let _ = replica.set_construction_quota(0, 2);
        let commands = replica.take_client_outbox();
        assert_eq!(commands.len(), 3);
        for cmd in commands {
            let mut b = fx::blob::Blob::new();
            battle::commands::runtime::save_recorded_command(&mut b, cmd);
            let (decoded, used) =
                battle::commands::runtime::read_recorded_command(&b.v).expect("roundtrip");
            assert_eq!(used, b.v.len());
            assert_eq!(decoded, cmd);
        }
    }

    #[test]
    fn short_upgrade_batches_and_sandbox_placement_roundtrip_checkpoint_and_replica() {
        use crate::blast::battle::commands::{
            runtime::{CommandRuntime, DecodeLimits, Envelope, Limits},
            Command,
        };

        let worker_world = small_battle_arena();
        let limits = Limits {
            retained: 32,
            producers: 1,
            per_tick: 16,
        };
        let mut rt = CommandRuntime::new(worker_world, 1, limits).unwrap();
        // Submit 9 short 58-byte upgrade commands + 1 PlaceSandboxUnit and verify wire roundtrip.
        for seq in 0..9u64 {
            let cmd = if seq % 2 == 0 {
                Command::UpgradeKil { actor: 0 }
            } else {
                Command::UpgradeCrawlerDrones { actor: 1 }
            };
            rt.submit(Envelope {
                epoch: 1,
                producer: 0,
                sequence: seq,
                requested_tick: 0,
                command: cmd,
            })
            .unwrap();
        }
        rt.submit(Envelope {
            epoch: 1,
            producer: 0,
            sequence: 9,
            requested_tick: 0,
            command: Command::PlaceSandboxUnit {
                kind: RangeUnitKind::Crawler,
                allied: true,
                at: [260, 16, 300],
                yaw: 1,
            },
        })
        .unwrap();

        let bytes = rt.checkpoint().to_bytes();
        let decode_limits = DecodeLimits {
            file_bytes: 64 * 1024 * 1024,
            snapshot: SnapshotLimits::DEFAULT,
            runtime: limits,
            plan_decisions: 128,
        };
        let decoded =
            crate::blast::battle::commands::runtime::Checkpoint::decode(&bytes, decode_limits)
                .expect("9 short upgrade commands + sandbox placement must pass wire preflight");
        let mut restored =
            CommandRuntime::restore_checkpoint(rt.world().config, decoded).expect("restore");
        assert_eq!(restored.state_hash(), rt.state_hash());

        let mut replica = rt.world().build_replica().unwrap();
        assert!(CommandRuntime::new(rt.world().build_replica().unwrap(), 2, limits).is_err());

        // Step authoritative runtime so sandbox placement executes, publish to replica,
        // and verify per-unit motion_defaults + body_quanta stay roster-aligned.
        restored.step().unwrap();
        let mut frame = PublishedSimFrame::new();
        restored
            .world()
            .export_published_frame_for_epoch(1, &mut frame);
        replica.apply_published_frame(&mut frame);
        assert_eq!(replica.units.len(), restored.world().units.len());
        assert_eq!(
            replica.motion_defaults.len(),
            restored.world().motion_defaults.len()
        );
        assert_eq!(
            replica.matter.body_quanta.len(),
            restored.world().matter.body_quanta.len()
        );
    }

    #[test]
    fn published_frame_prunes_dug_and_refilled_surface_work_without_full_edit_churn() {
        let mut worker = small_battle_arena();
        let mut replica = worker.build_replica().unwrap();
        let mut frame = PublishedSimFrame::new();

        // Seed 3 dented solid ground cells on worker and sync via initial epoch seed.
        let p_keep = [120, 14, 120];
        let p_dig = [121, 14, 120];
        let p_dig_refill = [122, 14, 120];
        for p in [p_keep, p_dig, p_dig_refill] {
            assert!(worker.world.solid(p[0] as u32, p[1] as u32, p[2] as u32));
            worker.surface_work.insert(p, 420);
        }
        worker.export_published_frame_for_epoch(1, &mut frame);
        replica.apply_published_frame(&mut frame);
        assert_eq!(replica.surface_work, worker.surface_work);

        // Next tick: dig p_dig, dig-then-refill p_dig_refill, plus many unrelated digs
        // so |surface_work| * 4 <= |world_edits| exercises both fast retain and dig-refill fallback.
        worker.surface_changed.clear();
        worker.world.queue_dig(p_dig[0] as u32, p_dig[1] as u32, p_dig[2] as u32);
        worker
            .world
            .queue_dig(p_dig_refill[0] as u32, p_dig_refill[1] as u32, p_dig_refill[2] as u32);
        worker.world.queue_edit(Edit::put(
            p_dig_refill[0] as u32,
            p_dig_refill[1] as u32,
            p_dig_refill[2] as u32,
            2,
        ));
        for dx in 0..32u32 {
            worker.world.queue_dig(150 + dx, 14, 150);
        }
        worker.world.flush();
        for e in worker.world.edits() {
            if e.mat == 0 {
                worker
                    .surface_work
                    .remove(&[e.x as i32, e.y as i32, e.z as i32]);
            }
        }
        worker.tick += 1;

        worker.export_published_frame_for_epoch(1, &mut frame);
        assert!(
            !frame.world_chunks.is_empty(),
            "published frame must carry pre-built Arc<Paletted> chunks for edited chunks"
        );
        replica.apply_published_frame(&mut frame);
        assert!(
            frame.world_chunks.is_empty(),
            "published frame releases temporary Arc<Paletted> handles after apply"
        );
        assert_eq!(replica.surface_work, worker.surface_work);
        assert_eq!(replica.surface_work.len(), 1);
        assert_eq!(replica.surface_work.get(&p_keep), Some(&420));
        assert_eq!(replica.world.bits(), worker.world.bits());
        assert_eq!(
            replica
                .world
                .material(p_dig_refill[0] as u32, p_dig_refill[1] as u32, p_dig_refill[2] as u32),
            2
        );
    }
}
