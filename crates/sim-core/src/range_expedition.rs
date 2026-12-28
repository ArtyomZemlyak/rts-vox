//! Expedition objectives are resolved after all damage, mining credits and tank
//! breaches. Waves use the ordinary enemy controller. No wall clock or UI input
//! other than stock battle orders participates in this state machine.
use super::battle::{Order, Phase};
use super::BlastRange;
use fx::blob::{Blob, Scan};
use modding::range::strata::MAT_ORE_RICH;
use modding::range_expedition::Objective;

pub(super) const TAG: u32 = u32::from_le_bytes(*b"EXP1");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Loss {
    Base = 1,
    Crawler,
    Drive,
    Tool,
    Escort,
    Sample,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub ticks: u32,
    /// Subset of existing matter in the designated crawler's sealed tank.
    /// No second container or extra matter is created on collection/delivery.
    pub core_mass: u64,
    pub loss: Option<Loss>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Situation {
    pub guards: usize,
    pub next_guard: Option<usize>,
    pub intruder: Option<usize>,
    pub ordered: bool,
    pub cutting: bool,
    pub home: bool,
    pub tank: u64,
    loss: Option<Loss>,
}

impl Progress {
    pub(super) fn save(self, b: &mut Blob) {
        b.u32(TAG);
        b.u32(self.ticks);
        b.u64(self.core_mass);
        b.u8(self.loss.map_or(0, |cause| cause as u8));
    }

    pub(super) fn read(s: &mut Scan) -> Option<Self> {
        let ticks = s.u32();
        let core_mass = s.u64();
        let loss = match s.u8() {
            0 => None,
            1 => Some(Loss::Base),
            2 => Some(Loss::Crawler),
            3 => Some(Loss::Drive),
            4 => Some(Loss::Tool),
            5 => Some(Loss::Escort),
            6 => Some(Loss::Sample),
            _ => return None,
        };
        s.ok().then_some(Self {
            ticks,
            core_mass,
            loss,
        })
    }

    fn step(&mut self, phase: Phase, objective: &Objective, now: Situation) -> Phase {
        if phase != Phase::Fighting {
            return phase;
        }
        if let Some(cause) = now.loss {
            self.loss = Some(cause);
            return Phase::Defeat;
        }
        if self.ticks == objective.ticks() {
            if self.core_mass == 0 || now.tank < self.core_mass {
                self.loss = Some(Loss::Sample);
                return Phase::Defeat;
            }
            return if now.home { Phase::Victory } else { phase };
        }
        if now.guards == 0 && now.intruder.is_none() && now.ordered && now.cutting {
            self.ticks += 1;
            if self.ticks == objective.ticks() && (self.core_mass == 0 || now.tank < self.core_mass)
            {
                self.loss = Some(Loss::Sample);
                return Phase::Defeat;
            }
        }
        phase
    }
}

fn near([x, z]: [i32; 2], [tx, tz]: [i32; 2], radius: i32) -> bool {
    let dx = i64::from(x) - i64::from(tx);
    let dz = i64::from(z) - i64::from(tz);
    dx * dx + dz * dz <= i64::from(radius) * i64::from(radius)
}

impl BlastRange {
    pub fn expedition(&self) -> Option<(&Objective, Progress)> {
        let progress = self.expedition?;
        Some((self.layout.as_ref()?.expedition.as_ref()?, progress))
    }

    fn armed_guard(&self, id: usize) -> bool {
        let status = &self.units[id].status;
        status.alive && status.weapon
    }

    /// Within one cutter footprint, treat clicks on the marker, the lip
    /// and the exposed bottom as a request for the same surveyed column.
    /// This runs before queue validation and route calculation. Off-map
    /// inputs must still fail normal admission, even at an edge bore.
    pub(super) fn expedition_snap(&self, id: usize, order: Order) -> Order {
        let Order::Dig(p) = order else {
            return order;
        };
        let Some((m, _)) = self.expedition() else {
            return order;
        };
        if m.carrier != id
            || (0..3).any(|k| p[k] < 0 || p[k] >= self.size[k] as i32)
            || !near([p[0], p[2]], m.site, voxel::unit::CRAWLER_BORE_RADIUS)
        {
            return order;
        }
        Order::Dig(m.face(self.layout.as_ref().unwrap()))
    }

    fn intruder(&self, objective: &Objective) -> Option<usize> {
        (objective.first_guard..self.units.len()).find(|&i| {
            let unit = &self.units[i];
            unit.status.alive
                && unit.status.weapon
                && !self.allied(i)
                && !self.idle_enemy(i)
                && near(
                    [unit.at[0], unit.at[2]],
                    objective.site,
                    objective.contest_radius,
                )
        })
    }

    /// Hold the player's defensive line instead of charging across the map
    /// toward reserves that have not yet received their attack orders.
    pub(super) fn expedition_contact(&self, target: usize, distance_squared: fx::Fx) -> bool {
        let Some(map) = self.layout.as_ref() else {
            return false;
        };
        let range = fx::Fx::from_int(map.auto_attack_range);
        !self.idle_enemy(target) && distance_squared <= range.mul(range)
    }

    pub fn expedition_situation(&self) -> Option<Situation> {
        let (m, p) = self.expedition()?;
        let crawler = &self.units[m.carrier];
        let base = &self.units[m.base];
        let mut guards = m.guards().filter(|&i| self.armed_guard(i));
        let next_guard = guards.next();
        let intruder = self.intruder(m);
        let loss = if !base.status.alive {
            Some(Loss::Base)
        } else if !crawler.status.alive {
            Some(Loss::Crawler)
        } else if !crawler.status.engine || !crawler.motion.can_drive(crawler.mobility) {
            Some(Loss::Drive)
        } else if p.ticks < m.ticks() && !crawler.crawler_tool_intact() {
            Some(Loss::Tool)
        } else if p.ticks < m.ticks()
            && (next_guard.is_some() || intruder.is_some())
            && !(0..m.first_guard).any(|i| {
                i != m.base
                    && i != m.carrier
                    && self.units[i].status.alive
                    && self.units[i].status.weapon
            })
        {
            Some(Loss::Escort)
        } else {
            None
        };
        Some(Situation {
            guards: guards.count() + usize::from(next_guard.is_some()),
            next_guard,
            intruder,
            ordered: self.battle.actors[m.carrier].order
                == Order::Dig(m.face(self.layout.as_ref()?)),
            cutting: self.crawler_bore_cutting(m.carrier),
            home: near(
                [crawler.at[0], crawler.at[2]],
                [base.at[0], base.at[2]],
                m.home_radius,
            ),
            tank: self.tank_held(m.carrier).unwrap_or(0),
            loss,
        })
    }

    /// The expedition's one sealed sampler accepts only the marked bore.
    pub(super) fn expedition_dig_allowed(&self, id: usize, order: Order) -> bool {
        let Some((m, p)) = self.expedition() else {
            return true;
        };
        self.battle.phase == Phase::Fighting
            && id == m.carrier
            && p.ticks < m.ticks()
            && order == Order::Dig(m.face(self.layout.as_ref().unwrap()))
            && !m.guards().any(|i| self.armed_guard(i))
    }

    pub(super) fn expedition_dig_blocked(&self) -> bool {
        self.expedition().is_some_and(|(m, p)| {
            self.battle.phase != Phase::Fighting
                || p.ticks >= m.ticks()
                || m.guards().any(|i| self.armed_guard(i))
                || self.intruder(m).is_some()
        })
    }

    pub(super) fn advance_expedition(&mut self) {
        let Some((m, mut p)) = self.expedition() else {
            return;
        };
        if self.battle.phase != Phase::Fighting {
            return;
        }
        let now = self.expedition_situation().unwrap();
        let carrier = m.carrier;
        let phase = p.step(self.battle.phase, m, now);
        if p.ticks == m.ticks() && now.ordered {
            let actor = &mut self.battle.actors[carrier];
            actor.order = Order::Hold;
            actor.pursuit = 0;
        }
        self.battle.phase = phase;
        self.expedition = Some(p);
    }

    pub(super) fn restore_expedition(&mut self, saved: Option<Progress>) -> Option<()> {
        match (self.expedition(), saved) {
            (None, None) => Some(()),
            (Some((m, _)), Some(p)) => {
                let phase = self.battle.phase;
                if p.ticks > m.ticks()
                    || p.ticks > self.tick
                    || (phase == Phase::Defeat) != p.loss.is_some()
                    || phase == Phase::Draw
                    || (phase == Phase::Setup && p != Progress::default())
                    || (phase != Phase::Defeat && self.tank_held(m.carrier)? < p.core_mass)
                    || (p.ticks == m.ticks() && phase != Phase::Defeat && p.core_mass == 0)
                    || (phase == Phase::Victory
                        && (p.ticks != m.ticks() || !self.expedition_situation()?.home))
                {
                    return None;
                }
                self.expedition = Some(p);
                Some(())
            }
            _ => None,
        }
    }
}

pub(super) fn credit(progress: &mut Progress, material: u16, moved: u64) {
    if material == MAT_ORE_RICH {
        progress.core_mass += moved;
    }
}

#[cfg(test)]
#[path = "range_expedition_tests.rs"]
mod tests;
