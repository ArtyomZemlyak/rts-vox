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
        b.u8(u8::from(self.lost[0]) | (u8::from(self.lost[1]) << 1));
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
        if mask > 3 {
            return None;
        }
        let raw = s.bounded_u8s(4096)?;
        Some((
            Self {
                ticks,
                player,
                rival,
                lost: [mask & 1 != 0, mask & 2 != 0],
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

    pub(super) fn fabricator_requests(&self, requests: &mut [u64]) {
        if self.battle.phase != Phase::Fighting {
            return;
        }
        let Some((rules, _)) = self.frontier() else {
            return;
        };
        if ![rules.player, rules.rival].contains(&Faction::Aliens) {
            return;
        }
        for (id, p) in requests.iter_mut().enumerate() {
            if self.coupler_enabled(id) {
                *p = p.saturating_add(rules.fabricator.grid_power);
            }
        }
    }

    pub(super) fn fabricate_subspace(&mut self) {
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
        for (id, grid) in power.iter().enumerate() {
            let Some((generation, demand)) = *grid else {
                continue;
            };
            if generation == 0 || demand == 0 || !self.coupler_enabled(id) {
                continue;
            }
            let side = self.allied(id);
            let mass = output(rules.fabricator, self.tick, generation, demand);
            let made = self.matter.economy.ledger.generate(haul.store(side), mass);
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

fn output(f: modding::range_frontier::Fabricator, tick: u32, offered: u64, requested: u64) -> u64 {
    if requested == 0 || offered == 0 {
        return 0;
    }
    let flux =
        u128::from(f.flux_per_second) * u128::from(offered.min(requested)) / u128::from(requested);
    let divisor = u128::from(f.energy_per_mass) * u128::from(modding::clock::HZ);
    let t = u128::from(tick);
    (((t + 1) * flux / divisor) - (t * flux / divisor)) as u64
}

#[cfg(test)]
#[path = "range_frontier_tests.rs"]
mod tests;
