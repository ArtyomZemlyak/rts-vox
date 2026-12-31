//! A mineral contest uses the actual dig/haul ledger. Scores are cumulative
//! extraction records, never a container or a source of spendable matter.
use super::{battle::Phase, replication::Replication, BlastRange, RangeUnitKind};
use fx::blob::{Blob, Scan};
use modding::range::strata::{MAT_ORE_ENERGY, MAT_ORE_FERRITE, MAT_ORE_RICH};
use modding::range_frontier::{Contest, Faction};

/// Confirmed work for the presentation layer. A station emits at most one
/// event per completed tick. Surface points are actual debited voxel cells.
/// This bounded history has no authority and never feeds back into gameplay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndustryWork {
    pub tick: u32,
    pub station: usize,
    pub edge: Option<[i32; 3]>,
    pub amount: u64,
}

pub(super) fn record_work(history: &mut Vec<IndustryWork>, event: IndustryWork) {
    if event.amount == 0 {
        return;
    }
    let mut count = 0;
    for hit in history
        .iter_mut()
        .rev()
        .take_while(|h| h.tick == event.tick)
    {
        if hit.station == event.station {
            hit.amount = hit.amount.saturating_add(event.amount);
            return;
        }
        count += 1;
    }
    if count < 64 {
        history.push(event);
    }
}

pub(super) const TAG: u32 = u32::from_le_bytes(*b"FRN1");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Account {
    /// Raw matter transferred by an actual dig, or received at the root.
    pub ore: u64,
    /// Integral matter added to this side's stores by subspace converters.
    pub fabricated: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub ticks: u32,
    pub player: Account,
    pub rival: Account,
    // Objective destruction wins over extraction on the same tick. Keep the
    // final decision even if in-flight debris strikes after the game ends.
    lost: [bool; 2],
    // Paid energy below one mass unit, including fractional brownout ticks.
    subspace: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Headquarters,
    Extraction,
    Time,
}

impl Progress {
    pub fn account(self, allied: bool) -> Account {
        if allied {
            self.player
        } else {
            self.rival
        }
    }

    fn side_mut(&mut self, allied: bool) -> &mut Account {
        if allied {
            &mut self.player
        } else {
            &mut self.rival
        }
    }

    pub(super) fn credit(&mut self, allied: bool, material: u16, transferred: u64) {
        if matches!(material, MAT_ORE_FERRITE | MAT_ORE_RICH | MAT_ORE_ENERGY) {
            let a = self.side_mut(allied);
            a.ore = a.ore.saturating_add(transferred);
        }
    }

    pub fn outcome(self, rules: Contest) -> Option<(Phase, Reason)> {
        let result = |win, lose| match (win, lose) {
            (true, true) | (false, false) => Phase::Draw,
            (true, false) => Phase::Victory,
            (false, true) => Phase::Defeat,
        };
        if self.lost != [false; 2] {
            return Some((result(self.lost[1], self.lost[0]), Reason::Headquarters));
        }
        let a = self.player.ore;
        let b = self.rival.ore;
        let qa = rules.quota(true);
        let qb = rules.quota(false);
        if a >= qa || b >= qb {
            return Some((result(a >= qa, b >= qb), Reason::Extraction));
        }
        if self.ticks >= rules.ticks() {
            // Compare fractions exactly. Fungal transport and industrial
            // harvesting have very different throughputs and target masses.
            let p = u128::from(a) * u128::from(qb);
            let r = u128::from(b) * u128::from(qa);
            return Some((result(p > r, p < r), Reason::Time));
        }
        None
    }

    pub(super) fn save(self, b: &mut Blob, industry: &Replication) {
        b.u32(TAG);
        b.u32(self.ticks);
        for a in [self.player, self.rival] {
            b.u64(a.ore);
            b.u64(a.fabricated);
        }
        // Keep integral production and older saves byte-compatible.
        let frac = if self.subspace == 0 {
            0
        } else if self.subspace.is_multiple_of(SUB_TICK) {
            4
        } else {
            8
        };
        b.u8(u8::from(self.lost[0]) | (u8::from(self.lost[1]) << 1) | frac);
        if frac == 4 {
            b.u32((self.subspace / SUB_TICK) as u32);
        } else if frac == 8 {
            b.u64(self.subspace);
        }
        let mut raw = Blob::new();
        industry.save(&mut raw);
        b.u8s(&raw.v);
    }

    pub(super) fn read<'a>(s: &mut Scan<'a>) -> Option<(Self, &'a [u8])> {
        let ticks = s.u32();
        let mut account = || Account {
            ore: s.u64(),
            fabricated: s.u64(),
        };
        let player = account();
        let rival = account();
        let mask = s.u8();
        let subspace = match mask & !3 {
            0 => 0,
            4 => {
                let power = s.u32();
                if power == 0 {
                    return None;
                }
                u64::from(power).checked_mul(SUB_TICK)?
            }
            8 => {
                let pending = s.u64();
                if pending.is_multiple_of(SUB_TICK) {
                    return None;
                }
                pending
            }
            _ => return None,
        };
        let raw = s.bounded_u8s(4096)?;
        Some((
            Self {
                ticks,
                player,
                rival,
                lost: [mask & 1 != 0, mask & 2 != 0],
                subspace,
            },
            raw,
        ))
    }
}

impl BlastRange {
    pub fn industry_work(&self) -> &[IndustryWork] {
        &self.industry_work
    }

    pub fn faction(&self, allied: bool) -> Option<Faction> {
        Some(self.layout.as_ref()?.frontier?.faction(allied))
    }

    pub fn frontier(&self) -> Option<(Contest, Progress)> {
        Some((self.layout.as_ref()?.frontier?, self.frontier?))
    }

    pub(super) fn frontier_industry(&mut self) {
        if self.battle.phase != Phase::Fighting {
            return;
        }
        let Some((rules, _)) = self.frontier() else {
            return;
        };
        for side in [false, true] {
            if let Some(p) = rules.industry(side) {
                self.replicate_industry(
                    side,
                    usize::from(p.crawlers),
                    usize::from(p.hubs),
                    p.growth_percent,
                );
            }
        }
    }

    pub(super) fn advance_frontier(&mut self) {
        if self.battle.phase != Phase::Fighting {
            return;
        }
        let Some((rules, mut progress)) = self.frontier() else {
            return;
        };
        progress.ticks += 1;
        for (i, side) in [true, false].into_iter().enumerate() {
            let faction = rules.faction(side);
            if faction == Faction::Mycelium {
                // Only delivered packets count. A cut strand can lose freight.
                progress.side_mut(side).ore = self.colony.as_ref().map_or(0, |c| c.delivered);
            }
            let objective = faction.objective_unit();
            progress.lost[i] = !self.units.iter().enumerate().any(|(slot, unit)| {
                unit.kind == objective
                    && unit.status.alive
                    && self.allied(slot) == side
                    && !self.unit_under_construction(slot)
            });
        }
        if let Some((phase, _)) = progress.outcome(rules) {
            self.battle.phase = phase;
            self.battle.ai.pending = None;
            for u in &mut self.units {
                u.motion.stop();
            }
        }
        self.frontier = Some(progress);
    }

    pub(super) fn restore_frontier(&mut self, saved: Option<(Progress, &[u8])>) -> Option<()> {
        let (rules, progress, raw) = match (self.frontier(), saved) {
            (None, None) => return Some(()),
            (Some((rules, _)), Some((p, raw))) => (rules, p, raw),
            _ => return None,
        };
        let mut scan = Scan::new(raw);
        let industry = Replication::read(&mut scan, self.units.len())?;
        if !scan.ok()
            || scan.left() != 0
            || progress.subspace >= divisor(rules.fabricator) * SUB_TICK
            || (progress.subspace != 0 && ![rules.player, rules.rival].contains(&Faction::Aliens))
            || progress.ticks > rules.ticks()
            || progress.ticks > self.tick
        {
            return None;
        }
        let phase = self.battle.phase;
        let expected = progress.outcome(rules).map(|(p, _)| p);
        if expected != (!matches!(phase, Phase::Setup | Phase::Fighting)).then_some(phase)
            || (phase == Phase::Setup && (progress != Progress::default() || !industry.is_setup()))
            || (progress.ticks == 0 && progress != Progress::default())
        {
            return None;
        }
        let mut recorded = 0u64;
        for (i, side) in [true, false].into_iter().enumerate() {
            let a = progress.account(side);
            let f = rules.faction(side);
            if f == Faction::Mycelium && a.ore != self.colony.as_ref()?.delivered {
                return None;
            }
            if f != Faction::Aliens && a.fabricated != 0 {
                return None;
            }
            if progress.lost[i]
                && self.units.iter().enumerate().any(|(id, u)| {
                    u.status.alive
                        && u.kind == f.objective_unit()
                        && self.allied(id) == side
                        && !self.unit_under_construction(id)
                })
            {
                return None;
            }
            recorded = recorded.checked_add(a.ore)?.checked_add(a.fabricated)?;
        }
        if recorded > self.matter.economy.ledger.initial() {
            return None;
        }
        self.frontier = Some(progress);
        self.replication = industry;
        self.validate_replication()
    }

    /// A Greben chassis with an alien coupler retains its physical core,
    /// power-island membership and vulnerable store. It cannot synthesize ore.
    pub fn mass_fabricator(&self, slot: usize) -> bool {
        self.units.get(slot).is_some_and(|u| {
            u.kind == RangeUnitKind::GrebenStorage
                && u.status.alive
                && !self.unit_under_construction(slot)
                && self.faction(self.allied(slot)) == Some(Faction::Aliens)
        })
    }

    fn coupler_enabled(&self, slot: usize) -> bool {
        self.mass_fabricator(slot)
            && self
                .side_store(self.allied(slot))
                .is_some_and(|(n, cap)| n < cap)
    }

    /// Freeze the powered converters for this step. A nonzero demand on a
    /// neighbouring load must never enable an unpaid converter. All alien
    /// hubs share one store, because duplicate factions are invalid.
    pub(super) fn fabricator_requests(&self, requests: &mut [u64]) -> Vec<usize> {
        let mut slots = Vec::new();
        let Some((rules, state)) = self.frontier() else {
            return slots;
        };
        if self.battle.phase != Phase::Fighting
            || ![rules.player, rules.rival].contains(&Faction::Aliens)
        {
            return slots;
        }
        let side = rules.player == Faction::Aliens;
        let Some((held, cap)) = self.side_store(side) else {
            return slots;
        };
        let room = cap.saturating_sub(held);
        if room == 0 {
            return slots;
        }
        let f = rules.fabricator;
        slots.extend((0..requests.len()).filter(|&id| self.mass_fabricator(id)));
        // Only consult the grid a second time when the store cannot take a
        // full cycle from every machine. Skip cut-off stations completely.
        let max_cycle = f.flux_per_second.div_ceil(divisor(f));
        if slots.len() > 1 && room < max_cycle.saturating_mul(slots.len() as u64) {
            let (assigned, totals) = self.power_islands(requests);
            slots = reserve_converters(f, state.subspace, room, &slots, &assigned, &totals);
        }
        for &id in &slots {
            requests[id] = requests[id].saturating_add(f.grid_power);
        }
        slots
    }

    pub(super) fn fabricate_subspace(&mut self, slots: &[usize]) {
        if self.battle.phase != Phase::Fighting {
            return;
        }
        let Some((rules, mut p)) = self.frontier() else {
            return;
        };
        if ![rules.player, rules.rival].contains(&Faction::Aliens) {
            return;
        }
        let Some((_, power)) = self
            .economic_power
            .as_ref()
            .filter(|(t, _)| *t == self.tick)
        else {
            return;
        };
        let Some(haul) = self.mining.as_ref().and_then(|m| m.haul.as_ref()) else {
            return;
        };
        for &id in slots {
            let Some((generation, demand)) = power.get(id).copied().flatten() else {
                continue;
            };
            if generation == 0 || demand == 0 || !self.coupler_enabled(id) {
                continue;
            }
            let side = self.allied(id);
            let store = haul.store(side);
            if self.matter.economy.ledger.room(store) == 0 {
                continue;
            }
            // Integrate only while storage has room; preserve paid sub-unit
            // remainder (`p.subspace < scale`) even when the store caps out
            // partway through this tick (`docs/07-economy.md`).
            let mass = output(rules.fabricator, &mut p.subspace, generation, demand);
            let made = self.matter.economy.ledger.generate(store, mass);
            // Credit exactly what fit. Total ledger inputs bound this sum.
            p.side_mut(side).fabricated += made;
            record_work(
                &mut self.industry_work,
                IndustryWork {
                    tick: self.tick + 1,
                    station: id,
                    edge: None,
                    amount: made,
                },
            );
        }
        self.frontier = Some(p);
    }
}

// Divisible by common power-sharing ratios and small enough that even the
// largest validated single-unit energy cost times HZ and SUB_TICK fits u64.
const SUB_TICK: u64 = 504_000_000_000;

fn delivered_flux(f: modding::range_frontier::Fabricator, offered: u64, requested: u64) -> u128 {
    if requested == 0 || offered == 0 {
        return 0;
    }
    let num = u128::from(f.flux_per_second) * u128::from(offered.min(requested));
    let den = u128::from(requested);
    // Split before scaling. The unscaled numerator can already reach 104 bits.
    (num / den) * u128::from(SUB_TICK) + (num % den) * u128::from(SUB_TICK) / den
}

/// Reserve full-rate sites before drawing additional power from a weak grid.
/// Each new request changes every existing converter on its own island. Use
/// their net gain, not a fresh full cycle, to predict when the store fills.
fn reserve_converters(
    f: modding::range_frontier::Fabricator,
    carry: u64,
    room: u64,
    slots: &[usize],
    assigned: &[Option<usize>],
    totals: &[(u64, u64)],
) -> Vec<usize> {
    let mut chosen = Vec::with_capacity(slots.len());
    let mut counts = vec![0u64; totals.len()];
    let mut gain = u128::from(carry);
    let scale = u128::from(divisor(f) * SUB_TICK);
    let mut pending = Vec::new();
    for &id in slots {
        let Some(root) = assigned[id] else { continue };
        let (generation, base) = totals[root];
        if generation == 0 {
            continue;
        }
        let demand = base.saturating_add(f.grid_power.saturating_mul(counts[root] + 1));
        if demand > generation {
            pending.push((id, root));
            continue;
        }
        counts[root] += 1;
        gain += delivered_flux(f, generation, demand);
        chosen.push(id);
        if gain / scale >= u128::from(room) {
            return chosen;
        }
    }
    for (id, root) in pending {
        let (generation, base) = totals[root];
        let combined = |n: u64| {
            let demand = base.saturating_add(f.grid_power.saturating_mul(n));
            u128::from(n) * delivered_flux(f, generation, demand)
        };
        let n = counts[root];
        let extra = combined(n + 1).saturating_sub(combined(n));
        if extra == 0 {
            continue;
        }
        counts[root] += 1;
        gain += extra;
        chosen.push(id);
        if gain / scale >= u128::from(room) {
            break;
        }
    }
    chosen
}

fn divisor(f: modding::range_frontier::Fabricator) -> u64 {
    // Validation bounds this by 1_000_000 * HZ.
    f.energy_per_mass * u64::from(modding::clock::HZ)
}

/// Integrate only the energy actually supplied. Deriving rounding from
/// absolute tick lets a blinking grid collect a whole unit for one tick.
fn output(
    f: modding::range_frontier::Fabricator,
    carry: &mut u64,
    offered: u64,
    requested: u64,
) -> u64 {
    let flux = delivered_flux(f, offered, requested);
    let total = u128::from(*carry) + flux;
    let scale = u128::from(divisor(f) * SUB_TICK);
    *carry = (total % scale) as u64;
    (total / scale) as u64
}

#[cfg(test)]
#[path = "range_frontier_tests.rs"]
mod tests;
