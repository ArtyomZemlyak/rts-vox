//! Rooted surface transport. The graph owns paths. The matter ledger owns
//! mass. Conditional edits compete in the same queue as mining and explosions.
//! Only an actual removal can introduce a packet into the network.
use super::mycelium::{Config, Network};
use super::symbiosis::Assaults;
use super::{BlastRange, SceneInit};
use crate::matter::{ContainerId, Kind, Sink};
use fx::blob::{Blob, Scan};
use modding::range_colony::Seed;
use voxel::world::{COLONY_DIG_PREFIX, RESERVED_BY_MASK};
use voxel::{Edit, World};

use super::mycelium::{Cell, Node};

#[path = "range_colony_guidance.rs"]
mod guidance;

/// A read-only projection of the completed tick. Never used to restore a game.
#[derive(Clone, Debug)]
pub struct ColonyView {
    pub root: Cell,
    pub nodes: Vec<Node>,
    /// (cut face, raw material), sorted nearby surface deposits.
    pub sources: Vec<(Cell, u16)>,
    /// (position on strand, raw material, amount) for visible in-transit pulses.
    pub cargo: Vec<(Cell, u16, u64)>,
    pub delivered: u64,
    pub mined: u64,
    pub tick: u32,
    pub attacks: Vec<ContactView>,
}

#[derive(Clone, Debug)]
pub struct ContactView {
    pub unit: usize,
    pub anchor: Cell,
    pub kind: AttackKind,
    pub progress: u16,
    pub captured: bool,
    /// World-space centreline of an actual path over armour, in 100 mm world cells.
    pub surface: Vec<Cell>,
    /// Centreline of the path through the body. Show only exposed parts in normal view.
    pub bore: Vec<Cell>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AttackKind {
    Bind,
    Bore,
    Seize,
}

/// One accepted terrain-to-tissue transfer on the authoritative simulation.
/// The queue index and carrier slot identify this tick only. Both may be reused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColonyPickup {
    pub tick: u32,
    pub source: Cell,
    pub material: u16,
    pub amount: u64,
    pub carrier: u32,
    pub packet_index: usize,
}

impl super::BlastRange {
    /// Diagnostic event, like World::completed. Never persist it or use it as an order.
    pub fn colony_pickup(&self) -> Option<ColonyPickup> {
        self.colony.as_ref()?.pickup.filter(|event| event.tick == self.tick)
    }

    pub fn colony_view(&self) -> Option<&ColonyView> {
        self.colony_view.as_deref()
    }
}

pub(super) const TAG: u32 = u32::from_le_bytes(*b"MYC1");
const MAX_FACES: usize = 256;

pub(super) struct Colony {
    net: Network,
    pipe: ContainerId,
    faces: Vec<Cell>,
    // Derived layout acceleration only. Never a list of known sources.
    hints: Vec<usize>,
    scan: u32,
    mined: u64,
    pub(super) delivered: u64,
    lost: u64,
    assaults: Assaults,
    // Cleared at each drain and on load. Excluded from snapshots and state hashes.
    pickup: Option<ColonyPickup>,
}

fn settings(s: Seed) -> Config {
    Config {
        max_nodes: s.max_nodes,
        search_budget: s.search_budget,
        growth_budget: s.growth_budget,
        packet_limit: s.packet_limit,
        hops_per_tick: s.hops_per_tick,
        reinforcement: s.reinforcement,
        decay: s.decay,
    }
}

fn mineral(mat: u16) -> bool {
    matches!(mat, 17..=19)
}
fn inside(world: &World, [x, y, z]: Cell) -> bool {
    x > 0
        && y > 0
        && z > 0
        && world.inside(x as u32, y as u32, z as u32)
        && !world.on_frame(x as u32, y as u32, z as u32)
}
fn raw(world: &World, [x, y, z]: Cell) -> u16 {
    world.material(x as u32, y as u32, z as u32)
}
fn in_reach(s: Seed, p: Cell) -> bool {
    let [a, b, c] = std::array::from_fn(|i| i64::from(s.root[i]) - i64::from(p[i]));
    a * a + b * b + c * c <= i64::from(s.reach).pow(2)
}
fn face(world: &World, seed: Seed, p: Cell) -> bool {
    inside(world, p)
        && in_reach(seed, p)
        && mineral(raw(world, p))
        && !world.solid(p[0] as u32, p[1] as u32 + 1, p[2] as u32)
}
fn grid(seed: Seed) -> u32 {
    seed.reach * 2 + 1
}
fn pipe_cap(seed: Seed) -> u64 {
    u64::from(seed.packet_limit) * u64::from(modding::MAX_DENSITY)
}
fn queued(e: &Edit) -> bool {
    e.by & RESERVED_BY_MASK == COLONY_DIG_PREFIX
}
fn cell(e: &Edit) -> Cell {
    [e.x as i32, e.y as i32, e.z as i32]
}

// One shared allowance per pass, independent of the number and volume of
// intersecting lenses. Test a chord on the near edge, then one farther in.
// Both the sampled cell and its open top must fit the local sphere.
const EDGE_PROBES: usize = MAX_FACES.isqrt();

fn edge_probe(
    b: &modding::range::RangeBlock,
    at: Cell,
    radius: u32,
    phase: usize,
) -> Option<Cell> {
    let axis = if phase % 2 == 0 { 0 } else { 2 };
    let cross = 2 - axis;
    let mut p = std::array::from_fn(|a| at[a].clamp(b.min[a], b.max[a] - 1));
    p[1] = if phase / 16 % 2 == 0 {
        b.max[1] - 1
    } else {
        (at[1] - 1).clamp(b.min[1], b.max[1] - 1)
    };
    let dy = p[1].abs_diff(at[1]).max((p[1] + 1).abs_diff(at[1]));
    if dy > radius {
        return None;
    }
    let room = radius * radius - dy * dy;
    let span = |a: usize, off: u32| {
        let r = room.checked_sub(off * off)?.isqrt() as i32;
        let lo = b.min[a].max(at[a] - r);
        let hi = (b.max[a] - 1).min(at[a] + r);
        (lo <= hi).then_some((lo, hi))
    };
    if phase / 8 % 2 != 0 {
        let (lo, hi) = span(cross, p[axis].abs_diff(at[axis]))?;
        p[cross] = lo + (hi - lo) / 2;
    }
    let (lo, hi) = span(axis, p[cross].abs_diff(at[cross]))?;
    p[axis] = match phase / 2 % 4 {
        0 => lo,
        1 => hi,
        2 => lo + (hi - lo) / 4,
        _ => hi - (hi - lo) / 4,
    };
    Some(p)
}

impl Colony {
    fn consider(&mut self, world: &World, seed: Seed, p: Cell) {
        if face(world, seed, p) {
            self.remember(seed, p);
        }
    }

    fn remember(&mut self, seed: Seed, p: Cell) {
        if self.faces.contains(&p) {
            return;
        }
        if self.faces.len() < MAX_FACES {
            self.faces.push(p);
            return;
        }
        // Keep sampling when the shortlist fills. Split the reachable square
        // into at most MAX_FACES bins; prefer the underrepresented ones.
        // Evict the latest sample from the densest eligible bin. Its earliest
        // representative and the actual goals of all live fronts survive.
        const AXIS: usize = MAX_FACES.isqrt();
        let width = grid(seed).div_ceil(AXIS as u32);
        let bin = |at: Cell| {
            let axis = |i: usize| (at[i] + seed.reach as i32 - seed.root[i]) as u32 / width;
            axis(2) as usize * AXIS + axis(0) as usize
        };
        let mut counts = [0_u16; MAX_FACES];
        for &at in &self.faces {
            counts[bin(at)] += 1;
        }
        let own = counts[bin(p)];
        if let Some((i, _)) = self
            .faces
            .iter()
            .enumerate()
            .filter(|&(_, &at)| counts[bin(at)] > own + 1 && !self.net.seeking(at))
            .max_by_key(|&(_, &at)| counts[bin(at)])
        {
            self.faces[i] = p;
        }
    }

    fn index_layout(&mut self, sim: &BlastRange) {
        if let Some(map) = sim.layout.as_ref() {
            self.hints = map
                .blocks
                .iter()
                .enumerate()
                .filter(|(_, b)| mineral(b.material))
                .map(|(i, _)| i)
                .collect();
        }
    }

    // The authored solid boxes are cheap spatial hints. The live world always
    // decides whether the sample actually exposes a deposit, including cuts
    // and higher-priority overlays. No authored paths or target waypoints.
    fn exposed(&mut self, sim: &BlastRange, seed: Seed) {
        let Some(map) = sim.layout.as_ref() else {
            return;
        };
        if self.net.field_reach().is_some() {
            let sensors = self.net.sensors();
            let len = self.hints.len();
            let mut misses = Vec::new();
            for k in 0..len.min(MAX_FACES) {
                let i = self.hints[((sim.tick as usize).wrapping_mul(MAX_FACES) + k) % len];
                let b = &map.blocks[i];
                let mut edge = None;
                let mut slack = 0;
                let candidate = sensors.iter().find_map(|s| {
                    let nearest = std::array::from_fn(|a| s.at[a].clamp(b.min[a], b.max[a] - 1));
                    if !s.contains(nearest) {
                        return None;
                    }
                    let spare = s.radius * s.radius
                        - (0..3).map(|a| nearest[a].abs_diff(s.at[a]).pow(2)).sum::<u32>();
                    if edge.is_none() || spare > slack {
                        slack = spare;
                        edge = Some(*s);
                    }
                    let p = map.block_top_within(b, s.at[0], s.at[2], |x, z| {
                        s.contains([x, nearest[1], z])
                    })?;
                    (s.contains(p) && s.contains([p[0], p[1] + 1, p[2]])).then_some(p)
                });
                if let Some(p) = candidate.filter(|&p| face(&sim.world, seed, p)) {
                    self.remember(seed, p);
                } else if let Some(s) = edge {
                    misses.push(Some((b, s)));
                }
            }
            // An inward ray can miss an exposed tangential lobe. Rotate a
            // bounded sweep across rejected boxes, including depleted ones.
            if !misses.is_empty() {
                let n = misses.len();
                for j in 0..EDGE_PROBES {
                    let turn = (sim.tick as u64 * EDGE_PROBES as u64 + j as u64) % (n as u64 * 32);
                    let slot = &mut misses[turn as usize % n];
                    let Some((b, s)) = *slot else {
                        continue;
                    };
                    let Some(p) = edge_probe(b, s.at, s.radius, turn as usize / n) else {
                        continue;
                    };
                    if s.contains(p)
                        && s.contains([p[0], p[1] + 1, p[2]])
                        && face(&sim.world, seed, p)
                    {
                        self.remember(seed, p);
                        *slot = None;
                    }
                }
            }
            return;
        }
        for b in &map.blocks {
            if !mineral(b.material) {
                continue;
            }
            let p = map.block_top_toward(b, seed.root[0], seed.root[2]);
            self.consider(&sim.world, seed, p);
        }
    }

    // Amortize discovery of edits and exposed geological strata. The stride
    // is prime and larger than any allowed side, so every column is visited.
    fn discover(&mut self, w: &World, seed: Seed) {
        self.faces.retain(|&p| face(w, seed, p));
        let n = grid(seed);
        if self.net.field_reach().is_some() {
            let sensors = self.net.sensors();
            if sensors.is_empty() {
                return;
            }
            // Look around moving tips as well as directly under them. This
            // also sees generated deposits and subsequent edits absent from
            // the authored index. The saved cursor gives every tip a turn.
            for k in 0..32 {
                let s = sensors[self.scan as usize % sensors.len()];
                let width = 2 * s.radius + 1;
                let offset = self.scan / sensors.len() as u32;
                self.scan = (self.scan + 4099) % (n * n);
                let [x, y, z] = s.at;
                let p = if k % 2 == 0 {
                    let [dx, dz] = [[1, 0], [0, 1], [-1, 0], [0, -1]][offset as usize % 4];
                    [x + dx, y - 1, z + dz]
                } else {
                    let x = x + (offset % width) as i32 - s.radius as i32;
                    let z = z + ((offset / width) % width) as i32 - s.radius as i32;
                    if !inside(w, [x, y, z]) || !s.contains([x, y, z]) {
                        continue;
                    }
                    [x, w.column_ceiling(x as u32, z as u32) as i32 - 1, z]
                };
                if s.contains(p) && s.contains([p[0], p[1] + 1, p[2]]) {
                    self.consider(w, seed, p);
                }
            }
            return;
        }
        for _ in 0..32 {
            let x = seed.root[0] + (self.scan % n) as i32 - seed.reach as i32;
            let z = seed.root[2] + (self.scan / n) as i32 - seed.reach as i32;
            self.scan = (self.scan + 4099) % (n * n);
            if !inside(w, [x, seed.root[1], z]) {
                continue;
            }
            let top = w.column_ceiling(x as u32, z as u32) as i32;
            self.consider(w, seed, [x, top - 1, z]);
        }
    }

    fn uncover(&mut self, w: &World, seed: Seed, p: Cell) {
        self.faces.retain(|&q| q != p);
        let [x, y, z] = p;
        for q in [
            [x, y - 1, z],
            [x - 1, y, z],
            [x + 1, y, z],
            [x, y, z - 1],
            [x, y, z + 1],
        ] {
            self.consider(w, seed, q);
        }
    }

    pub(super) fn save(&self, b: &mut Blob) {
        b.u32(TAG);
        b.u32(self.pipe);
        b.u32(self.scan);
        b.u64(self.mined);
        b.u64(self.delivered);
        b.u64(self.lost);
        b.u32(self.faces.len() as u32);
        for p in &self.faces {
            for &v in p {
                b.i32(v);
            }
        }
        self.net.save(b);
        self.assaults.save(b);
    }

    pub(super) fn read(s: &mut Scan<'_>) -> Option<Box<Self>> {
        let pipe = s.u32();
        let scan = s.u32();
        let mined = s.u64();
        let delivered = s.u64();
        let lost = s.u64();
        let count = s.u32() as usize;
        if count > MAX_FACES {
            return None;
        }
        let mut faces = Vec::with_capacity(count);
        for _ in 0..count {
            let p = [s.i32(), s.i32(), s.i32()];
            if faces.contains(&p) {
                return None;
            }
            faces.push(p);
        }
        let net = Network::load(s)?;
        let assaults = Assaults::load(s)?;
        s.ok().then(|| {
            Box::new(Self {
                net,
                pipe,
                faces,
                hints: Vec::new(),
                scan,
                mined,
                delivered,
                lost,
                assaults,
                pickup: None,
            })
        })
    }

    fn destroy_lost_cargo(&mut self, sim: &mut BlastRange) {
        while let Some((_, _, amount)) = self.net.take_stranded() {
            let removed = sim
                .matter
                .economy
                .ledger
                .sink(self.pipe, amount, Sink::ContainerBreach);
            debug_assert_eq!(removed, amount);
            self.lost += removed;
        }
    }
}

impl Colony {
    pub(super) fn pipeline(&self) -> ContainerId {
        self.pipe
    }
}

impl BlastRange {
    pub(super) fn init_colony(&mut self, init: SceneInit) -> Result<(), String> {
        let Some(map) = self.layout.as_ref() else {
            return Ok(());
        };
        let Some(seed) = map.colony else {
            return Ok(());
        };
        seed.validate(map)?;
        let [x, y, z] = seed.root.map(|v| v as u32);
        if init == SceneInit::Layout
            && (self.world.solid(x, y, z) || !self.world.solid(x, y - 1, z))
        {
            return Err("colony root needs air over a solid surface".into());
        }
        let net = if seed.surveyed {
            Network::new(seed.root, settings(seed))
        } else if let Some(g) = seed.growth {
            Network::foraging_with_growth(seed.root, settings(seed), seed.reach, g)
        } else {
            Network::foraging(seed.root, settings(seed), seed.reach)
        }
        .ok_or("invalid colony network")?;
        let pipe = self
            .matter
            .economy
            .ledger
            .create(Kind::Pipeline, 0, pipe_cap(seed));
        let mut assaults = Assaults::default();
        assaults.configure(seed.step_ticks, seed.seize_ticks);
        let mut c = Box::new(Colony {
            net,
            pipe,
            faces: Vec::new(),
            hints: Vec::new(),
            scan: 0,
            mined: 0,
            delivered: 0,
            lost: 0,
            assaults,
            pickup: None,
        });
        if init == SceneInit::Layout {
            c.index_layout(self);
            c.exposed(self, seed);
        }
        self.colony = Some(c);
        if init == SceneInit::Layout {
            self.publish_colony(self.tick);
        }
        Ok(())
    }

    pub(super) fn restore_colony(&mut self, saved: Option<Box<Colony>>) -> Option<()> {
        // Unlike a scheduled dig this is one bounded, world-to-body transfer
        // per step (ADR-431). It may never cross a committed tick boundary.
        if self
            .world
            .queued_edits()
            .chain(self.world.transfers())
            .any(queued)
        {
            return None;
        }
        // Rally on a Base belongs exclusively to a foraging faction.
        // A later kill may leave a saved order on the former controller.
        if !self.valid_colony_orders() {
            return None;
        }
        // A switched round is only possible for a capturable unit now
        // owned by a colony that can seize it. Old unmarked saves retain
        // their historical interpretation, including on unrelated maps.
        let capture_side = self
            .layout
            .as_ref()
            .and_then(|m| m.colony)
            .filter(|seed| {
                use modding::range_colony::Attack;
                matches!(seed.attack, Attack::Seize | Attack::Mixed)
            })
            .map(|seed| seed.allied);
        for shot in &self.battle.rounds {
            if shot.switched
                && (capture_side != Some(self.allied(shot.owner))
                    || !super::symbiosis::eligible(self.units.get(shot.owner)?.kind))
            {
                return None;
            }
        }
        let Some(mut c) = saved else {
            return self.colony.is_none().then_some(());
        };
        if c.net.pending().is_some() {
            return None;
        }
        let seed = self.layout.as_ref()?.colony?;
        let expected = self.colony.as_ref()?;
        if c.pipe != expected.pipe
            || c.net.root() != seed.root
            || c.net.config() != settings(seed)
            // Implicit profiles are frozen in the network at creation. An
            // explicitly authored profile is also part of the map contract.
            || seed.growth.is_some_and(|g| Some(g) != c.net.growth_profile())
            || c.net.field_reach() != expected.net.field_reach()
            || c.scan >= grid(seed).pow(2)
            || c.faces
                .iter()
                .any(|&p| !inside(&self.world, p) || !in_reach(seed, p))
            || c.net.nodes().iter().any(|n| {
                let [x, y, z] = n.at.map(|v| v as u32);
                !self.world.inside(x, y, z)
            })
        {
            return None;
        }
        let pipe = self.matter.economy.ledger.try_get(c.pipe)?;
        let total = c.net.cargo().try_fold(0u64, |sum, (_, m, amount)| {
            (mineral(m) && (1..=u64::from(modding::MAX_DENSITY)).contains(&amount)).then_some(())?;
            sum.checked_add(amount)
        })?;
        if !pipe.alive
            || pipe.kind != Kind::Pipeline
            || pipe.cap != pipe_cap(seed)
            || pipe.held != total
            || c.delivered.checked_add(c.lost)?.checked_add(total)? != c.mined
            || c.mined > u64::from(self.tick) * u64::from(modding::MAX_DENSITY)
        {
            return None;
        }
        c.assaults.configure(seed.step_ticks, seed.seize_ticks);
        if !c.assaults.validate(self, seed.attack, seed.allied) {
            return None;
        }
        c.index_layout(self);
        self.colony = Some(c);
        self.publish_colony(self.tick);
        Some(())
    }

    pub(super) fn publish_colony(&mut self, tick: u32) {
        let Some(c) = self.colony.as_ref() else {
            return;
        };
        let Some(seed) = self.layout.as_ref().and_then(|m| m.colony) else {
            return;
        };
        let mut sources: Vec<_> = c
            .faces
            .iter()
            .copied()
            .filter(|&p| face(&self.world, seed, p))
            .map(|p| (p, raw(&self.world, p)))
            .collect();
        sources.sort_unstable();
        self.colony_view = Some(std::sync::Arc::new(ColonyView {
            root: c.net.root(),
            nodes: c.net.nodes().to_vec(),
            sources,
            cargo: c.net.cargo().collect(),
            mined: c.mined,
            delivered: c.delivered,
            tick,
            attacks: c.assaults.views(self),
        }));
    }

    // Projectile contact is authoritative. A shot can break a strand itself
    // without first destroying the rock beneath it. Larger craters disconnect
    // everything that lost its actual support through the normal refresh.
    pub(super) fn colony_hit(&mut self, at: Cell) {
        let Some(mut c) = self.colony.take() else {
            return;
        };
        if c.net.cut(at) || c.net.cut([at[0], at[1] + 1, at[2]]) {
            c.destroy_lost_cargo(self);
        }
        self.colony = Some(c);
    }

    pub(super) fn colony_grow(&mut self) {
        let Some(mut c) = self.colony.take() else {
            return;
        };
        let seed = self
            .layout
            .as_ref()
            .and_then(|m| m.colony)
            .expect("colony seed");
        c.discover(&self.world, seed);
        if c.net.field_reach().is_some() {
            c.exposed(self, seed);
        }
        // Even below capacity a cut cell can regrow in its original slot.
        c.assaults.release_dead_anchors(&c.net);
        if c.net.field_reach().is_some() {
            let focus = self.colony_focus(&c.net);
            c.net.grow_guided(
                &self.world,
                Some(&self.water),
                &c.faces,
                &c.assaults.anchors(),
                focus,
            );
        } else {
            c.net.grow(&self.world, &c.faces);
        }
        c.destroy_lost_cargo(self);
        if let Some((_, amount)) = c.net.delivery() {
            let dest = self
                .mining
                .as_ref()
                .and_then(|m| m.haul())
                .map(|h| h.store(seed.allied))
                .unwrap_or_else(|| {
                    let slot = usize::from(!seed.allied);
                    self.matter
                        .economy
                        .banks
                        .get(slot)
                        .unwrap_or(&self.matter.economy.banks[0])
                        .stock
                });
            let moved = self.matter.economy.ledger.transfer(c.pipe, dest, amount);
            if moved > 0 {
                let accepted = c.net.accept(moved);
                debug_assert!(accepted);
                c.delivered += moved;
            }
        }
        if c.faces.len() == MAX_FACES {
            // A live contact need not evict the sole representative of
            // another region. Only a committed dig reveals new faces.
            let _ = c.net.feel_edges(&self.world, Some(&self.water), |p| {
                face(&self.world, seed, p) && !self.matter.debris.claimed(p.map(|v| v as u32))
            });
        }
        if let Some(p) = c.net.request() {
            let [x, y, z] = p.map(|v| v as u32);
            let expected = raw(&self.world, p);
            let e = &self.matter.economy;
            let pipe = e.ledger.get(c.pipe);
            if c.net.pending_material() == Some(expected)
                && face(&self.world, seed, p)
                && !self.world.has_pending_edit_at(x, y, z)
                && !self.world.has_pending_edit_at(x, y + 1, z)
                && !self.matter.debris.claimed([x, y, z])
                && pipe.alive
                && pipe.cap.saturating_sub(pipe.held) >= e.per_voxel(expected)
            {
                // All other producers have run. Do not allow a reservation
                // to outlive the carrier, or mine a later replacement voxel.
                self.world.queue_transfer(Edit {
                    x,
                    y,
                    z,
                    mat: 0,
                    by: COLONY_DIG_PREFIX | u32::from(expected),
                });
            } else {
                let cancelled = c.net.resolve(p, 0, 0);
                debug_assert!(cancelled);
            }
        }
        self.colony = Some(c);
    }

    pub(super) fn colony_credit(&mut self) {
        let Some(c) = self.colony.as_mut() else {
            return;
        };
        c.pickup = None;
        let Some(p) = c.net.pending() else { return };
        let &(edit, old) = self
            .world
            .completed()
            .iter()
            .find(|(e, _)| queued(e) && cell(e) == p)
            .expect("colony transfer must drain during the same step");
        let mut moved = 0;
        if edit.mat == 0
            && mineral(old)
            && edit.expected_material() == Some(old)
            && c.net.pending_material() == Some(old)
        {
            let e = &mut self.matter.economy;
            let amount = e.per_voxel(old);
            let revealed = e.ledger.reveal(e.ground, amount);
            moved = e.ledger.transfer(e.ground, c.pipe, revealed);
            debug_assert_eq!(moved, amount);
            c.mined += moved;
            if let Some(seed) = self.layout.as_ref().and_then(|m| m.colony) {
                c.uncover(&self.world, seed, p);
            }
        }
        let matched = c.net.resolve(p, old, moved);
        debug_assert!(matched);
        if matched && moved > 0 {
            let (packet_index, carrier) = c.net.newest_packet().expect("credited colony packet");
            c.pickup = Some(ColonyPickup {
                tick: self.tick + 1,
                source: p,
                material: old,
                amount: moved,
                carrier,
                packet_index,
            });
        }
    }

    pub(super) fn colony_contacts(&mut self) {
        let Some(mut c) = self.colony.take() else {
            return;
        };
        let seed = self
            .layout
            .as_ref()
            .and_then(|m| m.colony)
            .expect("colony seed");
        c.assaults.step(self, &c.net, seed.attack, seed.allied);
        self.colony = Some(c);
    }
}
#[cfg(test)]
#[path = "range_colony_tests.rs"]
mod tests;
