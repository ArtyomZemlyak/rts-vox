//! Player and CPU frontier industry. The growth allowance is a spending
//! limit in hundredths of an IU, never a container or a source of matter.
use super::{
    battle::{Order, Phase},
    motion, BlastRange, RangeUnitKind as K,
};
use fx::blob::{Blob, Scan};

#[cfg(test)]
#[path = "range_replication_tests.rs"]
mod tests;
use std::collections::BTreeSet;

// Work limits, independent of map size and of the faction's economic goals.
const STATIONS_PER_PASS: usize = 4;
const PROBES: usize = 32;
const CRAWLERS_PER_PASS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Head {
    pub(super) slot: u16,
    pub(super) center: [i32; 2],
    pub(super) powered: bool,
    pub(super) ore_only: bool,
}

#[derive(Clone, Default, Debug, PartialEq, Eq)]
struct Industry {
    share: u8,
    allowance: u64,
    heads: Vec<Head>,
    project: Option<(u16, u16)>,
    paused: bool,
}

#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub(super) struct Replication {
    sides: [Industry; 2],
    manual: BTreeSet<u16>,
}

impl Replication {
    pub(super) fn is_setup(&self) -> bool {
        self.sides.iter().all(|plan| *plan == Industry::default())
    }

    pub(super) fn save(&self, b: &mut Blob) {
        for side in &self.sides {
            b.u8(side.share);
            b.u64(side.allowance);
            b.u16(side.project.map_or(u16::MAX, |p| p.0));
            if let Some((_, parent)) = side.project {
                b.u16(parent);
            }
            b.bool(side.paused);
            b.u8(side.heads.len() as u8);
            for h in &side.heads {
                b.u16(h.slot);
                for p in h.center {
                    b.u32(p as u32);
                }
                b.bool(h.powered);
                b.bool(h.ore_only);
            }
        }
        b.u32(self.manual.len() as u32);
        for &id in &self.manual {
            b.u16(id);
        }
    }

    pub(super) fn read(s: &mut Scan<'_>, units: usize) -> Option<Self> {
        let mut result = Self::default();
        let mut seen = BTreeSet::new();
        for side in &mut result.sides {
            side.share = s.u8();
            side.allowance = s.u64();
            side.project = match s.u16() {
                u16::MAX => None,
                site if site < 512 => {
                    let parent = s.u16();
                    if usize::from(parent) >= units {
                        return None;
                    }
                    Some((site, parent))
                }
                _ => return None,
            };
            side.paused = match s.u8() {
                0 => false,
                1 => true,
                _ => return None,
            };
            let count = usize::from(s.u8());
            if side.share > 100 || count > STATIONS_PER_PASS {
                return None;
            }
            for _ in 0..count {
                let slot = s.u16();
                if usize::from(slot) >= units || !seen.insert(slot) {
                    return None;
                }
                let center = [s.u32(), s.u32()];
                if center.iter().any(|&v| v == 0 || v > i32::MAX as u32) {
                    return None;
                }
                let powered = match s.u8() {
                    0 => false,
                    1 => true,
                    _ => return None,
                };
                let ore_only = match s.u8() {
                    0 => false,
                    1 => true,
                    _ => return None,
                };
                side.heads.push(Head {
                    slot,
                    center: center.map(|v| v as i32),
                    powered,
                    ore_only,
                });
            }
        }
        let count = s.u32() as usize;
        if count > units || count > s.left() / 2 {
            return None;
        }
        for _ in 0..count {
            let id = s.u16();
            if usize::from(id) >= units || !result.manual.insert(id) {
                return None;
            }
        }
        s.ok().then_some(result)
    }

    pub(super) fn credit(&mut self, side: bool, delivered: u64) {
        let plan = &mut self.sides[usize::from(side)];
        if plan.share > 0 {
            plan.allowance = plan
                .allowance
                .saturating_add(delivered.saturating_mul(u64::from(plan.share)));
        }
    }

    // A partial automatic site can spend only income already earned. Check
    // at pickup/print, after earlier units have paid in this same SIM tick.
    pub(super) fn project_limit(&self, side: bool, site: usize) -> u64 {
        let plan = &self.sides[usize::from(side)];
        if plan.project.map(|p| usize::from(p.0)) != Some(site) {
            return u64::MAX;
        }
        if plan.share == 0 || plan.paused {
            return 0;
        }
        plan.allowance / 100
    }

    pub(super) fn pay_project(&mut self, side: bool, site: usize, paid: u64) {
        let plan = &mut self.sides[usize::from(side)];
        if plan.project.map(|p| usize::from(p.0)) == Some(site) {
            // Printers and pickup drones both clamp to project_limit before
            // transfer. Never let an oversized debit wrap into fresh credit.
            plan.allowance = plan.allowance.saturating_sub(paid.saturating_mul(100));
        }
    }

    pub(super) fn cancel_project(&mut self, side: bool, site: usize) {
        let plan = &mut self.sides[usize::from(side)];
        if plan.project.map(|p| usize::from(p.0)) == Some(site) {
            plan.project = None;
            plan.paused = true;
        }
    }

    pub(super) fn heads(&self, side: bool) -> &[Head] {
        &self.sides[usize::from(side)].heads
    }

    pub(super) fn owner(&self, slot: usize) -> Option<bool> {
        [false, true]
            .into_iter()
            .find(|&side| self.heads(side).iter().any(|h| usize::from(h.slot) == slot))
    }
}

pub(super) fn mineral(mat: u16) -> bool {
    matches!(mat, 17..=19)
}

pub(super) fn mineable(mat: u16) -> bool {
    mineral(mat) || matches!(mat, 1 | 6 | 7 | 8 | 10)
}

fn distance2(a: [i32; 2], b: [i32; 2]) -> i64 {
    (i64::from(a[0]) - i64::from(b[0])).pow(2) + (i64::from(a[1]) - i64::from(b[1])).pow(2)
}

impl BlastRange {
    pub(super) fn validate_replication(&self) -> Option<()> {
        let rules = self.layout.as_ref()?.frontier?;
        for side in [false, true] {
            let plan = &self.replication.sides[usize::from(side)];
            let Some(policy) = rules.industry(side) else {
                if *plan != Industry::default() {
                    return None;
                }
                continue;
            };
            if plan.share != policy.growth_percent && *plan != Industry::default() {
                return None;
            }
            for head in &plan.heads {
                let slot = usize::from(head.slot);
                let [x, z] = head.center;
                let u = self.units.get(slot)?;
                let reach = self.mining()?.data().kind(K::Commander)?.dig_reach;
                // Older terminal snapshots can retain a head on a hub
                // destroyed by a delayed hit. It has no further work or
                // power rights; preserve the record until the next step.
                let final_wreck = matches!(
                    self.battle.phase,
                    Phase::Victory | Phase::Defeat | Phase::Draw
                ) && !u.status.alive
                    && u.kind == K::GrebenStorage
                    && self.allied(slot) == side
                    && !self.unit_under_construction(slot)
                    && !self.is_rail_bound(slot)
                    && !self.replication.manual.contains(&head.slot);
                if (!final_wreck && !self.live_mine(side, slot))
                    || self.mining()?.tank(slot).is_some()
                    || x <= 0
                    || z <= 0
                    || x >= self.size[0] as i32 - 1
                    || z >= self.size[2] as i32 - 1
                    || distance2([u.at[0], u.at[2]], [x, z]) > i64::from(reach).pow(2)
                {
                    return None;
                }
            }
            if let Some((site, parent)) = plan.project {
                let home = usize::from(parent);
                if self.units.get(home)?.kind != K::GrebenStorage
                    || self.allied(home) != side
                    || self.unit_under_construction(home)
                {
                    return None;
                }
                let s = self.construction_site_state(usize::from(site))?;
                if s.kind != K::GrebenStorage || s.allied != side || s.cancelled {
                    return None;
                }
            }
        }
        for &id in &self.replication.manual {
            let slot = usize::from(id);
            if !matches!(
                self.units.get(slot)?.kind,
                K::Commander | K::Crawler | K::GrebenStorage
            ) || !rules.faction(self.allied(slot)).replicates()
            {
                return None;
            }
        }
        Some(())
    }

    pub(super) fn growth_payment_limit(&self, side: bool, site: usize) -> u64 {
        let limit = self.replication.project_limit(side, site);
        if limit == u64::MAX {
            return limit;
        }
        let parent = self.replication.sides[usize::from(side)]
            .project
            .map(|p| usize::from(p.1));
        if parent.is_some_and(|id| self.live_mine(side, id)) {
            limit
        } else {
            0
        }
    }

    pub(super) fn local_air_route(&self, id: usize, [x, z]: [i32; 2]) -> bool {
        let unit = &self.units[id];
        let altitude = unit.bounds().1[1];
        voxel::los::line_of_sight(
            &self.world,
            (unit.at[0], altitude, unit.at[2]),
            (x, altitude, z),
        )
        .clear
            && self.world.column_ceiling(x as u32, z as u32) <= altitude as u32
    }

    // Manual Move eventually becomes Auto. Keep the opt-out until an explicit
    // Auto so arrival cannot send a retreating crawler back to the quarry.
    pub(super) fn replication_manual_order(&mut self, id: usize, order: Order) -> bool {
        if !self
            .units
            .get(id)
            .is_some_and(|u| matches!(u.kind, K::Crawler | K::GrebenStorage | K::Commander))
            || !self
                .faction(self.allied(id))
                .is_some_and(|f| f.replicates())
        {
            return false;
        }
        let side = usize::from(self.allied(id));
        let plan = &mut self.replication.sides[side];
        if order == Order::Auto {
            let resume = self.units[id].kind == K::GrebenStorage && plan.paused;
            if resume {
                plan.paused = false;
            }
            self.replication.manual.remove(&(id as u16)) || resume
        } else {
            plan.heads.retain(|h| usize::from(h.slot) != id);
            self.replication.manual.insert(id as u16)
        }
    }

    fn industrial_enabled(&self, id: usize) -> bool {
        !self.replication.manual.contains(&(id as u16))
            && !self.idle_enemy(id)
            && !self.is_rail_bound(id)
    }

    fn industrial_idle(&self, id: usize) -> bool {
        self.industrial_enabled(id) && !self.build_plans.queues.contains_key(&(id as u16))
    }

    pub(super) fn live_mine(&self, side: bool, id: usize) -> bool {
        self.units
            .get(id)
            .is_some_and(|u| u.kind == K::GrebenStorage && u.status.alive)
            && self.allied(id) == side
            && self.faction(side).is_some_and(|f| f.replicates())
            && !self.unit_under_construction(id)
            && self.industrial_enabled(id)
            // A Greben Build dispatches drones by quota. They may work at
            // the very site financed by this drill. Stopping the drill here
            // would starve that site and invalidate a just-queued snapshot.
            && self.build_plans.queues.get(&(id as u16)).is_none_or(|q| {
                q.front().is_some_and(|p| matches!(p.order, Order::Build(_)))
            })
            && self
                .battle
                .actors
                .get(id)
                .is_some_and(|a| a.order == Order::Auto)
    }

    pub(super) fn replication_power_requests(&self, requests: &mut [u64]) {
        if self.battle.phase != Phase::Fighting {
            return;
        }
        for side in [false, true] {
            for head in self.replication.heads(side) {
                let slot = usize::from(head.slot);
                if self.live_mine(side, slot) {
                    requests[slot] =
                        requests[slot].saturating_add(self.economic_rules().drone_power);
                }
            }
        }
    }

    // The normal power pass funds the next cut. Persist the grant since the
    // next dig phase precedes construction, including immediately after load.
    pub(super) fn power_local_miners(&mut self) {
        if self.battle.phase != Phase::Fighting {
            // Physics can keep settling after the contest has ended.
            // Never fund another cut. Drop only the heads that died.
            let units = &self.units;
            for plan in &mut self.replication.sides {
                plan.heads
                    .retain(|head| units[usize::from(head.slot)].status.alive);
            }
            return;
        }
        for side in [false, true] {
            for index in 0..self.replication.heads(side).len() {
                let slot = usize::from(self.replication.heads(side)[index].slot);
                let powered = self.live_mine(side, slot) && self.economic_power_tick(slot);
                self.replication.sides[usize::from(side)].heads[index].powered = powered;
            }
        }
    }

    pub(super) fn clear_industrial_face(&self, id: usize, [x, z]: [i32; 2], radius: i32) -> bool {
        let side = self.allied(id);
        !self.near_allied_rail([x, 0, z], side)
            && !self.blocks_mining_face(x, z, radius)
            && !self.units.iter().enumerate().any(|(other, u)| {
                if !u.status.alive || other == id || u.kind == K::SkobaDrone {
                    return false;
                }
                let (lo, hi) = u.bounds();
                // Leave an approach apron around the base as well as the
                // factory gates and unloading sockets checked above.
                let apron = if u.kind == K::Base {
                    radius + voxel::unit::CRAWLER_BORE_RADIUS
                } else {
                    radius
                };
                if x >= lo[0] - apron
                    && x < hi[0] + apron
                    && z >= lo[2] - apron
                    && z < hi[2] + apron
                {
                    return true;
                }
                let Some(to) = u.motion.destination else {
                    return false;
                };
                let from = [u.at[0], u.at[2]];
                let len2 = distance2(from, to);
                if len2 == 0 {
                    return false;
                }
                let delta = [0, 1].map(|i| i64::from(to[i] - from[i]));
                let t = (i64::from(x - from[0]) * delta[0] + i64::from(z - from[1]) * delta[1])
                    .clamp(0, len2);
                let nearest = [0, 1].map(|i| from[i] + (delta[i] * t / len2) as i32);
                let pad = radius + (hi[0] - lo[0]).max(hi[2] - lo[2]) / 2;
                distance2(nearest, [x, z]) <= i64::from(pad).pow(2)
            })
            && !self.reserved_construction_bounds().any(|(lo, hi)| {
                x >= lo[0] - radius
                    && x < hi[0] + radius
                    && z >= lo[2] - radius
                    && z < hi[2] + radius
            })
    }

    // Blocks are hints. Sample the live top of each column and also rotate
    // through the local grid for generated strata and newly exposed seams.
    fn prospect(&self, id: usize, reach: i32, radius: i32, pass: usize) -> Option<[i32; 3]> {
        let map = self.layout.as_ref()?;
        let u = &self.units[id];
        let at = [u.at[0], u.at[2]];
        let mut best = None;
        let mut consider = |p: [i32; 2]| {
            let [x, z] = p;
            if x <= 0 || z <= 0 || x >= self.size[0] as i32 - 1 || z >= self.size[2] as i32 - 1 {
                return;
            }
            let d = distance2(at, p);
            if d > i64::from(reach).pow(2) {
                return;
            }
            let y = self.world.column_ceiling(x as u32, z as u32) as i32 - 1;
            if y < 1 || y >= self.size[1] as i32 - 1 {
                return;
            }
            let mat = self.world.material(x as u32, y as u32, z as u32);
            if !mineable(mat) || self.matter.economy.per_voxel(mat) == 0 {
                return;
            }
            // Keep distant-machine assignment focused on ore; the established
            // economic face search handles the crawler's short-range fallback.
            if u.kind == K::Crawler && !mineral(mat) {
                return;
            }
            let key = (!mineral(mat), d, z, x);
            if best.is_some_and(|(prior, _)| prior <= key) {
                return;
            }
            if self.clear_industrial_face(id, p, radius)
                && (u.kind != K::GrebenStorage || self.local_air_route(id, p))
            {
                best = Some((key, [x, y, z]));
            }
        };
        let count = map.blocks.len();
        for n in 0..count.min(PROBES) {
            let b = &map.blocks[(pass.wrapping_mul(PROBES).wrapping_add(n)) % count];
            if b.min[0] >= b.max[0] || b.min[2] >= b.max[2] {
                continue;
            }
            if !mineral(b.material) {
                continue;
            }
            let center = [0, 2].map(|axis| b.min[axis] + (b.max[axis] - b.min[axis]) / 2);
            consider(center);
            let [x, _, z] = map.block_top_toward(b, u.at[0], u.at[2]);
            consider([x, z]);
            let sample = [0, 2].map(|axis| {
                let width = (b.max[axis] - b.min[axis]) as usize;
                let stride = if axis == 0 { 31 } else { 47 };
                b.min[axis] + (pass.wrapping_mul(stride) % width) as i32
            });
            consider(sample);
        }
        let width = (reach * 2 + 1) as usize;
        for i in 0..PROBES {
            let n = pass.wrapping_mul(PROBES).wrapping_add(i).wrapping_mul(4099) % (width * width);
            consider([
                at[0] + (n % width) as i32 - reach,
                at[1] + (n / width) as i32 - reach,
            ]);
        }
        best.map(|(_, face)| face)
    }

    fn assign_prospectors(&mut self, side: bool, crawlers: &[usize], pass: usize) {
        let Some(cutter) = self
            .mining()
            .and_then(|m| m.data().kind(K::Crawler))
            .copied()
        else {
            return;
        };
        let reach = self
            .economic_rules()
            .power_link_reach
            .max(cutter.dig_reach)
            .min(self.size[0].max(self.size[2]));
        for n in 0..CRAWLERS_PER_PASS.min(crawlers.len()) {
            let id =
                crawlers[(pass.wrapping_mul(CRAWLERS_PER_PASS).wrapping_add(n)) % crawlers.len()];
            if !self.industrial_idle(id)
                || self.unit_mining_region(id).is_some()
                || self
                    .mining()
                    .is_some_and(|m| m.regions.unit_detached.get(id) == Some(&true))
                || self.factory_launch_owner(id).is_some()
            {
                continue;
            }
            let u = &self.units[id];
            let order = self.battle.actors[id].order;
            if !u.status.engine || !u.crawler_tool_intact() || !u.motion.can_drive(u.mobility) {
                if matches!(order, Order::Dig(_)) {
                    self.economy_ai_order(id, Order::Auto, side);
                }
                continue;
            }
            if self.hauling(id) {
                continue;
            }
            match order {
                Order::Dig([x, _, z]) => {
                    let top = self.world.column_ceiling(x as u32, z as u32);
                    if top > 1
                        && !u.motion.blocked
                        && self.clear_industrial_face(id, [x, z], cutter.dig_radius as i32)
                    {
                        continue;
                    }
                }
                Order::Auto if u.motion.destination.is_none() => {}
                _ => continue,
            }
            let target = self
                .prospect(id, reach as i32, cutter.dig_radius as i32, pass)
                .or_else(|| {
                    self.economic_face(id).filter(|&[x, _, z]| {
                        self.clear_industrial_face(id, [x, z], cutter.dig_radius as i32)
                    })
                });
            let next = target.map_or(Order::Auto, Order::Dig);
            if order != next {
                self.economy_ai_order(id, next, side);
            }
        }
    }

    /// Find a nearby legal depot pad without placing a project or charging matter.
    /// Rollouts and manual landing previews must use the same clearance as the replicator.
    pub fn suggested_greben_site(&self, anchor: usize) -> Option<[i32; 3]> {
        let u = self.units.get(anchor)?;
        if !u.status.alive || !matches!(u.kind, K::Commander | K::GrebenStorage)
            || self.unit_under_construction(anchor)
        {
            return None;
        }
        let side = self.allied(anchor);
        let origin = u.at;
        let reach = self.mining()?.data().kind(K::Commander)?.dig_reach as i32;
        if reach <= 0 {
            return None;
        }
        // Stay inside the commander's fabrication reach even on a modest slope.
        let span = reach - reach / 9;
        // Keep the same horizontal margin when all cardinal pads are occupied.
        let diagonal = span * 707 / 1000;
        let offsets = [
            [0, span],
            [0, -span],
            [-span, 0],
            [span, 0],
            [diagonal, diagonal],
            [-diagonal, diagonal],
            [diagonal, -diagonal],
            [-diagonal, -diagonal],
        ];
        for [dx, dz] in offsets {
            let (x, z) = (origin[0] + dx, origin[2] + dz);
            if x < 1 || z < 1 || x >= self.size[0] as i32 - 1 || z >= self.size[2] as i32 - 1 {
                continue;
            }
            let at = [x, motion::floor(&self.world, x, z), z];
            if self.near_allied_rail(at, side)
                || self.blocks_mining_face(x, z, 0)
                || self.industrial_pad_blocks_exit(side, K::GrebenStorage, at)
                || (u.kind == K::Commander
                    && (i64::from(dx).pow(2) + i64::from(dz).pow(2)
                        + i64::from(at[1] - origin[1]).pow(2) > i64::from(reach).pow(2)))
            {
                continue;
            }
            if self.can_construct(K::GrebenStorage, side, at) {
                return Some(at);
            }
        }
        None
    }

    fn extend_greben(&mut self, anchor: usize) -> Option<usize> {
        let at = self.suggested_greben_site(anchor)?;
        self.create_construction_site(K::GrebenStorage, self.allied(anchor), at)
    }

    pub(super) fn replicate_industry(
        &mut self,
        side: bool,
        crawler_goal: usize,
        hub_goal: usize,
        growth_percent: u8,
    ) {
        if self.battle.phase != Phase::Fighting
            || !self.faction(side).is_some_and(|f| f.replicates())
        {
            return;
        }
        let index = usize::from(side);
        self.replication.sides[index].share = growth_percent.min(100);
        let mut live = std::mem::take(&mut self.replication.sides[index].heads);
        live.retain(|h| self.live_mine(side, usize::from(h.slot)));
        self.replication.sides[index].heads = live;
        if let Some((site, parent)) = self.replication.sides[index].project {
            if !self.live_mine(side, usize::from(parent)) {
                if let Some(home) = (0..self.units.len()).find(|&id| self.live_mine(side, id)) {
                    self.replication.sides[index].project = Some((site, home as u16));
                }
            }
            if self
                .construction_site_state(usize::from(site))
                .is_none_or(|s| s.complete || s.destroyed || s.cancelled || s.allied != side)
            {
                self.replication.sides[index].project = None;
            }
        }
        let interval = self
            .economic_rules()
            .ai
            .as_ref()
            .map_or(super::economic_ai::INTERVAL, |p| p.decision_ticks)
            .max(1);
        if self.tick % interval != 0 {
            return;
        }
        let pass = (self.tick / interval) as usize;
        let Some(tool) = self
            .mining()
            .and_then(|m| m.data().kind(K::Commander))
            .copied()
        else {
            return;
        };
        if tool.dig_reach == 0 || self.side_store(side).is_none() {
            return;
        }
        let mut hubs = Vec::new();
        let mut crawlers = Vec::new();
        let mut hub_count = 0;
        let mut drones = 0;
        let mut operational = 0;
        let mut pending = [0_usize; 2];
        let mut commander = None;
        for (id, u) in self.units.iter().enumerate() {
            if !u.status.alive || self.allied(id) != side || self.idle_enemy(id) {
                continue;
            }
            match u.kind {
                K::GrebenStorage if !self.unit_under_construction(id) => {
                    hub_count += 1;
                    if self.live_mine(side, id) {
                        hubs.push(id);
                    }
                }
                K::Crawler => {
                    crawlers.push(id);
                    operational += usize::from(u.status.engine && u.crawler_tool_intact());
                }
                K::Commander
                    if commander.is_none()
                        && self.industrial_idle(id)
                        && self.commander_tool_tip(id).is_some()
                        && matches!(self.battle.actors[id].order, Order::Auto | Order::Dig(_))
                        && u.motion.destination.is_none()
                        && !self.hauling(id) =>
                {
                    commander = Some(id)
                }
                K::SkobaDrone if u.status.engine && self.battle.actors[id].order == Order::Auto => {
                    drones += 1
                }
                _ => {}
            }
            if u.kind.emplacement() {
                for product in self.production_queue(id).unwrap_or_default() {
                    match product {
                        K::Crawler => pending[0] += 1,
                        K::SkobaDrone => pending[1] += 1,
                        _ => {}
                    }
                }
            }
        }
        let mut heads = Vec::new();
        for n in 0..STATIONS_PER_PASS.min(hubs.len()) {
            let slot = hubs[(pass.wrapping_mul(STATIONS_PER_PASS).wrapping_add(n)) % hubs.len()];
            if let Some([x, y, z]) =
                self.prospect(slot, tool.dig_reach as i32, tool.dig_radius as i32, pass)
            {
                let ore_only = mineral(self.world.material(x as u32, y as u32, z as u32));
                heads.push(Head {
                    slot: slot as u16,
                    center: [x, z],
                    powered: false,
                    ore_only,
                });
            }
        }
        self.replication.sides[index].heads = heads;
        self.assign_prospectors(side, &crawlers, pass);
        if growth_percent == 0 || self.replication.sides[index].paused {
            return;
        }

        let price = self.construction_cost(K::GrebenStorage).unwrap_or(0);
        let available = self.replication.sides[index].allowance / 100;
        let active_site = self.construction_sites().into_iter().find(|s| {
            s.allied == side
                && !s.complete
                && !s.cancelled
                && !s.destroyed
                && s.kind == K::GrebenStorage
        });
        let outstanding = active_site
            .as_ref()
            .map_or(0, |s| s.required.saturating_sub(s.delivered));
        let active_site = active_site.is_some();
        // Bootstrap is the only investment drawn from the lander's starting
        // supply. The existing CPU economy already runs its commander.
        if hub_count == 0 {
            if !side || self.battle.autonomous || active_site || hub_goal == 0 {
                return;
            }
            let Some(id) = commander else { return };
            if self.commander_accessible_matter(id) < price {
                if let Some(face) = self.economic_face(id) {
                    self.economy_ai_order(id, Order::Dig(face), side);
                }
                return;
            }
            if let Some(site) = self.extend_greben(id) {
                self.economy_ai_order(id, Order::Build(site), side);
            }
            return;
        }
        let held = self.side_store(side).map_or(0, |s| s.0);
        let spendable = available.min(held);
        if hubs.is_empty() || spendable == 0 {
            return;
        }

        // Drone dispatch can coexist with a funded drill, not with a
        // fresh automatic commitment. Respect the player's production
        // line as well. Check actual connectivity only on investment
        // passes; the ordinary power phase still meters every cut.
        hubs.retain(|&slot| self.industrial_idle(slot) && self.production_front(slot).is_none());
        if !hubs.is_empty() && self.economic_rules().drone_power != 0 {
            let (islands, _) = self.power_islands(&[]);
            hubs.retain(|&slot| islands[slot].is_some());
        }
        if hubs.is_empty() {
            return;
        }

        // One successful commitment per pass. A missing builder takes
        // precedence over a new foundation, otherwise expand before buying
        // surplus crawlers. Price and actual debit both use normal SIM paths.
        let batch = self.economic_rules().drone_batch.min(price);
        if !active_site && hub_count < hub_goal && drones > 0 && batch > 0 && spendable >= batch {
            let anchor = hubs[pass % hubs.len()];
            if let Some(site) = self.extend_greben(anchor) {
                self.replication.sides[index].project = Some((site as u16, anchor as u16));
                return;
            }
        }
        let product = if drones + pending[1] == 0 && (hub_count < hub_goal || active_site) {
            K::SkobaDrone
        } else if operational + pending[0] < crawler_goal
            && (operational == 0 || spendable > outstanding)
        {
            K::Crawler
        } else {
            return;
        };
        if let Some(&hub) = hubs.first() {
            if let Some((cost, _, _)) = self.production_quote(hub, product) {
                let protected = if operational > 0 && product == K::Crawler {
                    outstanding
                } else {
                    0
                };
                if cost > 0
                    && spendable.saturating_sub(protected) >= cost
                    && self.enqueue_product(hub, product, side).accepted()
                {
                    self.replication.sides[index].allowance -= cost * 100;
                }
            }
        }
    }
}
