//! Small deterministic economy policy for sides with a commander.
//! Decisions are reconstructed from the live world, not a second economy.
use super::{battle, motion, BlastRange, RangeUnit, RangeUnitKind};
use modding::range_economy::AiDoctrine;

pub(super) const INTERVAL: u32 = 60;
const MAX_ARMY: usize = 12;
const DEFENCE_RADIUS: i64 = 1500;

#[derive(Default)]
struct MatterReservations {
    store: u64,
    commanders: std::collections::BTreeMap<usize, u64>,
}

fn combat_unit(u: &RangeUnit) -> bool {
    u.status.alive && u.status.weapon && !u.kind.emplacement()
        && !matches!(u.kind,RangeUnitKind::Commander|RangeUnitKind::Crawler|RangeUnitKind::SkobaDrone)
}

fn frontline_defender(u: &RangeUnit) -> bool {
    combat_unit(u) && !u.kind.artillery()
}

fn next_factory_tier(kind: RangeUnitKind) -> Option<RangeUnitKind> {
    match kind {
        RangeUnitKind::KilFactoryT1 => Some(RangeUnitKind::KilFactoryT2),
        RangeUnitKind::KilFactoryT2 => Some(RangeUnitKind::KilFactoryT3),
        RangeUnitKind::KilFactoryT3 => Some(RangeUnitKind::KilFactoryT4),
        _ => None,
    }
}

fn factory_tier_num(kind: RangeUnitKind) -> u8 {
    match kind {
        RangeUnitKind::KilFactoryT1 => 1,
        RangeUnitKind::KilFactoryT2 => 2,
        RangeUnitKind::KilFactoryT3 => 3,
        RangeUnitKind::KilFactoryT4 => 4,
        _ => 0,
    }
}

fn reclaimable_wreck_hull(u: &RangeUnit) -> bool {
    u.body.solid_count() > 0 || u.body.segments.iter().any(|s| s.body.solid_count() > 0)
}

/// Shared by both sides: a nearby hostile matters to the economy only if
/// it can actually fire. Do not treat factories and collectors as threats.
fn armed_hostile(range: &BlastRange, id: usize, side: bool, target: RangeUnitKind) -> Option<i32> {
    let u = range.units.get(id)?;
    let actor = range.battle.actors.get(id)?;
    if !u.status.alive || !u.status.weapon || range.allied(id) == side || range.idle_enemy(id) {
        return None;
    }
    let weapon = battle::effective_weapon(u.kind, actor.weapon, false, Some(target), &range.battle.tuning)?;
    Some(battle::attack_range(&range.battle.tuning, u.kind, weapon, range.streams.tuning.machine_gun.range))
}

impl BlastRange {
    /// Share the exit reservation between both passes of the CPU planner
    /// and the automatic depot builders. A pad's centre can clear a lane
    /// while its foundation still closes the gate.
    pub(super) fn industrial_pad_blocks_exit(
        &self,
        side: bool,
        kind: RangeUnitKind,
        at: [i32; 3],
    ) -> bool {
        let yaw = if self.battle_mode() && !side { 2 } else { 0 };
        let (min, max) = crate::blast::placement::Validator::default()
            .runtime_bounds(kind, at, yaw);
        self.units.iter().enumerate().any(|(id, f)| {
            if !f.status.alive || factory_tier_num(f.kind) == 0 || self.allied(id) != side {
                return false;
            }
            let (lo, hi) = f.bounds();
            let x = f.pose.x.x.raw();
            let z = f.pose.x.z.raw();
            let (along, across, facing) = if x.abs() >= z.abs() { (0, 2, x) } else { (2, 0, z) };
            let (start, end) = if facing > 0 {
                (lo[along] - 540, lo[along])
            } else {
                (hi[along], hi[along] + 540)
            };
            min[along] < end && max[along] > start
                && min[across] < f.at[across] + 210
                && max[across] > f.at[across] - 210
        })
    }

    fn economic_factories(&self, side: bool) -> Vec<usize> {
        let mut list: Vec<usize> = self
            .units
            .iter()
            .enumerate()
            .filter(|(id, u)| {
                self.allied(*id) == side
                    && u.status.alive
                    && !self.idle_enemy(*id)
                    && !self.unit_under_construction(*id)
                    && factory_tier_num(u.kind) > 0
            })
            .map(|(id, _)| id)
            .collect();
        list.sort_by_key(|&id| {
            (
                self.production_queue(id).is_some_and(|q| !q.is_empty()),
                std::cmp::Reverse(factory_tier_num(self.units[id].kind)),
                id,
            )
        });
        list
    }

    /// Funding sources accessible by `producer` (`KilFactoryT1..T4` or
    /// `GrebenStorage`), matching `production_phase` (`range_produce.rs:1609-1640`):
    /// returns `(store_connected, eligible_commanders_sorted_by_dist_sq_then_id)`.
    fn producer_funding_sources(&self, producer: usize, side: bool) -> (bool, Vec<(i64, usize)>) {
        let Some(p_unit) = self.units.get(producer).filter(|u| u.status.alive) else {
            return (false, Vec::new());
        };
        let p_pos = p_unit.motion.pos.map(fx::Fx::to_int_trunc);
        let supply_r = self
            .mining
            .as_ref()
            .and_then(|m| m.data().production.as_ref())
            .map_or(0, |p| i64::from(p.supply_radius));
        let store_connected = p_unit.kind == RangeUnitKind::GrebenStorage
            || supply_r == 0
            || self.units.iter().enumerate().any(|(other, s)| {
                s.status.alive
                    && self.allied(other) == side
                    && matches!(s.kind, RangeUnitKind::Base | RangeUnitKind::GrebenStorage)
                    && !self.unit_under_construction(other)
                    && {
                        let s_pos = s.motion.pos.map(fx::Fx::to_int_trunc);
                        let dx = i64::from(s_pos[0] - p_pos[0]);
                        let dz = i64::from(s_pos[2] - p_pos[2]);
                        dx * dx + dz * dz <= supply_r * supply_r
                    }
            });
        let reach2 = self.commander_supply_reach().pow(2);
        let mut commanders = Vec::new();
        for (cid, cu) in self.units.iter().enumerate() {
            if cu.status.alive
                && cu.kind == RangeUnitKind::Commander
                && self.allied(cid) == side
            {
                let c_pos = cu.motion.pos.map(fx::Fx::to_int_trunc);
                let dx = i64::from(c_pos[0] - p_pos[0]);
                let dz = i64::from(c_pos[2] - p_pos[2]);
                let d2 = dx * dx + dz * dz;
                if d2 <= reach2 {
                    commanders.push((d2, cid));
                }
            }
        }
        commanders.sort_by_key(|&(d2, cid)| (d2, cid));
        (store_connected, commanders)
    }

    /// Matter and capacity directly usable by `producer` after subtracting only
    /// same-pass reservations attached to sources `producer` can actually access.
    fn producer_live_budget(
        &self,
        producer: usize,
        side: bool,
        reservations: &MatterReservations,
    ) -> (u64, u64) {
        if !self.units.get(producer).is_some_and(|u| u.status.alive) {
            return (0, 0);
        }
        let (store_connected, commanders) = self.producer_funding_sources(producer, side);
        let (mut held, mut cap) = if store_connected {
            let (sh, sc) = self.side_store(side).unwrap_or((0, 0));
            (sh.saturating_sub(reservations.store), sc)
        } else {
            (0, 0)
        };
        for (_, cid) in commanders {
            let (th, tc) = self.tank_fill(cid).unwrap_or((0, 0));
            let reserved = reservations.commanders.get(&cid).copied().unwrap_or(0);
            held = held.saturating_add(th.saturating_sub(reserved));
            cap = cap.saturating_add(tc);
        }
        (held, cap)
    }

    /// Allocate an accepted order's actual matter debit store-first, then across
    /// eligible Commanders in deterministic `(distance_sq, id)` order.
    fn reserve_producer_order(
        &self,
        producer: usize,
        side: bool,
        cost: u64,
        reservations: &mut MatterReservations,
    ) {
        if cost == 0 {
            return;
        }
        let (store_connected, commanders) = self.producer_funding_sources(producer, side);
        let mut remaining = cost;
        if store_connected {
            let store_avail = self
                .side_store(side)
                .map_or(0, |(h, _)| h)
                .saturating_sub(reservations.store);
            let take = remaining.min(store_avail);
            reservations.store = reservations.store.saturating_add(take);
            remaining -= take;
        }
        for &(_, cid) in &commanders {
            if remaining == 0 {
                break;
            }
            let c_avail = self
                .tank_fill(cid)
                .map_or(0, |(h, _)| h)
                .saturating_sub(reservations.commanders.get(&cid).copied().unwrap_or(0));
            let take = remaining.min(c_avail);
            if take > 0 {
                let entry = reservations.commanders.entry(cid).or_insert(0);
                *entry = entry.saturating_add(take);
                remaining -= take;
            }
        }
        if remaining > 0 {
            if store_connected {
                reservations.store = reservations.store.saturating_add(remaining);
            } else if let Some(&(_, first_cid)) = commanders.first() {
                let entry = reservations.commanders.entry(first_cid).or_insert(0);
                *entry = entry.saturating_add(remaining);
            }
        }
    }

    fn select_combat_product_for_doctrine(
        &self,
        factory: usize,
        army: usize,
        available: Option<(u64, u64)>,
        urgent: bool,
        doctrine: AiDoctrine,
    ) -> Option<RangeUnitKind> {
        let data = self.mining.as_ref()?.data();
        let factory_kind = self.units.get(factory)?.kind;
        let produces = |kind: RangeUnitKind| {
            data.produces(factory_kind, kind) && self.production_cost(kind).is_some()
        };
        let cheapest_frontline = || {
            data.products(factory_kind)
                .iter()
                .copied()
                .filter(|&k| {
                    crate::battle_ai_ml::is_mobile_field_combatant(k) && !k.artillery()
                })
                .min_by_key(|&k| (self.production_cost(k).unwrap_or(u64::MAX), k.index()))
        };
        let fallback = || {
            if produces(RangeUnitKind::Tank) {
                Some(RangeUnitKind::Tank)
            } else {
                cheapest_frontline().or_else(|| {
                    data.products(factory_kind)
                        .iter()
                        .copied()
                        .filter(|&k| crate::battle_ai_ml::is_mobile_field_combatant(k))
                        .min_by_key(|&k| (self.production_cost(k).unwrap_or(u64::MAX), k.index()))
                })
            }
        };
        let high_tier_streaming = factory_tier_num(factory_kind) >= 2 && army >= 3;
        let reserve_for = |cost: u64| {
            let needed = if high_tier_streaming {
                // T2–T4 factories pay incrementally over 9–16s while mining continues;
                // requiring 100% of a 2,300–4,260 M T3/T4 hull sitting idle upfront
                // would cause permanent fallback to cheap T1/T2 hulls.
                cost.saturating_mul(55) / 100
            } else {
                cost
            };
            match available {
                Some((_, cap)) if cap > 0 => needed.min(cap.saturating_mul(4) / 5),
                _ => needed,
            }
        };
        let affordable = |kind: RangeUnitKind| {
            produces(kind)
                && available.is_none_or(|(budget, _)| {
                    self.production_cost(kind)
                        .is_some_and(|cost| budget >= reserve_for(cost))
                })
        };
        if urgent {
            return fallback();
        }
        if army < 2 {
            if doctrine == AiDoctrine::Blitz && army == 1 && affordable(RangeUnitKind::Meridian) {
                return Some(RangeUnitKind::Meridian);
            }
            return fallback();
        }
        let tier_roster: &[RangeUnitKind] = match (factory_kind, doctrine) {
            (RangeUnitKind::KilFactoryT4, AiDoctrine::TechSurge) => &[
                RangeUnitKind::NimbusT4,
                RangeUnitKind::Spider,
                RangeUnitKind::BehemothT3,
                RangeUnitKind::LightningTank,
                RangeUnitKind::Iris,
                RangeUnitKind::Strider,
            ],
            (RangeUnitKind::KilFactoryT4, AiDoctrine::Fortress) => &[
                RangeUnitKind::NimbusT4,
                RangeUnitKind::BehemothT3,
                RangeUnitKind::Fumarole,
                RangeUnitKind::Walker04,
                RangeUnitKind::ArtilleryT2,
                RangeUnitKind::Strider,
            ],
            (RangeUnitKind::KilFactoryT4, _) => &[
                RangeUnitKind::NimbusT4,
                RangeUnitKind::BehemothT3,
                RangeUnitKind::Spider,
                RangeUnitKind::Walker04,
                RangeUnitKind::LightningTank,
                RangeUnitKind::Strider,
            ],
            (RangeUnitKind::KilFactoryT3, AiDoctrine::TechSurge) => &[
                RangeUnitKind::Spider,
                RangeUnitKind::BehemothT3,
                RangeUnitKind::Fumarole,
                RangeUnitKind::LightningTank,
                RangeUnitKind::Iris,
                RangeUnitKind::Strider,
            ],
            (RangeUnitKind::KilFactoryT3, AiDoctrine::Fortress) => &[
                RangeUnitKind::BehemothT3,
                RangeUnitKind::Fumarole,
                RangeUnitKind::Walker04,
                RangeUnitKind::ArtilleryT2,
                RangeUnitKind::Strider,
                RangeUnitKind::LightningTank,
            ],
            (RangeUnitKind::KilFactoryT3, _) => &[
                RangeUnitKind::BehemothT3,
                RangeUnitKind::Walker04,
                RangeUnitKind::Spider,
                RangeUnitKind::Fumarole,
                RangeUnitKind::LightningTank,
                RangeUnitKind::Strider,
            ],
            (RangeUnitKind::KilFactoryT2, AiDoctrine::TechSurge) => &[
                RangeUnitKind::LightningTank,
                RangeUnitKind::Iris,
                RangeUnitKind::Strider,
                RangeUnitKind::EclipseT1,
                RangeUnitKind::AegisVortexT1,
                RangeUnitKind::ArtilleryT2,
            ],
            (RangeUnitKind::KilFactoryT2, AiDoctrine::Fortress) => &[
                RangeUnitKind::ArtilleryT2,
                RangeUnitKind::Strider,
                RangeUnitKind::LightningTank,
                RangeUnitKind::EclipseT1,
                RangeUnitKind::Artillery,
                RangeUnitKind::EidolonTank,
            ],
            (RangeUnitKind::KilFactoryT2, _) => &[
                RangeUnitKind::Strider,
                RangeUnitKind::ArtilleryT2,
                RangeUnitKind::LightningTank,
                RangeUnitKind::Iris,
                RangeUnitKind::EclipseT1,
                RangeUnitKind::AegisVortexT1,
            ],
            (_, AiDoctrine::Blitz) => &[
                RangeUnitKind::Meridian,
                RangeUnitKind::EidolonTank,
                RangeUnitKind::AegisVortexT1,
                RangeUnitKind::Tank,
                RangeUnitKind::EclipseT1,
            ],
            (_, AiDoctrine::Fortress) => &[
                RangeUnitKind::Artillery,
                RangeUnitKind::EidolonTank,
                RangeUnitKind::EclipseT1,
                RangeUnitKind::AegisVortexT1,
                RangeUnitKind::Tank,
            ],
            (_, AiDoctrine::TechSurge) => &[
                RangeUnitKind::EclipseT1,
                RangeUnitKind::AegisVortexT1,
                RangeUnitKind::EidolonTank,
                RangeUnitKind::Meridian,
                RangeUnitKind::Tank,
            ],
            _ => &[
                RangeUnitKind::AegisVortexT1,
                RangeUnitKind::EclipseT1,
                RangeUnitKind::Artillery,
                RangeUnitKind::EidolonTank,
                RangeUnitKind::Meridian,
                RangeUnitKind::Tank,
            ],
        };
        let start = (army - 2) % tier_roster.len();
        for offset in 0..tier_roster.len() {
            let candidate = tier_roster[(start + offset) % tier_roster.len()];
            if affordable(candidate) {
                return Some(candidate);
            }
        }
        fallback()
    }

    /// The same economy controller can operate an existing industrial base in
    /// scenarios without a commander (or after a commander is lost in battle).
    /// It uses all live allied factories, GrebenStorage stations, stores, and
    /// collectors; scripted idle actors are left alone.
    fn economy_without_commander(&mut self, side: bool) {
        self.assign_ai_crawlers(side);
        self.sync_ai_drone_quotas(side);
        let factories = self.economic_factories(side);
        let factory_count = factories.len();
        let policy = self.economic_rules().ai.clone();
        let doctrine = policy
            .as_ref()
            .map_or(AiDoctrine::Adaptive, |p| p.doctrine_for(side));
        let dock_exists = self.units.iter().enumerate().any(|(id, u)| {
            self.allied(id) == side
                && u.status.alive
                && !self.unit_under_construction(id)
                && matches!(u.kind, RangeUnitKind::Base | RangeUnitKind::GrebenStorage)
        });
        let miners = self
            .units
            .iter()
            .enumerate()
            .filter(|(id, u)| {
                self.allied(*id) == side && u.status.alive && u.kind == RangeUnitKind::Crawler
            })
            .count();
        let fighters = self
            .units
            .iter()
            .enumerate()
            .filter(|(id, u)| self.allied(*id) == side && combat_unit(u))
            .count();
        let combat_exists = fighters > 0;
        let base_miners = policy.as_ref().map_or(1, |p| usize::from(p.mining_crawlers));
        let target_miners = match doctrine {
            AiDoctrine::Industrial => base_miners.saturating_add(2).min(4),
            AiDoctrine::Blitz if !dock_exists || fighters < 4 => 0,
            _ => base_miners,
        };
        let greben_station = self.units.iter().enumerate().find_map(|(id, u)| {
            (self.allied(id) == side
                && u.status.alive
                && !self.idle_enemy(id)
                && u.kind == RangeUnitKind::GrebenStorage
                && !self.unit_under_construction(id))
            .then_some(id)
        });
        let mut reservations = MatterReservations::default();
        let mut greben_queued_miner = false;
        if let Some(gid) = greben_station.filter(|_| !self.faction(side).is_some_and(|f| f.replicates())) {
            let gq = self.production_queue(gid);
            if gq
                .as_ref()
                .is_some_and(|q| q.contains(&RangeUnitKind::Crawler))
            {
                greben_queued_miner = true;
            } else if gq.is_none() && combat_exists {
                let greben_available = self.producer_live_budget(gid, side, &reservations).0;
                let live_drones = self
                    .units
                    .iter()
                    .enumerate()
                    .filter(|(id, u)| {
                        self.allied(*id) == side
                            && u.status.alive
                            && u.kind == RangeUnitKind::SkobaDrone
                    })
                    .count();
                let want_drones = usize::from(self.economic_rules().greben_crew_drones);
                if live_drones < want_drones
                    && self
                        .production_cost(RangeUnitKind::SkobaDrone)
                        .is_some_and(|c| greben_available >= c)
                {
                    let debit = self
                        .production_quote(gid, RangeUnitKind::SkobaDrone)
                        .map_or(0, |(m, _, _)| m);
                    if self
                        .enqueue_product(gid, RangeUnitKind::SkobaDrone, side)
                        .accepted()
                    {
                        self.reserve_producer_order(gid, side, debit, &mut reservations);
                    }
                } else if miners < target_miners
                    && self
                        .production_cost(RangeUnitKind::Crawler)
                        .is_some_and(|c| greben_available >= c)
                {
                    let debit = self
                        .production_quote(gid, RangeUnitKind::Crawler)
                        .map_or(0, |(m, _, _)| m);
                    if self
                        .enqueue_product(gid, RangeUnitKind::Crawler, side)
                        .accepted()
                    {
                        greben_queued_miner = true;
                        self.reserve_producer_order(gid, side, debit, &mut reservations);
                    }
                }
            }
        }
        if factories.is_empty() {
            return;
        }
        let mut queued_miners = usize::from(greben_queued_miner)
            + factories
                .iter()
                .filter(|&&fid| {
                    self.production_queue(fid)
                        .is_some_and(|q| q.contains(&RangeUnitKind::Crawler))
                })
                .count();
        let limit = policy.as_ref().map_or(MAX_ARMY, |p| usize::from(p.max_combat_units));
        let (mut pryaha_exists, mut kupel_exists) = self.t4_support_present_or_queued(side, &factories);
        let mut virtual_army = fighters;
        let mut saving_upgrade_claimed = false;
        for factory in factories {
            if self.production_queue(factory).is_some() {
                continue;
            }
            let budget = self.producer_live_budget(factory, side, &reservations);
            let live_available = budget.0;
            if combat_exists {
                if let Some(next_tier) = self.should_upgrade_ai_factory(
                    factory,
                    side,
                    doctrine,
                    factory_count,
                    miners,
                    virtual_army,
                    live_available,
                ) {
                    let debit = self
                        .production_quote(factory, next_tier)
                        .map_or(0, |(m, _, _)| m);
                    if self.enqueue_product(factory, next_tier, side).accepted() {
                        self.reserve_producer_order(factory, side, debit, &mut reservations);
                        continue;
                    }
                } else if !saving_upgrade_claimed
                    && self
                        .ai_factory_upgrade_plan(
                            factory,
                            side,
                            doctrine,
                            factory_count,
                            miners,
                            virtual_army,
                        )
                        .is_some_and(|(_, dp)| live_available >= dp / 2)
                {
                    saving_upgrade_claimed = true;
                    continue;
                }
            }
            let need_miner = dock_exists && miners + queued_miners < target_miners
                && !self.faction(side).is_some_and(|f| f.replicates());
            if virtual_army < limit || (combat_exists && need_miner) {
                let fkind = self.units[factory].kind;
                let support_t4 = self.select_t4_support_product(
                    fkind,
                    doctrine,
                    virtual_army,
                    live_available,
                    pryaha_exists,
                    kupel_exists,
                );
                let product = if !combat_exists {
                    self.select_combat_product_for_doctrine(
                        factory,
                        virtual_army,
                        Some(budget),
                        true,
                        doctrine,
                    )
                } else if need_miner
                    && greben_station.is_none()
                    && self
                        .mining
                        .as_ref()
                        .is_some_and(|m| m.data().produces(fkind, RangeUnitKind::Crawler))
                {
                    Some(RangeUnitKind::Crawler)
                } else if support_t4.is_some() {
                    support_t4
                } else {
                    self.select_combat_product_for_doctrine(
                        factory,
                        virtual_army,
                        Some(budget),
                        false,
                        doctrine,
                    )
                };
                if let Some(product) = product {
                    let debit = self
                        .production_quote(factory, product)
                        .map_or(0, |(m, _, _)| m);
                    if self.enqueue_product(factory, product, side).accepted() {
                        self.reserve_producer_order(factory, side, debit, &mut reservations);
                        match product {
                            RangeUnitKind::Crawler => queued_miners += 1,
                            RangeUnitKind::PryahaT4 => pryaha_exists = true,
                            RangeUnitKind::KupelT4 => kupel_exists = true,
                            _ => virtual_army += 1,
                        }
                    }
                }
            }
        }
    }

    fn t4_support_present_or_queued(&self, side: bool, factories: &[usize]) -> (bool, bool) {
        let has_or_queued = |kind: RangeUnitKind| {
            self.units
                .iter()
                .enumerate()
                .any(|(id, u)| self.allied(id) == side && u.status.alive && u.kind == kind)
                || factories.iter().any(|&fid| {
                    self.production_queue(fid)
                        .is_some_and(|q| q.contains(&kind))
                })
        };
        (
            has_or_queued(RangeUnitKind::PryahaT4),
            has_or_queued(RangeUnitKind::KupelT4),
        )
    }

    fn select_t4_support_product(
        &self,
        factory_kind: RangeUnitKind,
        doctrine: AiDoctrine,
        virtual_army: usize,
        live_available: u64,
        pryaha_exists: bool,
        kupel_exists: bool,
    ) -> Option<RangeUnitKind> {
        if factory_kind != RangeUnitKind::KilFactoryT4 || virtual_army < 4 {
            return None;
        }
        let can_produce = |kind: RangeUnitKind| {
            self.mining
                .as_ref()
                .is_some_and(|m| m.data().produces(factory_kind, kind))
                && self
                    .production_cost(kind)
                    .is_some_and(|c| live_available >= c)
        };
        if !pryaha_exists
            && matches!(doctrine, AiDoctrine::TechSurge | AiDoctrine::Adaptive)
            && can_produce(RangeUnitKind::PryahaT4)
        {
            Some(RangeUnitKind::PryahaT4)
        } else if !kupel_exists
            && matches!(doctrine, AiDoctrine::Fortress | AiDoctrine::TechSurge)
            && can_produce(RangeUnitKind::KupelT4)
        {
            Some(RangeUnitKind::KupelT4)
        } else {
            None
        }
    }

    fn has_reclaimable_near(&self, crawler_id: usize, face: [i32; 3]) -> bool {
        let radius2 = 240_i64 * 240;
        let near_hull = self.units.iter().enumerate().any(|(other, u)| {
            if other == crawler_id || u.status.alive || !reclaimable_wreck_hull(u) {
                return false;
            }
            if self.matter.economy.ledger.held(self.matter.body_container(other)) == 0 {
                return false;
            }
            let (lo, hi) = u.bounds();
            let cx = face[0].clamp(lo[0], hi[0]);
            let cz = face[2].clamp(lo[2], hi[2]);
            let dx = i64::from(face[0] - cx);
            let dz = i64::from(face[2] - cz);
            dx * dx + dz * dz <= radius2
        });
        if near_hull {
            return true;
        }
        self.matter.debris.fragments.iter().any(|f| {
            if !f.resting || self.matter.economy.ledger.held(f.held) == 0 {
                return false;
            }
            let at = [f.position.x, f.position.y, f.position.z].map(fx::Fx::to_int_trunc);
            let dx = i64::from(at[0] - face[0]);
            let dz = i64::from(at[2] - face[2]);
            dx * dx + dz * dz <= radius2
        })
    }

    fn safe_salvage_target(&self, crawler_id: usize, side: bool) -> Option<[i32; 3]> {
        self.mining.as_ref()?.data().reclaim.as_ref()?;
        let dock_exists = self.units.iter().enumerate().any(|(id, u)| {
            self.allied(id) == side
                && u.status.alive
                && !self.unit_under_construction(id)
                && matches!(u.kind, RangeUnitKind::Base | RangeUnitKind::GrebenStorage)
        });
        if !dock_exists {
            return None;
        }
        let pos = self.units[crawler_id].motion.pos.map(fx::Fx::to_int_trunc);
        let max_search2 = 1600_i64 * 1600;
        let is_safe = |at: [i32; 3]| {
            !(0..self.units.len()).any(|enemy| {
                let Some(reach) = armed_hostile(self, enemy, side, RangeUnitKind::Crawler) else {
                    return false;
                };
                let ep = self.units[enemy].motion.pos.map(fx::Fx::to_int_trunc);
                let dx = i64::from(ep[0] - at[0]);
                let dz = i64::from(ep[2] - at[2]);
                let safe_margin = i64::from(reach).max(350) + 150;
                dx * dx + dz * dz <= safe_margin * safe_margin
            })
        };
        let min_worth = 10_000_000_u64; // >= 100 M worth of salvageable hull
        self.units
            .iter()
            .enumerate()
            .filter_map(|(other, u)| {
                if other == crawler_id || u.status.alive || !reclaimable_wreck_hull(u) {
                    return None;
                }
                let held = self.matter.economy.ledger.held(self.matter.body_container(other));
                if held < min_worth {
                    return None;
                }
                let at = u.motion.pos.map(fx::Fx::to_int_trunc);
                let dx = i64::from(at[0] - pos[0]);
                let dz = i64::from(at[2] - pos[2]);
                let d2 = dx * dx + dz * dz;
                (d2 <= max_search2 && is_safe(at)).then_some(((d2, other), at))
            })
            .min_by_key(|(k, _)| *k)
            .map(|(_, at)| at)
    }

    fn plan_ai_mining_region(&mut self, side: bool, doctrine: AiDoctrine) {
        use super::economy::mining_region::{DeliveryTarget, MiningMode};
        if !self.layout.as_ref().is_some_and(|l| l.strata.is_some()) {
            return;
        }
        let living_crawlers: Vec<usize> = self
            .units
            .iter()
            .enumerate()
            .filter_map(|(id, u)| {
                (self.allied(id) == side
                    && u.status.alive
                    && u.kind == RangeUnitKind::Crawler
                    && u.status.engine
                    && u.crawler_tool_intact()
                    && !self.idle_enemy(id)
                    && !self.unit_under_construction(id))
                .then_some(id)
            })
            .collect();
        if living_crawlers.is_empty() {
            return;
        }
        let mut docks: Vec<usize> = self
            .units
            .iter()
            .enumerate()
            .filter_map(|(id, u)| {
                (self.allied(id) == side
                    && u.status.alive
                    && !self.idle_enemy(id)
                    && !self.unit_under_construction(id)
                    && matches!(u.kind, RangeUnitKind::GrebenStorage | RangeUnitKind::Base))
                .then_some(id)
            })
            .collect();
        if docks.is_empty() {
            return;
        }
        docks.sort_by_key(|&id| (self.units[id].kind != RangeUnitKind::GrebenStorage, id));

        let region_cap = if living_crawlers.len() >= 4 {
            3
        } else if living_crawlers.len() >= 3
            || (living_crawlers.len() >= 2 && doctrine == AiDoctrine::Industrial)
        {
            2
        } else {
            1
        };
        let active_count = self
            .mining_regions()
            .iter()
            .filter(|r| r.allied == side && !r.finishing)
            .count();

        if active_count < region_cap {
            let anchor_dock = docks
                .iter()
                .copied()
                .find(|&did| {
                    let dp = self.units[did].motion.pos.map(fx::Fx::to_int_trunc);
                    !self.mining_regions().iter().any(|r| {
                        if r.allied != side || r.finishing {
                            return false;
                        }
                        let c = r.center();
                        let dx = i64::from(c[0] - dp[0]);
                        let dz = i64::from(c[1] - dp[2]);
                        dx * dx + dz * dz <= 460_i64 * 460
                    })
                })
                .unwrap_or(docks[0]);

            let dp = self.units[anchor_dock].motion.pos.map(fx::Fx::to_int_trunc);
            let half = 90_i32; // 18m x 18m compact doctrinal bench
            let margin = (voxel::unit::CRAWLER_BORE_RADIUS + 12).max(24);
            let offsets: &[[i32; 2]] = &[
                [0, 240],
                [0, -240],
                [240, 0],
                [-240, 0],
                [185, 185],
                [-185, 185],
                [185, -185],
                [-185, -185],
                [0, 350],
                [0, -350],
                [350, 0],
                [-350, 0],
                [290, 290],
                [-290, 290],
                [290, -290],
                [-290, -290],
                [0, 480],
                [0, -480],
                [480, 0],
                [-480, 0],
                [0, 610],
                [0, -610],
                [610, 0],
                [-610, 0],
            ];
            let mut best: Option<((u64, std::cmp::Reverse<usize>), [i32; 2], [i32; 2], MiningMode)> =
                None;

            for (idx, &[ox, oz]) in offsets.iter().enumerate() {
                let cx = dp[0] + ox;
                let cz = dp[2] + oz;
                let min = [cx - half, cz - half];
                let max = [cx + half, cz + half];
                if min[0] < margin
                    || min[1] < margin
                    || max[0] > self.size[0] as i32 - margin
                    || max[1] > self.size[2] as i32 - margin
                {
                    continue;
                }
                // Skip overlap with any existing region (+24-cell buffer).
                if self.mining_regions().iter().any(|r| {
                    min[0] < r.max[0] + 24
                        && max[0] > r.min[0] - 24
                        && min[1] < r.max[1] + 24
                        && max[1] > r.min[1] - 24
                }) {
                    continue;
                }
                // Keep quarry footprint clear of emplacements, factory exit gates, and Greben bays.
                let hits_building = self.units.iter().enumerate().any(|(u_idx, u)| {
                    if !u.status.alive || !u.kind.emplacement() {
                        return false;
                    }
                    let (lo, hi) = u.bounds();
                    if min[0] < hi[0] + 56
                        && max[0] > lo[0] - 56
                        && min[1] < hi[2] + 56
                        && max[1] > lo[2] - 56
                    {
                        return true;
                    }
                    if factory_tier_num(u.kind) > 0 {
                        let fx = u.pose.x.x.raw();
                        let fz = u.pose.x.z.raw();
                        let cuts_gate = if fx.abs() >= fz.abs() {
                            let ahead = if fx > 0 {
                                min[0] < lo[0] && max[0] > lo[0] - 540
                            } else {
                                max[0] > hi[0] && min[0] < hi[0] + 540
                            };
                            ahead && min[1] < hi[2] + 80 && max[1] > lo[2] - 80
                        } else {
                            let ahead = if fz > 0 {
                                min[1] < lo[2] && max[1] > lo[2] - 540
                            } else {
                                max[1] > hi[2] && min[1] < hi[2] + 540
                            };
                            ahead && min[0] < hi[0] + 80 && max[0] > lo[0] - 80
                        };
                        if cuts_gate {
                            return true;
                        }
                    }
                    self.greben_crawler_bays(u_idx).is_some_and(|bays| {
                        bays.iter().any(|b| {
                            b[0] >= min[0] - 108
                                && b[0] <= max[0] + 108
                                && b[1] >= min[1] - 108
                                && b[1] <= max[1] + 108
                        })
                    })
                });
                if hits_building {
                    continue;
                }
                // Do not open a quarry inside hostile weapons reach.
                let unsafe_patch = (0..self.units.len()).any(|enemy| {
                    let Some(reach) = armed_hostile(self, enemy, side, RangeUnitKind::Crawler)
                    else {
                        return false;
                    };
                    let ep = self.units[enemy].motion.pos.map(fx::Fx::to_int_trunc);
                    let dx = i64::from(ep[0] - cx);
                    let dz = i64::from(ep[2] - cz);
                    let safe_margin = i64::from(reach).max(350) + 180;
                    dx * dx + dz * dz <= safe_margin * safe_margin
                });
                if unsafe_patch {
                    continue;
                }

                let sv = self.survey_geology(min, max, 1);
                if sv.columns < 25 || sv.total_raw_iu() == 0 {
                    continue;
                }
                let (mode, score) = match doctrine {
                    AiDoctrine::TechSurge => (
                        MiningMode::Quarry,
                        sv.expected_mass_iu
                            .saturating_add(sv.expected_energy_boost.saturating_mul(2_500)),
                    ),
                    AiDoctrine::Blitz if sv.ore_raw_iu() > 0 => (
                        MiningMode::OreOnly,
                        sv.ore_raw_iu()
                            .saturating_mul(4)
                            .saturating_add(sv.expected_mass_iu),
                    ),
                    AiDoctrine::Blitz
                    | AiDoctrine::Industrial
                    | AiDoctrine::Fortress
                    | AiDoctrine::Adaptive => (
                        MiningMode::Quarry,
                        sv.expected_mass_iu
                            .saturating_add(sv.expected_energy_boost.saturating_mul(600)),
                    ),
                };
                let key = (score, std::cmp::Reverse(idx));
                if best.is_none_or(|(bk, _, _, _)| key > bk) {
                    best = Some((key, min, max, mode));
                }
            }

            if let Some((_, min, max, mode)) = best {
                let _ = self.create_ai_mining_region(
                    side,
                    min,
                    max,
                    mode,
                    DeliveryTarget::Dock(anchor_dock as u16),
                );
            }
        }

        // Bind unassigned non-salvaging crawlers on `side` to active side regions,
        // balancing worker counts deterministically.
        for (rank, &cid) in living_crawlers.iter().enumerate() {
            if self.hauling(cid) || self.unit_mining_region(cid).is_some() {
                continue;
            }
            if matches!(
                self.battle.actors[cid].order,
                battle::Order::Reclaim(face) if self.has_reclaimable_near(cid, face)
            ) {
                continue;
            }
            let allow_salvage = rank >= 1 || doctrine == AiDoctrine::Fortress;
            if allow_salvage && self.safe_salvage_target(cid, side).is_some() {
                continue;
            }
            let pos = self.units[cid].motion.pos.map(fx::Fx::to_int_trunc);
            let target_rid = self
                .mining_regions()
                .iter()
                .filter(|r| r.allied == side && !r.paused && !r.finishing)
                .min_by_key(|r| {
                    let c = r.center();
                    let dx = i64::from(c[0] - pos[0]);
                    let dz = i64::from(c[1] - pos[2]);
                    let workers = self.mining_region_crawler_count(r.id) as i64;
                    (workers, dx * dx + dz * dz, r.id)
                })
                .map(|r| r.id);
            if let Some(rid) = target_rid {
                let _ = self.bind_ai_crawler_to_region(cid, rid);
            }
        }
    }

    fn assign_ai_crawlers(&mut self, side: bool) {
        if self.faction(side).is_some_and(|f| f.replicates()) {
            // Frontier crawlers share the player's prospecting policy, including
            // the protection for explicit orders and manual mining regions.
            return;
        }
        let doctrine = self
            .economic_rules()
            .ai
            .as_ref()
            .map_or(AiDoctrine::Adaptive, |p| p.doctrine_for(side));
        self.plan_ai_mining_region(side, doctrine);
        let crawlers: Vec<_> = self
            .units
            .iter()
            .enumerate()
            .filter_map(|(id, u)| {
                (self.allied(id) == side
                    && u.status.alive
                    && u.kind == RangeUnitKind::Crawler
                    && !self.idle_enemy(id)
                    && !self.hauling(id)
                    && self.unit_mining_region(id).is_none())
                .then_some(id)
            })
            .collect();
        for (rank, id) in crawlers.into_iter().enumerate() {
            match self.battle.actors[id].order {
                // Keep the requested column while travelling and while the
                // drill can still cut it. Otherwise recomputing around the
                // moving crawler shifts the destination every AI interval.
                battle::Order::Dig(face)
                    if face[0] >= 0
                        && face[2] >= 0
                        && (face[0] as u32) < self.world.nx
                        && (face[2] as u32) < self.world.nz
                        && self.world.column_ceiling(face[0] as u32, face[2] as u32) > 1 =>
                {
                    continue;
                }
                battle::Order::Reclaim(face) if self.has_reclaimable_near(id, face) => continue,
                _ => {}
            }
            // Keep rank 0 on steady quarry mining unless Fortress doctrine has a
            // safe high-value wreck right outside the base; secondary crawlers
            // opportunistically salvage safe battlefield wrecks in all doctrines.
            let allow_salvage = rank >= 1 || doctrine == AiDoctrine::Fortress;
            if allow_salvage {
                if let Some(wreck) = self.safe_salvage_target(id, side) {
                    if self.battle.actors[id].order != battle::Order::Reclaim(wreck) {
                        self.economy_ai_order(id, battle::Order::Reclaim(wreck), side);
                    }
                    continue;
                }
            }
            if let Some(face) = self.economic_face(id) {
                if self.battle.actors[id].order != battle::Order::Dig(face) {
                    self.economy_ai_order(id, battle::Order::Dig(face), side);
                }
            }
        }
    }

    fn sync_ai_drone_quotas(&mut self, side: bool) {
        let has_drones = self.units.iter().enumerate().any(|(id, u)| {
            self.allied(id) == side && u.status.alive && u.kind == RangeUnitKind::SkobaDrone
        });
        if !has_drones {
            return;
        }
        let store_held = self.side_store(side).map_or(0, |(h, _)| h);
        let crawler_held = (0..self.units.len()).any(|id| {
            self.allied(id) == side
                && self.units[id].status.alive
                && self.units[id].kind == RangeUnitKind::Crawler
                && self.tank_held(id).unwrap_or(0) > 0
        });
        if store_held == 0 && !crawler_held {
            return;
        }
        let desired_quota = self.economic_rules().greben_crew_drones.max(8);
        let to_enable: Vec<usize> = self
            .construction_sites()
            .into_iter()
            .filter(|s| !s.complete && s.allied == side && s.quota == 0)
            .map(|s| s.id)
            .collect();
        for site_id in to_enable {
            self.set_construction_quota_inner(site_id, desired_quota);
        }
    }

    pub(super) fn blocks_mining_face(&self, x: i32, z: i32, building_pad: i32) -> bool {
        self.units.iter().enumerate().any(|(u_idx, u)| {
            if !u.status.alive || !u.kind.emplacement() {
                return false;
            }
            let (lo, hi) = u.bounds();
            if x >= lo[0] - building_pad
                && x < hi[0] + building_pad
                && z >= lo[2] - building_pad
                && z < hi[2] + building_pad
            {
                return true;
            }
            if let Some(plan) = super::economy::produce::kil_plan(u.kind) {
                // A point cut must leave the entire swept doorway intact.
                // Reserving the width of the whole hall plus 16 m here
                // starved a commander on the shoulder of a T1 gate.
                let (bay_lo, bay_hi) = super::economy::produce::factory_bay(u, plan);
                let axis = if u.pose.x.x.raw().abs() >= u.pose.x.z.raw().abs() { 0 } else { 2 };
                let lateral = 2 - axis;
                let p = [x, 0, z];
                let front = if axis == 0 { u.pose.x.x.raw() } else { u.pose.x.z.raw() };
                let ahead = if front > 0 {
                    (lo[axis] - 520..lo[axis]).contains(&p[axis])
                } else {
                    (hi[axis]..hi[axis] + 520).contains(&p[axis])
                };
                if ahead
                    && p[lateral] >= bay_lo[lateral] - building_pad
                    && p[lateral] < bay_hi[lateral] + building_pad
                {
                    return true;
                }
            }
            self.greben_crawler_bays(u_idx).is_some_and(|bays| {
                bays.iter().any(|b| {
                    let bx = i64::from(x - b[0]);
                    let bz = i64::from(z - b[1]);
                    bx * bx + bz * bz < 100 * 100
                })
            })
        })
    }

    pub(super) fn economic_face(&self, id: usize) -> Option<[i32; 3]> {
        self.economic_face_tethered(id, None)
    }

    fn economic_face_tethered(
        &self,
        id: usize,
        tether: Option<([i32; 2], i64)>,
    ) -> Option<[i32; 3]> {
        let at = self.units[id].motion.ground_pos().map(|v| v.to_int_trunc());
        let is_crawler = self.units[id].kind == modding::range::RangeUnitKind::Crawler;
        let cut_radius = self.mining.as_ref()?.data().kind(self.units[id].kind)?.dig_radius as i32;
        let building_pad = cut_radius.max(if is_crawler { 48 } else { 16 });
        let offsets: &[[i32; 2]] = if is_crawler {
            &[
                [0, 90],
                [0, -90],
                [90, 0],
                [-90, 0],
                [140, 80],
                [-140, 80],
                [140, -80],
                [-140, -80],
                [0, 150],
                [0, -150],
                [150, 0],
                [-150, 0],
                [180, 120],
                [-180, 120],
                [180, -120],
                [-180, -120],
                [0, 220],
                [0, -220],
                [220, 0],
                [-220, 0],
                [220, 160],
                [-220, 160],
                [220, -160],
                [-220, -160],
            ]
        } else {
            &[
                [0, 90],
                [0, -90],
                [90, 0],
                [-90, 0],
                [140, 80],
                [-140, 80],
                [140, -80],
                [-140, -80],
                [0, 170],
                [0, -170],
                [170, 0],
                [-170, 0],
                [210, 120],
                [-210, 120],
                [210, -120],
                [-210, -120],
            ]
        };
        // Do not undermine the actor, any building, or a Greben unloading bay.
        // Score valid columns deterministically by geological richness vs
        // distance so miners naturally gravitate to rock/concrete/gravel veins
        // while breaking equal-material ties identically to index 0 ([0, 90]).
        let mut best: Option<((i64, i64), [i32; 3])> = None;
        for (idx, &[dx, dz]) in offsets.iter().enumerate() {
            let x = at[0] + dx;
            let z = at[2] + dz;
            if x < 2 || z < 2 || x >= self.size[0] as i32 - 2 || z >= self.size[2] as i32 - 2 {
                continue;
            }
            if self.near_allied_rail([x, at[1], z], self.allied(id)) {
                continue;
            }
            if let Some((anchor, max_r)) = tether {
                let tx = i64::from(x - anchor[0]);
                let tz = i64::from(z - anchor[1]);
                if tx * tx + tz * tz > max_r * max_r {
                    continue;
                }
            }
            if self.blocks_mining_face(x, z, building_pad) {
                continue;
            }
            // A tree's crown is not the ground. Limit the probe to a short
            // range around the machine and seek an actual solid cell below.
            let top = (motion::floor(&self.world, x, z) - 1)
                .min(at[1] - 1)
                .clamp(1, self.size[1] as i32 - 2);
            for y in ((top - 32).max(1)..=top).rev() {
                let material = self.world.material(x as u32, y as u32, z as u32);
                if material != 0 {
                    let score_mat = |mat: u16| -> i64 {
                        let raw = self.matter.economy.per_voxel(mat);
                        if let Some(econ) = self.mining.as_ref().map(|m| m.data()) {
                            if let Some((num, den, p_per_m)) = econ.conversion_for(mat) {
                                let mass = (u128::from(raw) * u128::from(num)
                                    / u128::from(den.max(1)))
                                    as i64;
                                let energy_equiv =
                                    (u128::from(raw) * u128::from(p_per_m) / 4_000) as i64;
                                return mass + energy_equiv;
                            }
                        }
                        raw as i64
                    };
                    let mut yield_score = score_mat(material);
                    if is_crawler {
                        for depth in [10i32, 22] {
                            let sub_y = (y - depth).max(1) as u32;
                            let sub_mat = self.world.material(x as u32, sub_y, z as u32);
                            if sub_mat != 0 {
                                yield_score = yield_score.max(score_mat(sub_mat));
                            }
                        }
                    }
                    let dist = ((i64::from(dx) * i64::from(dx) + i64::from(dz) * i64::from(dz))
                        as u64)
                        .isqrt() as i64;
                    let key = (yield_score * 100 - dist * 4, -(idx as i64));
                    if best.is_none_or(|(best_key, _)| key > best_key) {
                        best = Some((key, [x, y, z]));
                    }
                    break;
                }
            }
        }
        best.map(|(_, face)| face)
    }

    fn desired_ai_building(
        &self,
        side: bool,
        commander: usize,
        doctrine: AiDoctrine,
        policy: Option<&modding::range_economy::EconomicAi>,
        available: u64,
        shortage: bool,
    ) -> Option<RangeUnitKind> {
        let mut factory_count = 0usize;
        let mut highest_tier = 0u8;
        let mut base_exists = false;
        let mut greben_exists = false;
        let mut p1_count = 0usize;
        let mut p2_count = 0usize;
        let mut p3_count = 0usize;
        let mut pryaha_count = 0usize;
        let mut t1_turrets = 0usize;
        let mut t2_turrets = 0usize;
        let mut t3_turrets = 0usize;
        let mut miners = 0usize;
        let mut fighters = 0usize;
        let mut enemy_air_or_drones = false;

        for (id, u) in self.units.iter().enumerate() {
            if !u.status.alive {
                continue;
            }
            if self.allied(id) != side {
                // Only armed aerial/hover combatants warrant AA defenses; an
                // unarmed Skoba construction drone must not trigger AA spam.
                if !self.idle_enemy(id)
                    && u.status.weapon
                    && matches!(
                        u.kind,
                        RangeUnitKind::AegisVortexT1
                            | RangeUnitKind::Iris
                            | RangeUnitKind::NimbusT4
                    )
                {
                    enemy_air_or_drones = true;
                }
                continue;
            }
            if u.kind == RangeUnitKind::Crawler {
                miners += 1;
            } else if combat_unit(u) {
                fighters += 1;
            } else if u.kind == RangeUnitKind::PryahaT4 {
                pryaha_count += 1;
            }
            if self.unit_under_construction(id) {
                continue;
            }
            let tier = factory_tier_num(u.kind);
            if tier > 0 {
                factory_count += 1;
                highest_tier = highest_tier.max(tier);
            }
            match u.kind {
                RangeUnitKind::Base => base_exists = true,
                RangeUnitKind::GrebenStorage => greben_exists = true,
                RangeUnitKind::PowerPlantT1 => p1_count += 1,
                RangeUnitKind::PowerPlantT2 => p2_count += 1,
                RangeUnitKind::PowerPlantT3 => p3_count += 1,
                RangeUnitKind::TurretT1 => t1_turrets += 1,
                RangeUnitKind::TurretT2 | RangeUnitKind::ArtilleryTurretT2 => t2_turrets += 1,
                RangeUnitKind::ArtilleryTurretT3 | RangeUnitKind::RazlomT3 => t3_turrets += 1,
                _ => {}
            }
        }
        let _ = commander;
        let dock_exists = base_exists || greben_exists;
        let combat_exists = fighters > 0;
        let cost = |k: RangeUnitKind| self.construction_cost(k).unwrap_or(u64::MAX);
        let prod_cost = |k: RangeUnitKind| self.production_cost(k).unwrap_or(0);
        let max_factories = policy.map_or(2, |p| usize::from(p.max_factories));
        let policy_miners = policy.map_or(1, |p| usize::from(p.mining_crawlers));
        let exp_fighters = policy.map_or(2, |p| usize::from(p.expansion_combat_units));

        // A frontier opening needs a powered drill or a subspace coupler.
        // The human replicator already starts its own Greben. CPU seats go
        // through this planner and otherwise postpone it until two factories.
        // Never strand an unfunded landing or override an active project.
        if !greben_exists
            && self.faction(side).is_some_and(|f| f != modding::range_frontier::Faction::Mycelium)
            && self.construction_cost(RangeUnitKind::GrebenStorage).is_some()
        {
            if available >= cost(RangeUnitKind::GrebenStorage) && !self.construction_sites().iter().any(|s| {
                s.allied == side && s.kind == RangeUnitKind::GrebenStorage
                    && !s.complete && !s.destroyed && !s.cancelled
            }) {
                return Some(RangeUnitKind::GrebenStorage);
            }
            // The caller resumes eligible projects before consulting this
            // planner. Leave a poor landing free to drill for its first hub.
            if factory_count == 0 {
                return None;
            }
        }

        if factory_count == 0 {
            return Some(RangeUnitKind::KilFactoryT1);
        }

        match doctrine {
            AiDoctrine::Blitz => {
                if combat_exists && p1_count == 0 {
                    return Some(RangeUnitKind::PowerPlantT1);
                }
                if combat_exists && factory_count < 2 {
                    return Some(RangeUnitKind::KilFactoryT1);
                }
                if shortage {
                    return Some(if highest_tier >= 2 && dock_exists && p2_count == 0 {
                        RangeUnitKind::PowerPlantT2
                    } else {
                        RangeUnitKind::PowerPlantT1
                    });
                }
                if fighters >= 4 && !dock_exists {
                    return Some(RangeUnitKind::Base);
                }
                if dock_exists && t1_turrets == 0 && fighters >= 5 {
                    return Some(RangeUnitKind::TurretT1);
                }
                if dock_exists
                    && factory_count < max_factories.max(3)
                    && miners >= policy_miners
                    && fighters >= 6
                    && available
                        >= cost(RangeUnitKind::KilFactoryT1)
                            .saturating_add(prod_cost(RangeUnitKind::Tank))
                {
                    return Some(RangeUnitKind::KilFactoryT1);
                }
                if highest_tier >= 2
                    && p2_count == 0
                    && available >= cost(RangeUnitKind::PowerPlantT2)
                {
                    return Some(RangeUnitKind::PowerPlantT2);
                }
                None
            }
            AiDoctrine::Industrial => {
                if combat_exists && p1_count == 0 {
                    return Some(RangeUnitKind::PowerPlantT1);
                }
                if combat_exists && !greben_exists {
                    return Some(RangeUnitKind::GrebenStorage);
                }
                if shortage {
                    return Some(if highest_tier >= 2 && p2_count == 0 {
                        RangeUnitKind::PowerPlantT2
                    } else {
                        RangeUnitKind::PowerPlantT1
                    });
                }
                if !base_exists
                    && miners >= 1
                    && fighters >= 2
                    && available >= cost(RangeUnitKind::Base)
                {
                    return Some(RangeUnitKind::Base);
                }
                if t1_turrets == 0
                    && fighters >= 2
                    && available >= cost(RangeUnitKind::TurretT1)
                {
                    return Some(RangeUnitKind::TurretT1);
                }
                if factory_count < max_factories.max(4)
                    && miners >= policy_miners
                    && fighters >= exp_fighters
                    && available
                        >= cost(RangeUnitKind::KilFactoryT1)
                            .saturating_add(prod_cost(RangeUnitKind::Tank))
                {
                    return Some(RangeUnitKind::KilFactoryT1);
                }
                if highest_tier >= 2
                    && p2_count == 0
                    && available >= cost(RangeUnitKind::PowerPlantT2)
                {
                    return Some(RangeUnitKind::PowerPlantT2);
                }
                if highest_tier >= 3
                    && p3_count == 0
                    && pryaha_count == 0
                    && available >= cost(RangeUnitKind::PowerPlantT3)
                {
                    return Some(RangeUnitKind::PowerPlantT3);
                }
                None
            }
            AiDoctrine::TechSurge => {
                if combat_exists && !dock_exists {
                    return Some(RangeUnitKind::Base);
                }
                if shortage {
                    return Some(if dock_exists && p2_count == 0 {
                        RangeUnitKind::PowerPlantT2
                    } else {
                        RangeUnitKind::PowerPlantT1
                    });
                }
                if dock_exists
                    && p2_count == 0
                    && p3_count == 0
                    && (highest_tier >= 2 || miners >= 1)
                    && available >= cost(RangeUnitKind::PowerPlantT2)
                {
                    return Some(RangeUnitKind::PowerPlantT2);
                }
                if dock_exists && t1_turrets == 0 && fighters >= 2 {
                    return Some(RangeUnitKind::TurretT1);
                }
                if highest_tier >= 3
                    && p3_count == 0
                    && pryaha_count == 0
                    && available >= cost(RangeUnitKind::PowerPlantT3)
                {
                    return Some(RangeUnitKind::PowerPlantT3);
                }
                if highest_tier >= 2
                    && factory_count < max_factories
                    && miners >= policy_miners
                    && fighters >= 3
                    && available
                        >= cost(RangeUnitKind::KilFactoryT1)
                            .saturating_add(prod_cost(RangeUnitKind::Strider))
                {
                    return Some(RangeUnitKind::KilFactoryT1);
                }
                None
            }
            AiDoctrine::Fortress => {
                if combat_exists && t1_turrets == 0 {
                    return Some(RangeUnitKind::TurretT1);
                }
                if combat_exists && !dock_exists {
                    return Some(RangeUnitKind::Base);
                }
                if shortage {
                    return Some(if dock_exists && p2_count == 0 {
                        RangeUnitKind::PowerPlantT2
                    } else {
                        RangeUnitKind::PowerPlantT1
                    });
                }
                if dock_exists
                    && t1_turrets < 2
                    && fighters >= 1
                    && available >= cost(RangeUnitKind::TurretT1)
                {
                    return Some(RangeUnitKind::TurretT1);
                }
                if dock_exists
                    && p2_count == 0
                    && miners >= policy_miners
                    && available >= cost(RangeUnitKind::PowerPlantT2)
                {
                    return Some(RangeUnitKind::PowerPlantT2);
                }
                if enemy_air_or_drones
                    && t2_turrets == 0
                    && dock_exists
                    && available >= cost(RangeUnitKind::TurretT2)
                {
                    return Some(RangeUnitKind::TurretT2);
                }
                if dock_exists && miners >= policy_miners && t2_turrets < 2 {
                    let next_t2 = if t2_turrets == 0 {
                        RangeUnitKind::TurretT2
                    } else {
                        RangeUnitKind::ArtilleryTurretT2
                    };
                    if available >= cost(next_t2) {
                        return Some(next_t2);
                    }
                }
                if factory_count < max_factories
                    && miners >= policy_miners
                    && fighters >= exp_fighters
                    && available
                        >= cost(RangeUnitKind::KilFactoryT1)
                            .saturating_add(prod_cost(RangeUnitKind::Tank))
                {
                    return Some(RangeUnitKind::KilFactoryT1);
                }
                if highest_tier >= 3
                    && p3_count == 0
                    && pryaha_count == 0
                    && available >= cost(RangeUnitKind::PowerPlantT3)
                {
                    return Some(RangeUnitKind::PowerPlantT3);
                }
                if highest_tier >= 3 && t3_turrets < 2 {
                    let next_t3 = if t3_turrets == 0 {
                        RangeUnitKind::ArtilleryTurretT3
                    } else {
                        RangeUnitKind::RazlomT3
                    };
                    if available >= cost(next_t3) {
                        return Some(next_t3);
                    }
                }
                None
            }
            AiDoctrine::Adaptive => {
                if combat_exists && t1_turrets == 0 {
                    return Some(RangeUnitKind::TurretT1);
                }
                if combat_exists && !dock_exists {
                    // A crawler without a dock can fill up but never deliver.
                    // The base also supplies the construction power that the
                    // starting commander alone cannot provide at full rate.
                    return Some(RangeUnitKind::Base);
                }
                if shortage {
                    return Some(if highest_tier >= 2 && p2_count == 0 {
                        RangeUnitKind::PowerPlantT2
                    } else {
                        RangeUnitKind::PowerPlantT1
                    });
                }
                if policy.is_some_and(|_| {
                    factory_count == 1
                        && factory_count < max_factories
                        && miners >= policy_miners
                        && fighters >= exp_fighters
                }) && available
                    >= cost(RangeUnitKind::KilFactoryT1)
                        .saturating_add(prod_cost(RangeUnitKind::Tank))
                {
                    return Some(RangeUnitKind::KilFactoryT1);
                }
                if factory_count >= 2
                    && !greben_exists
                    && fighters >= 3
                    && miners >= policy_miners
                    && available
                        >= cost(RangeUnitKind::GrebenStorage)
                            .saturating_add(prod_cost(RangeUnitKind::Strider))
                {
                    return Some(RangeUnitKind::GrebenStorage);
                }
                if highest_tier >= 2
                    && p2_count == 0
                    && p3_count == 0
                    && fighters >= 3
                    && available >= cost(RangeUnitKind::PowerPlantT2)
                {
                    return Some(RangeUnitKind::PowerPlantT2);
                }
                if enemy_air_or_drones
                    && t2_turrets == 0
                    && highest_tier >= 2
                    && available >= cost(RangeUnitKind::TurretT2)
                {
                    return Some(RangeUnitKind::TurretT2);
                }
                if highest_tier >= 2
                    && t2_turrets == 0
                    && fighters >= 4
                    && available
                        >= cost(RangeUnitKind::TurretT2)
                            .saturating_add(prod_cost(RangeUnitKind::Strider))
                {
                    return Some(RangeUnitKind::TurretT2);
                }
                if policy.is_some_and(|_| {
                    factory_count < max_factories
                        && highest_tier >= 2
                        && miners >= policy_miners
                        && fighters >= 4
                }) && available
                    >= cost(RangeUnitKind::KilFactoryT1)
                        .saturating_add(prod_cost(RangeUnitKind::Strider))
                {
                    return Some(RangeUnitKind::KilFactoryT1);
                }
                if highest_tier >= 3
                    && p3_count == 0
                    && pryaha_count == 0
                    && fighters >= 5
                    && available >= cost(RangeUnitKind::PowerPlantT3)
                {
                    return Some(RangeUnitKind::PowerPlantT3);
                }
                None
            }
        }
    }

    fn ai_factory_upgrade_plan(
        &self,
        factory: usize,
        side: bool,
        doctrine: AiDoctrine,
        factory_count: usize,
        miners: usize,
        fighters: usize,
    ) -> Option<(RangeUnitKind, u64)> {
        if !self.economic_rules().timed_upgrades {
            return None;
        }
        let current = self.units.get(factory)?.kind;
        let next = next_factory_tier(current)?;
        if !self
            .mining
            .as_ref()
            .is_some_and(|m| m.data().produces(current, next))
        {
            return None;
        }
        // Only upgrade one factory at a time per side so combat production never stops completely
        // when multiple factories exist.
        if self.units.iter().enumerate().any(|(id, u)| {
            self.allied(id) == side && u.status.alive && self.factory_upgrading(id)
        }) {
            return None;
        }
        let dock_exists = self.units.iter().enumerate().any(|(id, u)| {
            self.allied(id) == side
                && u.status.alive
                && !self.unit_under_construction(id)
                && matches!(u.kind, RangeUnitKind::Base | RangeUnitKind::GrebenStorage)
        });
        if !dock_exists {
            return None;
        }
        let has_mid_power = self.units.iter().enumerate().any(|(id, u)| {
            self.allied(id) == side
                && u.status.alive
                && !self.unit_under_construction(id)
                && matches!(
                    u.kind,
                    RangeUnitKind::PowerPlantT2
                        | RangeUnitKind::PowerPlantT3
                        | RangeUnitKind::PryahaT4
                )
        });
        let ready = match (next, doctrine) {
            (RangeUnitKind::KilFactoryT2, AiDoctrine::TechSurge) => miners >= 1 && fighters >= 1,
            (RangeUnitKind::KilFactoryT2, AiDoctrine::Fortress | AiDoctrine::Industrial) => {
                miners >= 2 && fighters >= 2
            }
            (RangeUnitKind::KilFactoryT2, AiDoctrine::Blitz) => {
                factory_count >= 2 && miners >= 2 && fighters >= 6
            }
            (RangeUnitKind::KilFactoryT2, AiDoctrine::Adaptive) => {
                factory_count >= 2 && miners >= 2 && fighters >= 3
            }
            (RangeUnitKind::KilFactoryT3, AiDoctrine::TechSurge) => {
                has_mid_power && miners >= 1 && fighters >= 2
            }
            (RangeUnitKind::KilFactoryT3, AiDoctrine::Fortress | AiDoctrine::Industrial) => {
                miners >= 2 && fighters >= 4
            }
            (RangeUnitKind::KilFactoryT3, AiDoctrine::Blitz) => miners >= 2 && fighters >= 9,
            (RangeUnitKind::KilFactoryT3, AiDoctrine::Adaptive) => miners >= 2 && fighters >= 5,
            (RangeUnitKind::KilFactoryT4, AiDoctrine::TechSurge) => {
                has_mid_power && miners >= 2 && fighters >= 3
            }
            (RangeUnitKind::KilFactoryT4, _) => has_mid_power && miners >= 2 && fighters >= 7,
            _ => false,
        };
        if !ready {
            return None;
        }
        let at = self.units[factory].at;
        let yaw = (self.units[factory].motion.drive.head.rem_euclid(fx::angle::FULL)
            / (fx::angle::FULL / 4)) as u8;
        if crate::blast::placement::Validator::default()
            .runtime_except(self, next, at, yaw, Some(factory))
            .is_err()
        {
            return None;
        }
        let full_cost = self.production_cost(next)?;
        let body_held = self.matter.economy.ledger.held(self.matter.body_container(factory));
        let delta = full_cost.saturating_sub(body_held);
        // Factory upgrades stream payment per tick over 3–10s while mining continues,
        // so committing at 40–50% of `delta` (+ defender reserve) avoids endless T1 tank drain.
        let downpayment = if doctrine == AiDoctrine::TechSurge {
            delta.saturating_mul(2) / 5
        } else {
            (delta / 2).saturating_add(self.production_cost(RangeUnitKind::Tank).unwrap_or(0) / 2)
        };
        Some((next, downpayment))
    }

    fn should_upgrade_ai_factory(
        &self,
        factory: usize,
        side: bool,
        doctrine: AiDoctrine,
        factory_count: usize,
        miners: usize,
        fighters: usize,
        available: u64,
    ) -> Option<RangeUnitKind> {
        let (next, downpayment) = self.ai_factory_upgrade_plan(
            factory,
            side,
            doctrine,
            factory_count,
            miners,
            fighters,
        )?;
        (available >= downpayment).then_some(next)
    }

    pub(super) fn economic_ai_phase(&mut self) {
        let interval = self
            .economic_rules()
            .ai
            .as_ref()
            .map_or(INTERVAL, |p| p.decision_ticks);
        if self.tick % interval != 0
            || self.battle.phase != battle::Phase::Fighting
            || self
                .mining
                .as_ref()
                .and_then(|m| m.data().production.as_ref())
                .is_none()
        {
            return;
        }
        for side in [false, true] {
            if self.faction(side) == Some(modding::range_frontier::Faction::Mycelium) {
                // Captured combat units keep their normal tactical controller.
                continue;
            }
            if side && !self.battle.autonomous {
                continue;
            }
            let Some(commander) = (0..self.units.len()).find(|&id| {
                self.units[id].kind == RangeUnitKind::Commander
                    && self.units[id].status.alive
                    && self.allied(id) == side
                    && !self.idle_enemy(id)
            }) else {
                self.economy_without_commander(side);
                continue;
            };
            let origin = self.units[commander].motion.pos.map(|v| v.to_int_trunc());
            // Do not insist on economic work while an enemy is in immediate range.
            let threatened = if let Some(enemy) = (0..self.units.len())
                .filter_map(|id| {
                    let reach = armed_hostile(self, id, side, RangeUnitKind::Commander)?;
                    let p = self.units[id].motion.pos;
                    let dx = i64::from(p[0].to_int_trunc() - origin[0]);
                    let dz = i64::from(p[2].to_int_trunc() - origin[2]);
                    let d = dx * dx + dz * dz;
                    // A small keep margin prevents repeatedly abandoning and
                    // resuming construction when a target straddles range.
                    let keep = i64::from(
                        self.battle.actors[commander].order == battle::Order::Attack(id),
                    ) * 100;
                    let detect = i64::from(reach).clamp(350, 1200) + keep;
                    (d <= detect * detect).then_some((d, id))
                })
                .min_by_key(|&(d, id)| (d, id))
                .map(|(_, id)| id)
            {
                if self.battle.actors[commander].order != battle::Order::Attack(enemy) {
                    self.economy_ai_order(commander, battle::Order::Attack(enemy), side);
                }
                true
            } else {
                false
            };
            let factories = self.economic_factories(side);
            let primary_factory = factories.first().copied();
            let policy = self.economic_rules().ai.clone();
            let doctrine = policy
                .as_ref()
                .map_or(AiDoctrine::Adaptive, |p| p.doctrine_for(side));
            let factory_count = factories.len();
            let miners = self
                .units
                .iter()
                .enumerate()
                .filter(|(id, u)| {
                    self.allied(*id) == side && u.status.alive && u.kind == RangeUnitKind::Crawler
                })
                .count();
            let fighters = self
                .units
                .iter()
                .enumerate()
                .filter(|(id, u)| self.allied(*id) == side && combat_unit(u))
                .count();
            let available = self.commander_accessible_matter(commander);
            let networks = self.construction_power_networks();
            let shortage = policy.as_ref().is_some_and(|p| {
                factories
                    .iter()
                    .filter_map(|&id| networks.get(id).copied().flatten())
                    .any(|(g, d)| {
                        d > 0
                            && u128::from(g) * 100
                                < u128::from(d) * u128::from(p.min_power_percent)
                    })
            });
            let combat_exists = fighters > 0;
            let dock_exists = self.units.iter().enumerate().any(|(id, u)| {
                self.allied(id) == side
                    && u.status.alive
                    && matches!(u.kind, RangeUnitKind::Base | RangeUnitKind::GrebenStorage)
                    && !self.unit_under_construction(id)
            });
            if !threatened {
                if let Some(blocked_factory) = factories.iter().copied().find(|&factory| {
                    self.production_progress(factory)
                        .is_some_and(|(ticks, needed, paid, price)| {
                            ticks >= needed && paid >= price
                        })
                        && self
                            .production_queue(factory)
                            .and_then(|q| q.first().copied())
                            .is_some_and(|kind| self.free_spot(factory, kind, side).is_none())
                }) {
                    let f = &self.units[blocked_factory];
                    let (lo, hi) = f.bounds();
                    let (clo, chi) = self.units[commander].bounds();
                    let fx = f.pose.x.x.raw();
                    let fz = f.pose.x.z.raw();
                    let in_lane = if fx.abs() >= fz.abs() {
                        clo[2] < hi[2]
                            && lo[2] < chi[2]
                            && (i64::from(origin[0] - f.at[0]) * fx < 0)
                            && (origin[0] - f.at[0]).abs() < 800
                    } else {
                        clo[0] < hi[0]
                            && lo[0] < chi[0]
                            && (i64::from(origin[2] - f.at[2]) * fz < 0)
                            && (origin[2] - f.at[2]).abs() < 800
                    };
                    if in_lane {
                        let own = motion::Obstacle::of(
                            &self.units[commander].motion,
                            &self.units[commander].body,
                        );
                        let building = motion::Obstacle::of(&f.motion, &f.body);
                        if own.penetration(&building) > fx::Fx::from_int(2) {
                            // A path search cannot start inside a hull. Back
                            // straight out first; normal collision checks
                            // accept only steps that reduce penetration.
                            let heading = self.units[commander].motion.drive.head;
                            let dx = i64::from(origin[0] - f.at[0]);
                            let dz = i64::from(origin[2] - f.at[2]);
                            let dot = i128::from(dx)
                                * i128::from(fx::angle::cos(heading).raw())
                                + i128::from(dz)
                                    * i128::from(fx::angle::sin(heading).raw());
                            let throttle = if dot >= 0 { 1 } else { -1 };
                            let aim = [
                                origin[0].clamp(0, self.size[0] as i32 - 1),
                                origin[1].clamp(0, self.size[1] as i32 - 1),
                                origin[2].clamp(0, self.size[2] as i32 - 1),
                            ];
                            let order = battle::Order::Pilot {
                                throttle,
                                turn: 0,
                                aim,
                                fire: false,
                            };
                            if self.battle.actors[commander].order != order {
                                self.economy_ai_order(commander, order, side);
                            }
                            continue;
                        }
                        if self.battle.actors[commander].order != battle::Order::Move
                            || self.units[commander].motion.destination.is_none()
                        {
                            let mut to = [origin[0], origin[2]];
                            let axis = if fx.abs() >= fz.abs() { 1 } else { 0 };
                            let mid = if axis == 0 { f.at[0] } else { f.at[2] };
                            let sign = if to[axis] >= mid { 1 } else { -1 };
                            let max =
                                self.size[if axis == 0 { 0 } else { 2 }] as i32 - 100;
                            to[axis] = (to[axis] + sign * 300).clamp(100, max.max(100));
                            // Back away from the gate as well as moving
                            // sideways; a large commander can otherwise
                            // begin its route already touching the factory.
                            let forward_axis = 1 - axis;
                            let forward = if forward_axis == 0 { fx } else { fz };
                            let max_forward = self.size
                                [if forward_axis == 0 { 0 } else { 2 }]
                                as i32
                                - 100;
                            to[forward_axis] = (to[forward_axis]
                                - 240 * forward.signum() as i32)
                                .clamp(100, max_forward.max(100));
                            self.economy_ai_move(commander, to, side);
                        }
                        continue;
                    }
                }
                // Also fan out any parked allied vehicles (e.g. an opening Tank
                // waiting outside auto-attack range) from active factory gates
                // so a following Crawler or heavy hull is never trapped in LAUNCH_CLEARANCE.
                for &fid in &factories {
                    if self.production_queue(fid).is_none()
                        && self.factory_exiting_unit(fid).is_none()
                    {
                        continue;
                    }
                    let f = &self.units[fid];
                    let (flo, fhi) = f.bounds();
                    let fx = f.pose.x.x.raw();
                    let fz = f.pose.x.z.raw();
                    let stagings: Vec<(usize, [i32; 2])> = (0..self.units.len())
                        .filter_map(|uid| {
                            if uid == commander || uid == fid || self.allied(uid) != side {
                                return None;
                            }
                            let u = &self.units[uid];
                            if !u.status.alive
                                || !u.status.engine
                                || u.kind.emplacement()
                                || u.kind == RangeUnitKind::SkobaDrone
                                || self.idle_enemy(uid)
                                || u.motion.destination.is_some()
                                || self.hauling(uid)
                                || self.unit_mining_region(uid).is_some()
                                || self.factory_launch_owner(uid).is_some()
                                || !matches!(
                                    self.battle.actors[uid].order,
                                    battle::Order::Auto | battle::Order::Move | battle::Order::Hold
                                )
                            {
                                return None;
                            }
                            let upos = u.motion.pos.map(fx::Fx::to_int_trunc);
                            let in_corridor = if fx.abs() >= fz.abs() {
                                let ahead = if fx > 0 {
                                    upos[0] < flo[0] && upos[0] > flo[0] - 620
                                } else {
                                    upos[0] > fhi[0] && upos[0] < fhi[0] + 620
                                };
                                ahead && (upos[2] - f.at[2]).abs() < 190
                            } else {
                                let ahead = if fz > 0 {
                                    upos[2] < flo[2] && upos[2] > flo[2] - 620
                                } else {
                                    upos[2] > fhi[2] && upos[2] < fhi[2] + 620
                                };
                                ahead && (upos[0] - f.at[0]).abs() < 190
                            };
                            if !in_corridor {
                                return None;
                            }
                            let mut to = [upos[0], upos[2]];
                            let lat_axis = if fx.abs() >= fz.abs() { 1 } else { 0 };
                            let f_lat = if lat_axis == 0 { f.at[0] } else { f.at[2] };
                            let sign = if uid % 2 == 0 { 1 } else { -1 };
                            let lat_max =
                                self.size[if lat_axis == 0 { 0 } else { 2 }] as i32 - 100;
                            to[lat_axis] = (f_lat + sign * 230).clamp(100, lat_max.max(100));
                            let fwd_axis = 1 - lat_axis;
                            let fwd_max =
                                self.size[if fwd_axis == 0 { 0 } else { 2 }] as i32 - 100;
                            let gate_front = if fwd_axis == 0 {
                                if fx > 0 { flo[0] - 420 } else { fhi[0] + 420 }
                            } else if fz > 0 {
                                flo[2] - 420
                            } else {
                                fhi[2] + 420
                            };
                            to[fwd_axis] = gate_front.clamp(100, fwd_max.max(100));
                            Some((uid, to))
                        })
                        .collect();
                    for (uid, to) in stagings {
                        self.economy_ai_move(uid, to, side);
                    }
                }
            }
            if !threatened {
                let sites = self.construction_sites();
                let pending = sites
                    .iter()
                    .find(|s| !s.complete && self.can_commander_build(commander, s.id));
                let desired = if let Some(project) = pending {
                    Some(project.kind)
                } else {
                    self.desired_ai_building(
                        side,
                        commander,
                        doctrine,
                        policy.as_ref(),
                        available,
                        shortage,
                    )
                };
                let mut site = sites
                    .iter()
                    .find(|s| {
                        // A real unfinished project takes precedence over choosing a new pad.
                        Some(s.kind) == desired
                            && !s.complete
                            && self.can_commander_build(commander, s.id)
                    })
                    .map(|s| s.id);
                if let Some(kind) = desired
                    .filter(|_| site.is_none() && self.commander_tool_tip(commander).is_some())
                {
                    // Bounded candidate search. Placement remains authoritative.
                    let opening_pad = (kind == RangeUnitKind::GrebenStorage
                        && self.faction(side).is_some() && factories.is_empty())
                        .then(|| self.suggested_greben_site(commander))
                        .flatten();
                    // Relax only hub distance when inner pads fill. Both passes
                    // keep the full foundation outside active launch corridors.
                    let safe = if side { -1 } else { 1 };
                    let pads = [
                        // Original 12 inner-ring pads (30..44 m) preserved first.
                        [-safe * 400, 0],
                        [safe * 400, 0],
                        [0, 360],
                        [0, -360],
                        [safe * 300, 0],
                        [safe * 440, 0],
                        [-safe * 300, 0],
                        [0, 300],
                        [0, -300],
                        [-safe * 440, 0],
                        [0, 440],
                        [0, -440],
                        // Outer industrial & defence pads (38..80 m, inside 120 m reach).
                        [-safe * 380, 380],
                        [-safe * 380, -380],
                        [safe * 380, 380],
                        [safe * 380, -380],
                        [-safe * 620, 0],
                        [safe * 620, 0],
                        [0, 620],
                        [0, -620],
                        [-safe * 560, 420],
                        [-safe * 560, -420],
                        [safe * 560, 420],
                        [safe * 560, -420],
                        [-safe * 800, 0],
                        [safe * 800, 0],
                        [0, 800],
                        [0, -800],
                    ];
                    let hub_reach = (self.commander_supply_reach() - 80).max(400);
                    let hub_reach2 = hub_reach * hub_reach;
                    'place: for pass in 0..2 {
                        let first = opening_pad.map(|[x, _, z]| [x - origin[0], z - origin[2]]);
                        for [dx, dz] in first.into_iter().chain(pads) {
                            let x = origin[0] + dx;
                            let z = origin[2] + dz;
                            if x < 1
                                || z < 1
                                || x >= self.size[0] as i32 - 1
                                || z >= self.size[2] as i32 - 1
                            {
                                continue;
                            }
                            if pass == 0 {
                                if let Some(pf) = primary_factory {
                                    let fp = self.units[pf].at;
                                    let hdx = i64::from(x - fp[0]);
                                    let hdz = i64::from(z - fp[2]);
                                    if hdx * hdx + hdz * hdz > hub_reach2 {
                                        continue;
                                    }
                                }
                            }
                            let at = [x, motion::floor(&self.world, x, z), z];
                            if self.industrial_pad_blocks_exit(side, kind, at) {
                                continue;
                            }
                            if let Some(id) = self.create_construction_site(kind, side, at) {
                                self.set_construction_quota_inner(id, 0);
                                site = Some(id);
                                break 'place;
                            }
                        }
                    }
                }
                self.sync_ai_drone_quotas(side);
                let cap = self.tank_fill(commander).map_or(0, |(_, cap)| cap);
                // Accumulate a working reserve before committing (full cost for T1/T2
                // projects, capped at 750–1200 M for multi-thousand-M capital sites so
                // expanding `Commander.tank` to 3000 M never causes 30s idle hoarding).
                // Keep printing through brief shortages unless solo-Commander stock hits 0
                // with >250 M still unpaid and no crawlers feeding `side_store`.
                let commit_cap = if miners >= 1 {
                    (cap / 4).max(75_000_000).min(cap)
                } else {
                    (cap * 2 / 5).max(110_000_000).min(cap)
                };
                if let Some(site) = site.filter(|&site| {
                    let s_info = self.construction_sites().into_iter().find(|s| s.id == site);
                    let rem = s_info.as_ref().map_or(0, |s| s.required.saturating_sub(s.delivered));
                    let keep_active = self.battle.actors[commander].order
                        == battle::Order::Build(site)
                        && (available > 0 || miners > 0 || rem <= 25_000_000);
                    keep_active || s_info.is_some_and(|_| available >= rem.min(commit_cap))
                }) {
                    if self.battle.actors[commander].order != battle::Order::Build(site) {
                        self.economy_ai_order(commander, battle::Order::Build(site), side);
                    }
                } else {
                    // If the side store is dry before crawlers unload and an active
                    // producer (`KilFactory` or `GrebenStorage`) is queued, keep the
                    // Commander digging within `commander_supply_reach` of that producer
                    // (avoiding boundary ping-pong and never starving `GrebenStorage`).
                    let store_held = self.side_store(side).map_or(0, |(h, _)| h);
                    let cmd_held = self.tank_held(commander).unwrap_or(0);
                    let tether_r = (self.commander_supply_reach() - 80).max(300);
                    let tether_r2 = tether_r * tether_r;
                    let dry_producer = (store_held < 25_000_000 && cmd_held >= 5_000_000)
                        .then(|| {
                            let grebens = (0..self.units.len()).filter(|&id| {
                                self.allied(id) == side
                                    && self.units[id].status.alive
                                    && self.units[id].kind == RangeUnitKind::GrebenStorage
                                    && !self.unit_under_construction(id)
                            });
                            factories
                                .iter()
                                .copied()
                                .chain(grebens)
                                .find(|&pid| self.production_queue(pid).is_some())
                        })
                        .flatten();
                    if let Some(pid) = dry_producer {
                        let f = &self.units[pid];
                        let fp = f.motion.pos.map(fx::Fx::to_int_trunc);
                        let dx = i64::from(origin[0] - fp[0]);
                        let dz = i64::from(origin[2] - fp[2]);
                        if dx * dx + dz * dz > tether_r2 {
                            let lat_axis = if f.pose.x.x.raw().abs() >= f.pose.x.z.raw().abs() {
                                2
                            } else {
                                0
                            };
                            let mut goal = [fp[0], fp[2]];
                            let gidx = usize::from(lat_axis == 2);
                            let gmax = self.size[lat_axis] as i32 - 120;
                            goal[gidx] = (goal[gidx] + 280).clamp(120, gmax.max(120));
                            self.economy_ai_move(commander, goal, side);
                        } else if let Some(face) =
                            self.economic_face_tethered(commander, Some(([fp[0], fp[2]], tether_r)))
                        {
                            if self.battle.actors[commander].order != battle::Order::Dig(face) {
                                self.economy_ai_order(commander, battle::Order::Dig(face), side);
                            }
                        }
                    } else if let Some(face) = self.economic_face(commander) {
                        if self.battle.actors[commander].order != battle::Order::Dig(face) {
                            self.economy_ai_order(commander, battle::Order::Dig(face), side);
                        }
                    }
                }
            }
            self.assign_ai_crawlers(side);
            let Some(first_factory) = primary_factory else {
                continue;
            };
            let defensive_need = self.units.iter().enumerate().any(|(id, u)| {
                if armed_hostile(self, id, side, RangeUnitKind::KilFactoryT1).is_none() {
                    return false;
                }
                let pos = u.motion.pos;
                let f = self.units[first_factory].motion.pos;
                let dx = i64::from(pos[0].to_int_trunc() - f[0].to_int_trunc());
                let dz = i64::from(pos[2].to_int_trunc() - f[2].to_int_trunc());
                let reach = policy
                    .as_ref()
                    .map_or(DEFENCE_RADIUS, |p| i64::from(p.defence_radius));
                dx * dx + dz * dz <= reach * reach
            });
            let field_defenders = self
                .units
                .iter()
                .enumerate()
                .filter(|(id, u)| self.allied(*id) == side && frontline_defender(u))
                .count();
            let need_defender = defensive_need && field_defenders < 2;

            // Auxiliary GrebenStorage queue: replenish drones and scale miners without
            // occupying combat factory slots.
            let base_miners = policy.as_ref().map_or(1, |p| usize::from(p.mining_crawlers));
            let target_miners = match doctrine {
                AiDoctrine::Industrial => {
                    if factory_count >= 3 {
                        base_miners.saturating_add(3).min(5)
                    } else {
                        base_miners.saturating_add(2).min(4)
                    }
                }
                AiDoctrine::Blitz => {
                    if dock_exists && fighters >= 4 {
                        base_miners
                    } else {
                        0
                    }
                }
                _ => {
                    if fighters >= 3 && factory_count >= 2 {
                        base_miners.saturating_add(1).min(4)
                    } else {
                        base_miners
                    }
                }
            };
            let greben_station = self.units.iter().enumerate().find_map(|(id, u)| {
                (self.allied(id) == side
                    && u.status.alive
                    && u.kind == RangeUnitKind::GrebenStorage
                    && !self.unit_under_construction(id))
                .then_some(id)
            });
            let mut reservations = MatterReservations::default();
            let mut greben_queued_miner = false;
            if let Some(gid) = greben_station.filter(|_| !self.faction(side).is_some_and(|f| f.replicates())) {
                let gq = self.production_queue(gid);
                if gq
                    .as_ref()
                    .is_some_and(|q| q.contains(&RangeUnitKind::Crawler))
                {
                    greben_queued_miner = true;
                } else if gq.is_none() && !need_defender && combat_exists {
                    let greben_available = self.producer_live_budget(gid, side, &reservations).0;
                    let live_drones = self
                        .units
                        .iter()
                        .enumerate()
                        .filter(|(id, u)| {
                            self.allied(*id) == side
                                && u.status.alive
                                && u.kind == RangeUnitKind::SkobaDrone
                        })
                        .count();
                    let want_drones = usize::from(self.economic_rules().greben_crew_drones);
                    if live_drones < want_drones
                        && self
                            .production_cost(RangeUnitKind::SkobaDrone)
                            .is_some_and(|c| greben_available >= c)
                    {
                        let debit = self
                            .production_quote(gid, RangeUnitKind::SkobaDrone)
                            .map_or(0, |(m, _, _)| m);
                        if self
                            .enqueue_product(gid, RangeUnitKind::SkobaDrone, side)
                            .accepted()
                        {
                            self.reserve_producer_order(gid, side, debit, &mut reservations);
                        }
                    } else if miners < target_miners
                        && self
                            .production_cost(RangeUnitKind::Crawler)
                            .is_some_and(|c| greben_available >= c)
                    {
                        let debit = self
                            .production_quote(gid, RangeUnitKind::Crawler)
                            .map_or(0, |(m, _, _)| m);
                        if self
                            .enqueue_product(gid, RangeUnitKind::Crawler, side)
                            .accepted()
                        {
                            greben_queued_miner = true;
                            self.reserve_producer_order(gid, side, debit, &mut reservations);
                        }
                    }
                }
            }

            let max_army = policy
                .as_ref()
                .map_or(MAX_ARMY, |p| usize::from(p.max_combat_units));
            let project_remaining: u64 = self
                .construction_sites()
                .iter()
                .filter(|s| !s.complete && self.can_commander_build(commander, s.id))
                .map(|s| s.required.saturating_sub(s.delivered))
                .sum();
            let mut queued_miners = usize::from(greben_queued_miner)
                + factories
                    .iter()
                    .filter(|&&fid| {
                        self.production_queue(fid)
                            .is_some_and(|q| q.contains(&RangeUnitKind::Crawler))
                    })
                    .count();
            let mut virtual_army = fighters;
            let (mut pryaha_exists, mut kupel_exists) =
                self.t4_support_present_or_queued(side, &factories);

            let mut saving_upgrade_claimed = false;
            for factory in factories {
                let queue = self.production_queue(factory);
                // A saved battle can already have an unfinished crawler when its
                // defender or its dock was lost. Refund it so the side can recover.
                if (!combat_exists || !dock_exists || need_defender)
                    && queue
                        .as_ref()
                        .is_some_and(|q| q.len() == 1 && q[0] == RangeUnitKind::Crawler)
                {
                    if self.cancel_product_preserving_matter(factory, commander, side) {
                        queued_miners = queued_miners.saturating_sub(1);
                    }
                }
                if self.production_queue(factory).is_some() {
                    continue;
                }
                let budget = self.producer_live_budget(factory, side, &reservations);
                let live_available = budget.0;
                if !need_defender && combat_exists {
                    if let Some(next_tier) = self.should_upgrade_ai_factory(
                        factory,
                        side,
                        doctrine,
                        factory_count,
                        miners,
                        virtual_army,
                        live_available,
                    ) {
                        let debit = self
                            .production_quote(factory, next_tier)
                            .map_or(0, |(m, _, _)| m);
                        if self.enqueue_product(factory, next_tier, side).accepted() {
                            self.reserve_producer_order(factory, side, debit, &mut reservations);
                            continue;
                        }
                    } else if !saving_upgrade_claimed
                        && self
                            .ai_factory_upgrade_plan(
                                factory,
                                side,
                                doctrine,
                                factory_count,
                                miners,
                                virtual_army,
                            )
                            .is_some_and(|(_, dp)| live_available >= dp / 2)
                    {
                        // Hold one ready lead factory briefly so streaming income crosses
                        // `downpayment` instead of draining the store on another T1 hull.
                        saving_upgrade_claimed = true;
                        continue;
                    }
                }
                let need_miner = dock_exists && miners + queued_miners < target_miners
                && !self.faction(side).is_some_and(|f| f.replicates());
                let planned_combat = self.select_combat_product_for_doctrine(
                    factory,
                    virtual_army,
                    Some(budget),
                    !combat_exists || need_defender,
                    doctrine,
                );
                let min_combat_cost = planned_combat
                    .and_then(|k| self.production_cost(k))
                    .or_else(|| self.production_cost(RangeUnitKind::Tank))
                    .map(|cost| {
                        if budget.1 > 0 {
                            cost.min(budget.1.saturating_mul(4) / 5)
                        } else {
                            cost
                        }
                    })
                    .unwrap_or(u64::MAX);
                let can_spend = need_defender
                    || !combat_exists
                    || need_miner
                    || live_available >= project_remaining.saturating_add(min_combat_cost);
                let allow_early_blitz = doctrine == AiDoctrine::Blitz && virtual_army < 4;
                if (virtual_army < max_army || (combat_exists && need_miner && !need_defender))
                    && can_spend
                    && (!combat_exists || dock_exists || need_defender || allow_early_blitz)
                {
                    let fkind = self.units[factory].kind;
                    let support_t4 = (!need_defender)
                        .then(|| {
                            self.select_t4_support_product(
                                fkind,
                                doctrine,
                                virtual_army,
                                live_available,
                                pryaha_exists,
                                kupel_exists,
                            )
                        })
                        .flatten();
                    let product = if !combat_exists || need_defender {
                        planned_combat
                    } else if need_miner
                        && greben_station.is_none()
                        && self
                            .mining
                            .as_ref()
                            .is_some_and(|m| m.data().produces(fkind, RangeUnitKind::Crawler))
                    {
                        Some(RangeUnitKind::Crawler)
                    } else if support_t4.is_some() {
                        support_t4
                    } else {
                        planned_combat
                    };
                    if let Some(product) = product {
                        let debit = self
                            .production_quote(factory, product)
                            .map_or(0, |(m, _, _)| m);
                        if self.enqueue_product(factory, product, side).accepted() {
                            self.reserve_producer_order(factory, side, debit, &mut reservations);
                            match product {
                                RangeUnitKind::Crawler => queued_miners += 1,
                                RangeUnitKind::PryahaT4 => pryaha_exists = true,
                                RangeUnitKind::KupelT4 => kupel_exists = true,
                                _ => virtual_army += 1,
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use modding::range::{RangeBlock, RangeLayout, RangeUnitDef};

    #[test]
    fn battle_room_handicap_initialises_each_side_and_survives_save() {
        let mut layout = modding::laboratory::Definition::stock().layout;
        layout.size = [1024, 256, 1024];
        layout.clear_max = [1023, 1023];
        layout.battle = true;
        layout.units = vec![
            RangeUnitDef { kind: RangeUnitKind::Commander, allied: true, at: [220, 16, 220], weapon: None },
            RangeUnitDef { kind: RangeUnitKind::Commander, allied: false, at: [804, 16, 804], weapon: None },
        ];
        layout.economy = Some(modding::range_economy::RangeEconomy::stock());
        layout.ready = Some(modding::range::RangeReady { commander_stock: 25_000_000, enemy_commander_stock: Some(75_000_000), ..Default::default() });
        let config = modding::explosion::ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
        let r = BlastRange::with_layout(config, layout).unwrap();
        assert_eq!(r.tank_held(0), Some(25_000_000));
        assert_eq!(r.tank_held(1), Some(75_000_000));
        assert!(r.matter.economy.ledger.balanced());
        let copy = BlastRange::restore(r.config, &r.snapshot()).expect("handicap save restores");
        assert_eq!(copy.tank_held(0), Some(25_000_000));
        assert_eq!(copy.tank_held(1), Some(75_000_000));
        assert_eq!(copy.state_hash(), r.state_hash());
    }

    fn battle_layout() -> RangeLayout {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.battle = true;
        layout.idle_enemies = false;
        layout.size = [3200, 256, 3200];
        layout.clear_min = [1, 1];
        layout.clear_max = [3199, 3199];
        layout.blocks = vec![
            RangeBlock {
                min: [0, 0, 0],
                max: [3200, 256, 3200],
                material: 0,
            },
            RangeBlock {
                min: [0, 0, 0],
                max: [3200, 16, 3200],
                material: 1,
            },
        ];
        layout.course = None;
        layout.shields.clear();
        layout.units = vec![
            RangeUnitDef {
                kind: RangeUnitKind::Commander,
                allied: true,
                at: [900, 16, 1600],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Commander,
                allied: false,
                at: [2300, 16, 1600],
                weapon: None,
            },
        ];
        layout.economy = Some(modding::range_economy::RangeEconomy::stock());
        layout
    }

    fn battle() -> BlastRange {
        let layout = battle_layout();
        let cfg = modding::explosion::ExplosionConfig::from_ron(include_str!(
            "../../../data/energy-cannon.ron"
        ))
        .unwrap();
        let mut r = BlastRange::with_layout(cfg, layout).unwrap();
        r.set_physics_workers(1);
        r.set_navigation_workers(1);
        assert!(r.set_ai_vs_ai(true));
        r.start_battle().unwrap();
        r
    }

    #[test]
    fn economy_followup_support_crew_does_not_cap_army_and_expansion_keeps_its_reserve() {
        let mut r = battle();
        // Begin dynamic placement before funding so new objects cannot reset
        // the ledger as an authored layout would.
        r.place_sandbox_unit(RangeUnitKind::PowerPlantT1, true, [600,16,1100], 0).unwrap();
        r.place_sandbox_unit(RangeUnitKind::Base, true, [600,16,2000], 0).unwrap();
        let factory=r.place_sandbox_unit(RangeUnitKind::KilFactoryT1,true,[1340,16,1600],0).unwrap();
        r.place_sandbox_unit(RangeUnitKind::TurretT1,true,[1000,16,1000],0).unwrap();
        for x in [700,1500] {
            r.place_sandbox_unit(RangeUnitKind::Crawler,true,[x,16,2500],0).unwrap();
        }
        for i in 0..8 {
            r.place_sandbox_unit(RangeUnitKind::SkobaDrone,true,[300+i*200,100,300],0).unwrap();
        }
        r.place_sandbox_unit(RangeUnitKind::Tank,true,[250,16,2600],0).unwrap();
        r.units[1].status.weapon=false;
        let tank=r.mining().unwrap().tank(0).unwrap();
        r.matter.economy.ledger.generate(tank,100_000_000);
        r.economic_ai_phase();
        assert_eq!(r.production_queue(factory),Some(vec![RangeUnitKind::Tank]),
            "eight builders, two miners and a commander must not consume the combat cap");
        r.place_sandbox_unit(RangeUnitKind::Tank,true,[250,16,2800],0).unwrap();
        r.tick=INTERVAL;
        r.economic_ai_phase();
        let project=r.construction_sites().into_iter().find(|s|!s.complete && s.kind==RangeUnitKind::KilFactoryT1
            && r.can_commander_build(0,s.id)).expect("funded economy should expand after two combat units and two miners");
        assert_eq!(r.battle.actors[0].order,battle::Order::Build(project.id));
        // The starting threshold is no longer available once a project has
        // consumed resources; this must not cancel the already accepted order.
        r.matter.economy.ledger.transfer(tank,r.matter.economy.ground,30_000_000);
        r.tick=INTERVAL*2;
        r.economic_ai_phase();
        assert_eq!(r.battle.actors[0].order,battle::Order::Build(project.id));
        assert_eq!(r.construction_sites().iter().filter(|s|s.kind==RangeUnitKind::KilFactoryT1 && !s.complete
            && r.can_commander_build(0,s.id)).count(),1);
        assert!(r.matter.economy.ledger.balanced());
    }

    #[test]
    fn economy_balance_ai_reserves_projects_and_prints_after_resupply() {
        let mut r=battle();
        let price=r.construction_cost(RangeUnitKind::KilFactoryT1).unwrap();
        let own=r.mining.as_ref().unwrap().tank(0).unwrap();
        let enemy=r.mining.as_ref().unwrap().tank(1).unwrap();
        r.matter.economy.ledger.generate(own,price/2);
        r.matter.economy.ledger.generate(enemy,price);
        r.economic_ai_phase();
        assert!(matches!(r.battle.actors[0].order,battle::Order::Dig(_)),"poor side must accumulate, {:?}",r.battle.actors[0].order);
        assert!(matches!(r.battle.actors[1].order,battle::Order::Build(_)),"stocked side must start, {:?}",r.battle.actors[1].order);
        for _ in 0..INTERVAL { r.step(); }
        assert!(r.construction_sites().iter().any(|s|s.delivered>0),"stocked commander never printed");
        r.matter.economy.ledger.generate(own,price);
        r.economic_ai_phase();
        assert!(matches!(r.battle.actors[0].order,battle::Order::Build(_)),"resupplied side must commit its reserve");
        assert!(r.matter.economy.ledger.balanced());
        let copy=BlastRange::restore(r.config,&r.snapshot()).expect("real battle economy restores");
        assert_eq!(copy.state_hash(),r.state_hash());
    }

    #[test]
    fn autonomous_commanders_plan_factories_and_mine_real_ground() {
        let mut r = battle();
        r.economic_ai_phase();
        assert_eq!(r.construction_sites().len(), 2);
        assert!(r
            .battle
            .actors
            .iter()
            .all(|a| matches!(a.order, battle::Order::Dig(_))));
        for _ in 0..30 {
            r.step();
        }
        assert!(r.tank_held(0).unwrap() > 0);
        assert!(r.tank_held(1).unwrap() > 0);
        assert!(r.matter.economy.ledger.balanced());
        let mut restored =
            BlastRange::restore(r.config, &r.snapshot()).expect("economy AI snapshot");
        // Cross the next economy decision after restoring, including the
        // transition from mining into construction.
        for _ in 0..35 {
            r.step();
            restored.step();
        }
        assert_eq!(r.state_hash(), restored.state_hash());
        for _ in 0..90 {
            r.step();
        }
        // The current policy reserves the whole project before printing.
        // A few seconds of passive/mined income no longer pay for a factory;
        // prove the shortage first, then supply the exact live-price shortfall.
        assert!(r.construction_sites().iter().all(|s| s.delivered == 0));
        for id in 0..2 {
            let price = r.construction_cost(RangeUnitKind::KilFactoryT1).unwrap();
            let available = r.commander_accessible_matter(id);
            assert!(available > 0 && available < price);
            let tank = r.mining().unwrap().tank(id).unwrap();
            let ground = r.matter.economy.ground;
            let shortfall = price - available;
            r.matter.economy.ledger.reveal(ground, shortfall);
            assert_eq!(r.matter.economy.ledger.transfer(ground, tank, shortfall), shortfall);
        }
        for _ in 0..INTERVAL * 2 {
            r.step();
            if r.construction_sites().iter().any(|s| s.delivered > 0) { break; }
        }
        let sites = r.construction_sites();
        assert!(sites.iter().any(|s| s.delivered > 0), "both AIs mined but neither began printing: {sites:?}, tanks {:?}, orders {:?}, positions {:?}", [r.tank_held(0),r.tank_held(1)], [r.battle.actors[0].order,r.battle.actors[1].order], [r.units[0].motion.pos,r.units[1].motion.pos]);
        assert!(r.matter.economy.ledger.balanced());
    }

    #[test]
    fn commander_clears_factory_gate_after_order_is_fully_paid() {
        let mut r = battle();
        // Keep the commander outside the enemy's alert radius and place the
        // gate 2 m behind it, independent of the current hall length.
        let x = 1000;
        let centre = x + 20 + voxel::unit::kil::HALF_LENGTH;
        let factory = r.place_sandbox_unit(RangeUnitKind::KilFactoryT1, true, [centre, 16, 1600], 0).unwrap();
        r.units[0].motion.pos[0] = fx::Fx::from_int(x);
        let head = r.units[0].motion.drive.head;
        r.units[0].update_pose(head);
        let cost = r.production_cost(RangeUnitKind::Tank).unwrap();
        let tank = r.mining().unwrap().tank(0).unwrap();
        let ground = r.matter.economy.ground;
        r.matter.economy.ledger.reveal(ground, cost);
        assert_eq!(r.matter.economy.ledger.transfer(ground, tank, cost), cost);
        assert!(r.enqueue_product(factory, RangeUnitKind::Tank, true).accepted());
        for _ in 0..250 { r.production_phase(); }
        let (ticks, needed, paid, price) = r.production_progress(factory).expect("blocked vehicle remains queued");
        assert!(ticks >= needed && paid == price);
        assert!(r.free_spot(factory, RangeUnitKind::Tank, true).is_none());
        r.tick = INTERVAL;
        r.economic_ai_phase();
        assert!(matches!(r.battle.actors[0].order, battle::Order::Move | battle::Order::Pilot { .. }));
        for _ in 0..600 {
            r.step();
            if r.units.iter().enumerate().any(|(id, u)| r.allied(id) && u.kind == RangeUnitKind::Tank && u.status.alive) { break; }
        }
        assert!(r.units.iter().enumerate().any(|(id, u)| r.allied(id) && u.kind == RangeUnitKind::Tank && u.status.alive),
            "commander failed to clear gate: at {:?}, order {:?}, destination {:?}, path {:?}, drive {:?}, blocked {}, status {:?}, planning {:?}, overlap {:?}, queue {:?}",
            r.units[0].at, r.battle.actors[0].order, r.units[0].motion.destination, r.units[0].motion.path, r.units[0].motion.drive, r.units[0].motion.blocked,
            r.units[0].status, r.units[0].motion.last_plan,
            motion::Obstacle::of(&r.units[0].motion, &r.units[0].body).penetration(&motion::Obstacle::of(&r.units[factory].motion, &r.units[factory].body)), r.production_queue(factory));
        assert!(r.matter.economy.ledger.balanced());
    }

    #[test]
    fn autonomous_factory_orders_a_tank_and_uses_nearby_commander_stock() {
        let mut r = battle();
        let factory = r
            .place_sandbox_unit(RangeUnitKind::KilFactoryT1, true, [1340, 16, 1600], 0)
            .unwrap();
        r.units[0].motion.pos[0] = fx::Fx::from_int(1000);
        let head = r.units[0].motion.drive.head;
        r.units[0].update_pose(head);
        let tank = r.mining().unwrap().tank(0).unwrap();
        let ground = r.matter.economy.ground;
        let amount = 1_000_000;
        r.matter.economy.ledger.reveal(ground, amount);
        assert_eq!(
            r.matter.economy.ledger.transfer(ground, tank, amount),
            amount
        );
        r.economic_ai_phase();
        assert_eq!(r.production_queue(factory), Some(vec![RangeUnitKind::Tank]));
        r.production_phase();
        assert!(r.production_paid(factory).unwrap() > 0);
        assert!(r.tank_held(0).unwrap() < amount);
        assert!(r.matter.economy.ledger.balanced());
    }

    #[test]
    fn ai_replaces_lost_tank_before_finishing_expensive_crawler() {
        let mut r = battle();
        let factory = r
            .place_sandbox_unit(RangeUnitKind::KilFactoryT1, true, [1340, 16, 1600], 0)
            .unwrap();
        let tank = r
            .place_sandbox_unit(RangeUnitKind::Tank, true, [600, 16, 2000], 0)
            .unwrap();
        r.units[0].motion.pos[0] = fx::Fx::from_int(1000);
        let head = r.units[0].motion.drive.head;
        r.units[0].update_pose(head);
        assert!(r
            .enqueue_product(factory, RangeUnitKind::Crawler, true)
            .accepted());
        // Partial production must be refunded, never silently discarded.
        let store = r.mining().unwrap().haul().unwrap().store(true);
        let ground = r.matter.economy.ground;
        r.matter.economy.ledger.reveal(ground, 100_000);
        assert_eq!(
            r.matter.economy.ledger.transfer(ground, store, 100_000),
            100_000
        );
        let commander_tank = r.mining().unwrap().tank(0).unwrap();
        r.matter.economy.ledger.reveal(ground, 1_000_000);
        assert_eq!(
            r.matter
                .economy
                .ledger
                .transfer(ground, commander_tank, 1_000_000),
            1_000_000
        );
        r.production_phase();
        let paid = r.production_paid(factory).unwrap_or(0);
        let price = r.production_cost(RangeUnitKind::Crawler).unwrap();
        assert!(paid > 0 && paid < price, "fixture needs a partially paid crawler");
        r.units[tank].status.alive = false;
        r.units[1].motion.pos = [1000, 16, 1800].map(fx::Fx::from_int);
        let head = r.units[1].motion.drive.head;
        r.units[1].update_pose(head);
        r.economic_ai_phase();
        assert_eq!(r.battle.actors[0].order, battle::Order::Attack(1));
        assert_eq!(r.production_queue(factory), Some(vec![RangeUnitKind::Tank]));
        assert_eq!(r.mining().unwrap().production().unwrap().overflow, 0);
        assert!(r.matter.economy.ledger.balanced());
    }

    #[test]
    fn mining_face_avoids_tree_crowns_and_building_foundations() {
        let mut r = battle();
        let factory = r
            .place_sandbox_unit(RangeUnitKind::KilFactoryT1, true, [1340, 16, 1600], 0)
            .unwrap();
        for y in 16..55 {
            r.world.queue_edit(voxel::Edit::put(900, y, 1690, 5));
        }
        // Richer than soil but directly in the exit lane, never a valid
        // excavation target while the gate is facing the commander.
        r.world.queue_edit(voxel::Edit::put(990, 15, 1600, 6));
        r.world.flush();
        let face = r.economic_face(0).expect("ground within reach");
        assert_eq!(face, [900, 15, 1690]);
        let (lo, hi) = r.units[factory].bounds();
        assert!(
            face[0] < lo[0] - 16
                || face[0] >= hi[0] + 16
                || face[2] < lo[2] - 16
                || face[2] >= hi[2] + 16
        );
        r.units[factory].motion.drive.head = fx::angle::QUARTER;
        r.units[factory].update_pose(fx::angle::QUARTER);
        assert_eq!(r.economic_face(0), Some([990, 15, 1600]));
    }

    #[test]
    fn commander_start_stock_and_objective_round_trip() {
        let original = battle();
        let mut layout = original.layout.clone().unwrap();
        layout.ready = Some(modding::range::RangeReady {
            commander_stock: 50_000_000,
            ..Default::default()
        });
        let mut r = BlastRange::with_layout(original.config, layout).unwrap();
        assert_eq!(r.tank_held(0), Some(50_000_000));
        assert_eq!(r.tank_held(1), Some(50_000_000));
        assert!(r.matter.economy.ledger.balanced());
        let copy = BlastRange::restore(r.config, &r.snapshot()).expect("starting stock restores");
        assert_eq!(r.state_hash(), copy.state_hash());
        r.start_battle().unwrap();
        r.units[1].status.alive = false;
        r.battle_tick();
        assert_eq!(r.battle.phase, battle::Phase::Victory);
    }

    #[test]
    fn commander_builds_a_defensive_turret_after_the_first_tank() {
        let mut r = battle();
        r.place_sandbox_unit(RangeUnitKind::KilFactoryT1, true, [1340, 16, 1600], 0)
            .unwrap();
        r.place_sandbox_unit(RangeUnitKind::Tank, true, [600, 16, 2000], 0)
            .unwrap();
        let tank = r.mining().unwrap().tank(0).unwrap();
        let ground = r.matter.economy.ground;
        r.matter.economy.ledger.reveal(ground, 100_000_000);
        assert_eq!(
            r.matter.economy.ledger.transfer(ground, tank, 100_000_000),
            100_000_000
        );
        r.economic_ai_phase();
        let site = r
            .construction_sites()
            .into_iter()
            .find(|s| s.kind == RangeUnitKind::TurretT1 && r.valid_commander_site(0, s.id))
            .expect("AI turret site");
        assert_eq!(r.battle.actors[0].order, battle::Order::Build(site.id));
        for _ in 0..300 {
            r.step();
            if r.construction_sites()[site.id].complete {
                break;
            }
        }
        assert!(
            r.construction_sites()[site.id].complete,
            "turret did not complete: site {:?}, order {:?}, position {:?}, tank {:?}",
            r.construction_sites()[site.id],
            r.battle.actors[0].order,
            r.units[0].motion.pos,
            r.tank_held(0)
        );
        assert!(r.matter.economy.ledger.balanced());
    }

    #[test]
    fn frontier_pads_keep_full_foundations_clear_on_each_gate_axis() {
        for yaw in 0..4 {
            let mut r = battle();
            let hub = r.place_sandbox_unit(
                RangeUnitKind::KilFactoryT1, true, [1340, 16, 1600], yaw
            ).unwrap();
            let f = &r.units[hub];
            let (lo, hi) = f.bounds();
            let x = f.pose.x.x.raw();
            let z = f.pose.x.z.raw();
            let (a, b, facing) = if x.abs() >= z.abs() { (0, 2, x) } else { (2, 0, z) };
            let mut near = f.at;
            near[a] = if facing > 0 { lo[a] - 150 } else { hi[a] + 150 };
            // The centre of the proposed pad is outside the old lane test.
            near[b] += 211;
            assert!(r.industrial_pad_blocks_exit(true, RangeUnitKind::GrebenStorage, near));
            assert!(!r.industrial_pad_blocks_exit(false, RangeUnitKind::GrebenStorage, near));
            near[b] += 400;
            assert!(!r.industrial_pad_blocks_exit(true, RangeUnitKind::GrebenStorage, near));
        }
    }

    #[test]
    fn frontier_pads_leave_a_diagonal_depot_in_print_range() {
        let mut r = battle();
        let origin = r.units[0].at;
        let reach = r.mining().unwrap().data().kind(RangeUnitKind::Commander).unwrap().dig_reach as i32;
        let span = reach - reach / 9;
        for [dx, dz] in [[span, 0], [-span, 0], [0, span], [0, -span]] {
            let at = [origin[0] + dx, origin[1], origin[2] + dz];
            r.place_sandbox_unit(RangeUnitKind::TurretT1, true, at, 0).unwrap();
        }
        let pad = r.suggested_greben_site(0).expect("a diagonal pad remains legal");
        assert!(pad[0] != origin[0] && pad[2] != origin[2]);
        let d2 = (0..3).map(|axis| i64::from(pad[axis] - origin[axis]).pow(2)).sum::<i64>();
        assert!(d2 <= i64::from(reach).pow(2));
    }

    #[test]
    fn frontier_cpu_opens_with_a_paid_hub_on_both_machine_seats() {
        use modding::range_frontier::{Contest, Faction::*};
        let stock = modding::range_economy::Balance::stock().initial_matter;
        let cfg = modding::explosion::ExplosionConfig::from_ron(include_str!(
            "../../../data/energy-cannon.ron"
        )).unwrap();
        for (player, rival) in [(Aliens, Terrans), (Cybers, Aliens)] {
            let mut layout = battle_layout();
            layout.endless_battle = false;
            layout.ready = Some(modding::range::RangeReady {
                commander_stock: stock,
                enemy_commander_stock: Some(stock),
                ..Default::default()
            });
            let rules = Contest { player, rival, ..Contest::stock() };
            let mut r = BlastRange::with_layout(cfg, rules.deploy(layout).unwrap()).unwrap();
            assert!(r.set_physics_workers(1) && r.set_navigation_workers(1));
            assert!(r.set_ai_vs_ai(true));
            r.start_battle().unwrap();
            for u in &mut r.units { u.status.weapon = false; }
            let cost = r.construction_cost(RangeUnitKind::GrebenStorage).unwrap();
            assert!((1..=stock).contains(&cost));
            for (cmd, side) in [(0, true), (1, false)] {
                assert_eq!(r.desired_ai_building(
                    side, cmd, AiDoctrine::Adaptive, None, cost - 1, false
                ), None, "an unfunded landing cannot reserve a factory");
            }
            let initial = r.matter.economy.ledger.initial();
            r.economic_ai_phase();
            r.frontier_industry();
            let sites = r.construction_sites();
            assert_eq!(sites.len(), 2);
            for (id, side) in [(0, true), (1, false)] {
                let site = sites.iter().find(|s| s.allied == side).unwrap();
                assert_eq!(site.kind, RangeUnitKind::GrebenStorage);
                assert_eq!(site.required, cost);
                assert!(!site.complete);
                assert_eq!(r.battle.actors[id].order, battle::Order::Build(site.id));
            }
            assert_eq!(r.matter.economy.ledger.initial(), initial);
            assert!(r.matter.economy.ledger.balanced());
        }
    }

    #[test]
    fn ai_builds_a_dock_before_ordering_its_crawler() {
        let mut r = battle();
        // This scene tests logistics, not emergency reinforcement. The enemy
        // commander is within the current energy weapon's 1200-unit reach.
        // Armed local threats are covered by the separate defence regression.
        r.units[1].status.weapon = false;
        let factory = r.place_sandbox_unit(RangeUnitKind::KilFactoryT1, true, [1340, 16, 1600], 0).unwrap();
        r.place_sandbox_unit(RangeUnitKind::Tank, true, [600, 16, 2000], 0).unwrap();
        r.place_sandbox_unit(RangeUnitKind::TurretT1, true, [600, 16, 1200], 0).unwrap();
        let tank = r.mining().unwrap().tank(0).unwrap();
        let ground = r.matter.economy.ground;
        r.matter.economy.ledger.reveal(ground, 100_000_000);
        assert_eq!(r.matter.economy.ledger.transfer(ground, tank, 100_000_000), 100_000_000);
        r.economic_ai_phase();
        let site = r.construction_sites().into_iter()
            .find(|s| s.kind == RangeUnitKind::Base && r.valid_commander_site(0, s.id))
            .expect("the AI must begin a real unloading base");
        assert_eq!(r.battle.actors[0].order, battle::Order::Build(site.id));
        assert!(r.production_queue(factory).is_none(), "crawler must wait for a dock");
        r.place_sandbox_unit(RangeUnitKind::Base, true, [1600, 16, 2200], 0).unwrap();
        r.tick = INTERVAL;
        r.economic_ai_phase();
        assert_eq!(r.production_queue(factory), Some(vec![RangeUnitKind::Crawler]));
        assert!(r.matter.economy.ledger.balanced());
    }

    #[test]
    fn ai_refunds_a_crawler_when_its_dock_is_lost() {
        let mut r = battle();
        r.units[1].status.weapon = false;
        let factory = r.place_sandbox_unit(RangeUnitKind::KilFactoryT1, true, [1340, 16, 1600], 0).unwrap();
        r.place_sandbox_unit(RangeUnitKind::Tank, true, [600, 16, 2000], 0).unwrap();
        r.place_sandbox_unit(RangeUnitKind::TurretT1, true, [600, 16, 1200], 0).unwrap();
        r.units[0].motion.pos[0] = fx::Fx::from_int(1000);
        let head = r.units[0].motion.drive.head;
        r.units[0].update_pose(head);
        let tank = r.mining().unwrap().tank(0).unwrap();
        let ground = r.matter.economy.ground;
        r.matter.economy.ledger.reveal(ground, 10_000_000);
        assert_eq!(r.matter.economy.ledger.transfer(ground, tank, 10_000_000), 10_000_000);
        assert!(r.enqueue_product(factory, RangeUnitKind::Crawler, true).accepted());
        r.production_phase();
        assert!(r.production_paid(factory).unwrap_or(0) > 0);
        r.economic_ai_phase();
        assert!(r.production_queue(factory).is_none());
        assert!(r.construction_sites().iter().any(|s| s.kind == RangeUnitKind::Base));
        assert!(r.matter.economy.ledger.balanced());
    }

    #[test]
    fn ai_defends_against_armed_threats_and_resumes_economy() {
        let mut r = battle();
        let factory = r.place_sandbox_unit(RangeUnitKind::KilFactoryT1, true, [1340, 16, 1600], 0).unwrap();
        r.place_sandbox_unit(RangeUnitKind::Tank, true, [600, 16, 2000], 0).unwrap();
        let enemy = r.place_sandbox_unit(RangeUnitKind::Tank, false, [1450, 16, 1900], 0).unwrap();
        // The other commander is also within the factory's defence radius;
        // disable its weapon to isolate the approaching test tank.
        r.units[1].status.weapon = false;
        let tank = r.mining().unwrap().tank(0).unwrap();
        let ground = r.matter.economy.ground;
        r.matter.economy.ledger.reveal(ground, 10_000_000);
        assert_eq!(r.matter.economy.ledger.transfer(ground, tank, 10_000_000), 10_000_000);
        r.units[enemy].status.weapon = false;
        r.economic_ai_phase();
        assert!(matches!(r.battle.actors[0].order, battle::Order::Build(_) | battle::Order::Dig(_)));
        assert!(r.production_queue(factory).is_none(), "unarmed hull must not trigger emergency production");
        r.units[enemy].status.weapon = true;
        r.tick = INTERVAL;
        r.economic_ai_phase();
        assert_eq!(r.battle.actors[0].order, battle::Order::Attack(enemy));
        assert_eq!(r.production_queue(factory), Some(vec![RangeUnitKind::Tank]));
        r.units[enemy].motion.pos = [2600, 16, 2400].map(fx::Fx::from_int);
        let head = r.units[enemy].motion.drive.head;
        r.units[enemy].update_pose(head);
        r.tick = INTERVAL * 2;
        r.economic_ai_phase();
        assert!(matches!(r.battle.actors[0].order, battle::Order::Build(_) | battle::Order::Dig(_)));
        assert!(r.matter.economy.ledger.balanced());
    }

    #[test]
    fn ai_crawler_keeps_its_drill_target_while_the_machine_moves() {
        let mut r = battle();
        let crawler = r.place_sandbox_unit(RangeUnitKind::Crawler, true, [1600, 16, 2200], 0).unwrap();
        r.assign_ai_crawlers(true);
        let order = r.battle.actors[crawler].order;
        assert!(matches!(order, battle::Order::Dig(_)));
        r.units[crawler].motion.pos[0] = r.units[crawler].motion.pos[0].add(fx::Fx::from_int(32));
        r.units[crawler].update_pose(0);
        r.assign_ai_crawlers(true);
        assert_eq!(r.battle.actors[crawler].order, order, "AI shifted an active drill target");
    }

    #[test]
    fn existing_industry_works_without_commander_but_never_controls_player_side() {
        let mut layout = battle_layout();
        layout
            .economy
            .as_mut()
            .unwrap()
            .balance
            .as_mut()
            .unwrap()
            .ai
            .as_mut()
            .unwrap()
            .allied_doctrine = Some(AiDoctrine::Industrial);
        let cfg = modding::explosion::ExplosionConfig::from_ron(include_str!(
            "../../../data/energy-cannon.ron"
        ))
        .unwrap();
        let mut r = BlastRange::with_layout(cfg, layout).unwrap();
        r.set_physics_workers(1);
        r.set_navigation_workers(1);
        assert!(r.set_ai_vs_ai(true));
        r.start_battle().unwrap();

        let factory = r.place_sandbox_unit(RangeUnitKind::KilFactoryT1, true, [1340, 16, 1600], 0).unwrap();
        r.units[0].status.alive = false;
        r.battle.autonomous = false;
        r.economic_ai_phase();
        assert!(r.production_queue(factory).is_none());
        r.battle.autonomous = true;
        r.tick = INTERVAL;
        r.economic_ai_phase();
        assert_eq!(r.production_queue(factory), Some(vec![RangeUnitKind::Tank]));

        // Post-Commander Industrial base with GrebenStorage + second factory + stored mass
        // replenishes SkobaDrones and keeps multiple factories active.
        let factory2 = r.place_sandbox_unit(RangeUnitKind::KilFactoryT1, true, [1340, 16, 2050], 0).unwrap();
        let greben = r.place_sandbox_unit(RangeUnitKind::GrebenStorage, true, [900, 16, 1800], 0).unwrap();
        let _guard = r.place_sandbox_unit(RangeUnitKind::Tank, true, [1650, 16, 1600], 0).unwrap();
        r.haul_phase();
        let store = r.mining().unwrap().haul().unwrap().store(true);
        let ground = r.matter.economy.ground;
        r.matter.economy.ledger.reveal(ground, 120_000_000);
        assert_eq!(r.matter.economy.ledger.transfer(ground, store, 120_000_000), 120_000_000);
        r.tick = INTERVAL * 2;
        r.economic_ai_phase();
        assert_eq!(r.production_queue(greben), Some(vec![RangeUnitKind::SkobaDrone]));
        assert!(r.production_queue(factory2).is_some(), "second factory must also receive orders without a commander");

        let crawler = r.place_sandbox_unit(RangeUnitKind::Crawler, true, [1600, 16, 2200], 0).unwrap();
        r.units[factory].status.alive = false;
        r.units[factory2].status.alive = false;
        r.units[greben].status.alive = false;
        r.tick = INTERVAL * 3;
        r.economic_ai_phase();
        assert!(matches!(r.battle.actors[crawler].order, battle::Order::Dig(_)),
            "collectors must keep working even without a factory or commander");
        assert!(r.matter.economy.ledger.balanced());
    }

    #[test]
    fn commanders_build_factories_and_start_production_in_a_real_battle() {
        let mut layout = battle_layout();
        // Separate economic openings from early commander duels on the old
        // 140 m fixture. Both sides still run the complete live battle tick.
        layout.size=[5600,super::super::placement::catalogue_height(16).max(512),2304];
        layout.clear_max=[5599,2303];
        for block in &mut layout.blocks {
            block.max[0]=5600; block.max[2]=2304;
            if block.material==0 {block.max[1]=layout.size[1] as i32;}
        }
        layout.units[0].at=[1000,16,1152]; layout.units[1].at=[4600,16,1152];
        // Only the opening factory and tank are exercised here. Keep live
        // stock costs/rates/AI, without unrelated T3/T4 exit-mask preparation.
        let producers = &mut layout.economy.as_mut().unwrap().production.as_mut().unwrap().producers;
        producers.retain(|p| p.kind == RangeUnitKind::KilFactoryT1);
        producers[0].produces = vec![RangeUnitKind::Tank,RangeUnitKind::Crawler];
        layout.ready = Some(modding::range::RangeReady {
            commander_stock: modding::range_economy::Balance::stock().initial_matter,
            ..Default::default()
        });
        let cfg = modding::explosion::ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
        let mut r = BlastRange::with_layout(cfg, layout).unwrap();
        r.set_physics_workers(1);
        r.set_navigation_workers(1);
        assert!(r.set_ai_vs_ai(true));
        r.start_battle().unwrap();
        // The commander now pays for every cell and its own generation
        // supplies only part of full printing power. Allow enough simulated
        // time for two full factories and their first tank to complete.
        let mut opening = [[None;2];2];
        for _ in 0..1400 {
            r.step();
            for (id,u) in r.units.iter().enumerate() {
                if !u.status.alive || r.unit_under_construction(id) {continue;}
                let column = match u.kind {RangeUnitKind::KilFactoryT1=>0,RangeUnitKind::Tank=>1,_=>continue};
                let side = usize::from(!r.allied(id));
                if opening[side][column].is_none() {opening[side][column]=Some(r.tick);}
            }
            if (0..2).all(|side| {
                r.units.iter().enumerate().any(|(id, u)| {
                    r.allied(id) == (side == 0) && u.kind == RangeUnitKind::Tank && u.status.alive
                })
            }) {
                break;
            }
        }
        eprintln!("PACING real AI opening [factory,tank] ticks: {opening:?}");
        if opening.iter().any(|s|s[1].is_none()) {
            for (id,u) in r.units.iter().enumerate() {
                eprintln!("blocked opening: id={id} kind={:?} bounds={:?} alive={} order={:?}",
                    u.kind,u.bounds(),u.status.alive,r.battle.actors[id].order);
            }
        }
        for side in [true, false] {
            let factory = r
                .units
                .iter()
                .enumerate()
                .find(|(id, u)| {
                    r.allied(*id) == side
                        && u.kind == RangeUnitKind::KilFactoryT1
                        && !r.unit_under_construction(*id)
                })
                .map(|(id, _)| id)
                .unwrap_or_else(|| {
                    panic!(
                        "side {side}: sites {:?}, orders {:?}",
                        r.construction_sites(),
                        r.battle.actors.iter().map(|a| a.order).collect::<Vec<_>>()
                    )
                });
            assert!(
                r.units
                    .iter()
                    .enumerate()
                    .any(|(id, u)| r.allied(id) == side && u.kind == RangeUnitKind::Tank),
                "side {side}: factory {factory} has not produced a tank, queue {:?}, paid {:?}, progress {:?}, stock {:?}, positions {:?}, orders {:?}",
                r.production_queue(factory),
                r.production_paid(factory),
                r.production_progress(factory),
                [r.tank_held(0), r.tank_held(1)],
                [r.units[0].motion.pos, r.units[1].motion.pos, r.units[factory].motion.pos],
                [r.battle.actors[0].order, r.battle.actors[1].order]
            );
        }
        assert!(opening.iter().all(|s|s.iter().all(Option::is_some)),"{opening:?}");
        assert!(r.matter.economy.ledger.balanced());
        let restored =
            BlastRange::restore(r.config, &r.snapshot()).expect("battle construction restores");
        assert_eq!(r.state_hash(), restored.state_hash());
        let out=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../out/economy-543");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("ai-opening.bin"),r.snapshot()).unwrap();
    }
    #[test]
    fn stock_commander_start_enemy_begins_building_without_player_autonomy() {
        let mut layout = RangeLayout::from_ron(include_str!("../../../data/range-km.ron")).unwrap();
        layout.battle = true; layout.endless_battle = false; layout.idle_enemies = false;
        layout.units.clear(); layout.unit_yaws.clear();
        if let Some(course) = &mut layout.course { course.patrols.clear(); }
        let y = layout.ground_level;
        let starts = [[layout.size[0] as i32 / 6, y, layout.size[2] as i32 / 6],
            [layout.size[0] as i32 * 5 / 6, y, layout.size[2] as i32 * 5 / 6]];
        for (side, at) in starts.into_iter().enumerate() {
            layout.blocks.push(RangeBlock { min: [(at[0]-850).max(1), y, (at[2]-850).max(1)],
                max: [(at[0]+850).min(layout.size[0] as i32 - 1), (y+220).min(layout.size[1] as i32), (at[2]+850).min(layout.size[2] as i32 - 1)], material: 0 });
            layout.units.push(RangeUnitDef { kind: RangeUnitKind::Commander, allied: side == 0, at, weapon: None });
        }
        let economy = modding::range_economy::RangeEconomy::stock();
        layout.economy = Some(economy);
        let stock=modding::range_economy::Balance::stock().initial_matter;
        layout.ready = Some(modding::range::RangeReady { commander_stock: stock,
            enemy_commander_stock: Some(stock), ..Default::default() });
        let config = modding::explosion::ExplosionConfig::from_ron(include_str!("../../../data/energy-cannon.ron")).unwrap();
        let mut r = BlastRange::with_layout(config, layout).unwrap();
        r.set_physics_workers(1); r.set_navigation_workers(1);
        r.start_battle().unwrap();
        r.economic_ai_phase();
        let sites = r.construction_sites();
        let origin = r.units[1].at;
        let validator = crate::blast::placement::Validator::default();
        let candidates: Vec<_> = [[300,0], [440,0], [-300,0], [0,300], [0,-300], [-440,0], [0,440], [0,-440]].into_iter().map(|[dx,dz]| {
            let x=origin[0]+dx; let z=origin[2]+dz; let at=[x,motion::floor(&r.world,x,z),z];
            (at, validator.runtime(&r, RangeUnitKind::KilFactoryT1, at, 2), validator.runtime_bounds(RangeUnitKind::KilFactoryT1, at, 2))
        }).collect();
        assert!(sites.iter().any(|s| r.can_commander_build(1, s.id)),
            "enemy failed: sites={sites:?}, position={:?}, bounds={:?}, order={:?}, held={:?}, candidates={candidates:?}", r.units[1].at, r.units[1].bounds(), r.battle.actors[1].order, r.tank_held(1));
        assert!(matches!(r.battle.actors[1].order, battle::Order::Build(_)), "enemy not building: {:?}", r.battle.actors[1].order);
        let site = sites.iter().find(|s| r.can_commander_build(1, s.id)).unwrap().id;
        for _ in 0..80 {
            r.construction_phase();
            r.tick += 1;
            if r.construction_sites()[site].delivered > 0 { break; }
        }
        assert!(r.construction_sites()[site].delivered > 0,
            "enemy site received no material: site={:?}, order={:?}, position={:?}", r.construction_sites()[site], r.battle.actors[1].order, r.units[1].at);
        assert!(r.matter.economy.ledger.balanced());
    }

    #[test]
    fn tier_economy_monotonicity_and_ai_factory_fleet_awareness() {
        let stock = modding::range_economy::RangeEconomy::stock();
        for (name, text) in [
            ("alpine-pass", include_str!("../../../data/range-alpine-pass.ron")),
            ("ore-junction", include_str!("../../../data/range-ore-junction.ron")),
            ("quarries", include_str!("../../../data/range-quarries.ron")),
            ("wind-ridge", include_str!("../../../data/range-wind-ridge.ron")),
        ] {
            let map = RangeLayout::from_ron(text).expect(name);
            let econ = map.economy.as_ref().expect(name);
            for kind in [
                RangeUnitKind::EclipseT1,
                RangeUnitKind::AegisVortexT1,
                RangeUnitKind::BehemothT3,
                RangeUnitKind::NimbusT4,
            ] {
                assert_eq!(
                    econ.kind(kind).unwrap().body_density,
                    stock.kind(kind).unwrap().body_density,
                    "{name} {kind:?} body_density out of sync with range-economy.ron"
                );
            }
        }

        let r = battle();
        let cost = |k: RangeUnitKind| r.production_cost(k).expect("producible combat unit");
        assert!(cost(RangeUnitKind::Tank) < cost(RangeUnitKind::AegisVortexT1));
        assert!(cost(RangeUnitKind::Tank) < cost(RangeUnitKind::EclipseT1));
        assert!(cost(RangeUnitKind::AegisVortexT1) < cost(RangeUnitKind::Strider));
        assert!(cost(RangeUnitKind::EclipseT1) < cost(RangeUnitKind::Strider));
        assert!(cost(RangeUnitKind::Strider) < cost(RangeUnitKind::ArtilleryT2));
        assert!(cost(RangeUnitKind::ArtilleryT2) < cost(RangeUnitKind::LightningTank));
        assert!(cost(RangeUnitKind::EidolonTank) < cost(RangeUnitKind::LightningTank));
        assert!(cost(RangeUnitKind::LightningTank) < cost(RangeUnitKind::BehemothT3));
        assert!(cost(RangeUnitKind::BehemothT3) < cost(RangeUnitKind::NimbusT4));
        assert!(cost(RangeUnitKind::PryahaT4) < cost(RangeUnitKind::NimbusT4));
        assert!(cost(RangeUnitKind::KupelT4) < cost(RangeUnitKind::NimbusT4));
        if cfg!(feature = "foundry") {
            assert!(cost(RangeUnitKind::AegisVortexT1) < cost(RangeUnitKind::EclipseT1));
            assert!(cost(RangeUnitKind::Walker04) < cost(RangeUnitKind::BehemothT3));
            assert!(cost(RangeUnitKind::Spider) < cost(RangeUnitKind::NimbusT4));
        }

        // Verify AI recognizes non-Tank VXM2 defenders and produces tier-matched fleet units.
        for (factory_kind, expected_top) in [
            (RangeUnitKind::KilFactoryT1, RangeUnitKind::AegisVortexT1),
            (RangeUnitKind::KilFactoryT2, RangeUnitKind::Strider),
            (RangeUnitKind::KilFactoryT3, RangeUnitKind::BehemothT3),
            (RangeUnitKind::KilFactoryT4, RangeUnitKind::NimbusT4),
        ] {
            let mut r = battle();
            r.units[1].status.weapon = false;
            r.place_sandbox_unit(RangeUnitKind::PowerPlantT3, true, [500, 16, 1000], 0)
                .unwrap();
            r.place_sandbox_unit(RangeUnitKind::Base, true, [900, 16, 1920], 0)
                .unwrap();
            r.place_sandbox_unit(RangeUnitKind::TurretT1, true, [1200, 16, 1200], 0)
                .unwrap();
            for x in [700, 1500] {
                r.place_sandbox_unit(RangeUnitKind::Crawler, true, [x, 16, 2500], 0)
                    .unwrap();
            }
            // Two EclipseT1 defenders satisfy combat_exists and army >= 2 without any Tank.
            r.place_sandbox_unit(RangeUnitKind::EclipseT1, true, [250, 16, 2400], 0)
                .unwrap();
            r.place_sandbox_unit(RangeUnitKind::EclipseT1, true, [250, 16, 2700], 0)
                .unwrap();
            let factory = r
                .place_sandbox_unit(factory_kind, true, [1450, 16, 1600], 0)
                .unwrap();
            // Satisfy max_factories (2) so the commander does not reserve for an expansion site.
            r.place_sandbox_unit(RangeUnitKind::KilFactoryT1, true, [1450, 16, 2150], 0)
                .unwrap();
            r.haul_phase();
            let (_, store_cap) = r.side_store(true).unwrap();
            let (_, tank_cap) = r.tank_fill(0).unwrap();
            let store = r.mining().unwrap().haul().unwrap().store(true);
            let tank = r.mining().unwrap().tank(0).unwrap();
            let ground = r.matter.economy.ground;
            r.matter.economy.ledger.reveal(ground, store_cap + tank_cap);
            assert_eq!(
                r.matter.economy.ledger.transfer(ground, store, store_cap),
                store_cap
            );
            assert_eq!(
                r.matter.economy.ledger.transfer(ground, tank, tank_cap),
                tank_cap
            );
            r.economic_ai_phase();
            assert_eq!(
                r.production_queue(factory),
                Some(vec![expected_top]),
                "{factory_kind:?} should produce tier-matched {expected_top:?}"
            );
            assert!(r.matter.economy.ledger.balanced());
        }
    }

    fn battle_with_doctrine(doctrine: AiDoctrine) -> BlastRange {
        let mut layout = battle_layout();
        layout
            .economy
            .as_mut()
            .unwrap()
            .balance
            .as_mut()
            .unwrap()
            .ai
            .as_mut()
            .unwrap()
            .doctrine = doctrine;
        let cfg = modding::explosion::ExplosionConfig::from_ron(include_str!(
            "../../../data/energy-cannon.ron"
        ))
        .unwrap();
        let mut r = BlastRange::with_layout(cfg, layout).unwrap();
        r.set_physics_workers(1);
        r.set_navigation_workers(1);
        assert!(r.set_ai_vs_ai(true));
        r.start_battle().unwrap();
        r.units[1].status.weapon = false;
        r
    }

    #[test]
    fn geological_prospecting_prefers_rich_rock_vein_and_salvages_safe_wrecks() {
        let mut r = battle();
        r.units[1].status.weapon = false;
        // Default uniform soil picks offset 0 ([0, 90]) -> [900, 15, 1690].
        assert_eq!(r.economic_face(0), Some([900, 15, 1690]));
        // Author a rich rock vein (material 6, 260 IU/voxel > soil 120 IU/voxel)
        // at offset [140, 80] -> (1040, 1680).
        for y in 1..16 {
            r.world.queue_edit(voxel::Edit::put(1040, y, 1680, 6));
        }
        r.world.flush();
        assert_eq!(
            r.economic_face(0),
            Some([1040, 15, 1680]),
            "prospecting must target richer geological veins within drill reach"
        );

        // Verify secondary crawler salvages a safe dead vehicle wreck when a dock exists,
        // while primary crawler stays on dedicated quarry mining.
        r.place_sandbox_unit(RangeUnitKind::Base, true, [600, 16, 2000], 0)
            .unwrap();
        let c0 = r
            .place_sandbox_unit(RangeUnitKind::Crawler, true, [1100, 16, 2200], 0)
            .unwrap();
        let c1 = r
            .place_sandbox_unit(RangeUnitKind::Crawler, true, [1300, 16, 2200], 0)
            .unwrap();
        let wreck = r
            .place_sandbox_unit(RangeUnitKind::Strider, false, [1500, 16, 2250], 0)
            .unwrap();
        r.units[wreck].status.alive = false;
        r.assign_ai_crawlers(true);
        assert!(
            matches!(r.battle.actors[c0].order, battle::Order::Dig(_)),
            "primary crawler must keep steady quarry income"
        );
        assert!(
            matches!(r.battle.actors[c1].order, battle::Order::Reclaim(_)),
            "secondary crawler must salvage safe high-value wreck: {:?}",
            r.battle.actors[c1].order
        );
        assert!(r.matter.economy.ledger.balanced());
    }

    #[test]
    fn strategic_doctrines_execute_distinct_openings_tech_climbing_and_drone_quotas() {
        // 1. Blitz: builds PowerPlantT1 then 2nd KilFactoryT1 before Base, producing raiders without waiting for a dock.
        {
            let mut r = battle_with_doctrine(AiDoctrine::Blitz);
            let f1 = r
                .place_sandbox_unit(RangeUnitKind::KilFactoryT1, true, [1340, 16, 1600], 0)
                .unwrap();
            r.place_sandbox_unit(RangeUnitKind::PowerPlantT1, true, [600, 16, 1300], 0)
                .unwrap();
            r.place_sandbox_unit(RangeUnitKind::Tank, true, [600, 16, 2000], 0)
                .unwrap();
            let tank = r.mining().unwrap().tank(0).unwrap();
            assert_eq!(r.matter.economy.ledger.generate(tank, 150_000_000), 150_000_000);
            r.economic_ai_phase();
            assert!(
                r.construction_sites().iter().any(|s| {
                    !s.complete
                        && s.allied
                        && s.kind == RangeUnitKind::KilFactoryT1
                        && r.can_commander_build(0, s.id)
                }),
                "Blitz must rush a 2nd KilFactoryT1 before Base"
            );
            assert_eq!(
                r.production_queue(f1),
                Some(vec![RangeUnitKind::Meridian]),
                "Blitz must keep pumping fast raiders before Base exists"
            );
            assert!(r.matter.economy.ledger.balanced());
            let copy = BlastRange::restore(r.config, &r.snapshot()).expect("Blitz snapshot");
            assert_eq!(copy.state_hash(), r.state_hash());
        }

        // 2. Industrial: rushes GrebenStorage after PowerPlantT1, enables drone quotas when store is funded,
        // and queues extra Crawlers on GrebenStorage while KilFactory produces combat units.
        {
            let mut r = battle_with_doctrine(AiDoctrine::Industrial);
            let _f1 = r
                .place_sandbox_unit(RangeUnitKind::KilFactoryT1, true, [1340, 16, 1600], 0)
                .unwrap();
            r.place_sandbox_unit(RangeUnitKind::PowerPlantT1, true, [600, 16, 1300], 0)
                .unwrap();
            r.place_sandbox_unit(RangeUnitKind::Tank, true, [600, 16, 2000], 0)
                .unwrap();
            let tank = r.mining().unwrap().tank(0).unwrap();
            assert_eq!(r.matter.economy.ledger.generate(tank, 150_000_000), 150_000_000);
            r.economic_ai_phase();
            assert!(
                r.construction_sites()
                    .iter()
                    .any(|s| !s.complete && s.allied && s.kind == RangeUnitKind::GrebenStorage),
                "Industrial doctrine must rush GrebenStorage"
            );
            // Place live GrebenStorage + drones + funded store and verify drone quota activation + auxiliary miner queue.
            let mut r2 = battle_with_doctrine(AiDoctrine::Industrial);
            let f1 = r2
                .place_sandbox_unit(RangeUnitKind::KilFactoryT1, true, [1340, 16, 1600], 0)
                .unwrap();
            r2.place_sandbox_unit(RangeUnitKind::PowerPlantT1, true, [600, 16, 1300], 0)
                .unwrap();
            let greben = r2
                .place_sandbox_unit(RangeUnitKind::GrebenStorage, true, [650, 16, 1950], 0)
                .unwrap();
            for i in 0..8 {
                r2.place_sandbox_unit(RangeUnitKind::SkobaDrone, true, [300 + i * 120, 240, 300], 0)
                    .unwrap();
            }
            r2.place_sandbox_unit(RangeUnitKind::Crawler, true, [900, 16, 2400], 0)
                .unwrap();
            r2.place_sandbox_unit(RangeUnitKind::Tank, true, [500, 16, 2400], 0)
                .unwrap();
            r2.place_sandbox_unit(RangeUnitKind::Tank, true, [500, 16, 2600], 0)
                .unwrap();
            r2.haul_phase();
            let store = r2.mining().unwrap().haul().unwrap().store(true);
            let tank = r2.mining().unwrap().tank(0).unwrap();
            assert_eq!(r2.matter.economy.ledger.generate(store, 200_000_000), 200_000_000);
            assert_eq!(r2.matter.economy.ledger.generate(tank, 150_000_000), 150_000_000);
            r2.economic_ai_phase();
            let base_site = r2
                .construction_sites()
                .into_iter()
                .find(|s| !s.complete && s.allied && s.kind == RangeUnitKind::Base)
                .expect("Industrial builds Base after GrebenStorage");
            assert!(
                base_site.quota >= 8,
                "funded store with live drones must enable drone building quota: {base_site:?}"
            );
            assert_eq!(
                r2.production_queue(greben),
                Some(vec![RangeUnitKind::Crawler]),
                "GrebenStorage offloads Crawler production from KilFactory"
            );
            assert!(
                r2.production_queue(f1)
                    .is_some_and(|q| q[0] != RangeUnitKind::Crawler),
                "KilFactory keeps producing combat units uninterrupted"
            );
            assert!(r2.matter.economy.ledger.balanced());
        }

        // 3. TechSurge: upgrades KilFactoryT1 -> KilFactoryT2 -> KilFactoryT3 rapidly once Base + PowerPlantT2 exist.
        {
            let mut r = battle_with_doctrine(AiDoctrine::TechSurge);
            let f1 = r
                .place_sandbox_unit(RangeUnitKind::KilFactoryT1, true, [1340, 16, 1600], 0)
                .unwrap();
            r.place_sandbox_unit(RangeUnitKind::Base, true, [650, 16, 1900], 0)
                .unwrap();
            r.place_sandbox_unit(RangeUnitKind::Crawler, true, [900, 16, 2400], 0)
                .unwrap();
            r.place_sandbox_unit(RangeUnitKind::Tank, true, [500, 16, 2400], 0)
                .unwrap();
            r.haul_phase();
            let store = r.mining().unwrap().haul().unwrap().store(true);
            let tank = r.mining().unwrap().tank(0).unwrap();
            assert_eq!(r.matter.economy.ledger.generate(store, 200_000_000), 200_000_000);
            assert_eq!(r.matter.economy.ledger.generate(tank, 150_000_000), 150_000_000);
            r.economic_ai_phase();
            assert_eq!(
                r.production_queue(f1),
                Some(vec![RangeUnitKind::KilFactoryT2]),
                "TechSurge must immediately upgrade KilFactoryT1 -> T2"
            );
            assert!(
                r.construction_sites()
                    .iter()
                    .any(|s| !s.complete && s.allied && s.kind == RangeUnitKind::PowerPlantT2),
                "TechSurge must build PowerPlantT2 to feed high-tier upgrades"
            );
            assert!(r.matter.economy.ledger.balanced());
            let copy = BlastRange::restore(r.config, &r.snapshot()).expect("TechSurge snapshot");
            assert_eq!(copy.state_hash(), r.state_hash());
        }

        // 4. Fortress: builds layered fortifications (2nd TurretT1 -> TurretT2) and upgrades into siege artillery.
        {
            let mut r = battle_with_doctrine(AiDoctrine::Fortress);
            let f1 = r
                .place_sandbox_unit(RangeUnitKind::KilFactoryT1, true, [1340, 16, 1600], 0)
                .unwrap();
            r.place_sandbox_unit(RangeUnitKind::Base, true, [650, 16, 1900], 0)
                .unwrap();
            r.place_sandbox_unit(RangeUnitKind::PowerPlantT2, true, [500, 16, 1200], 0)
                .unwrap();
            r.place_sandbox_unit(RangeUnitKind::TurretT1, true, [1000, 16, 1100], 0)
                .unwrap();
            r.place_sandbox_unit(RangeUnitKind::TurretT1, true, [1000, 16, 2100], 0)
                .unwrap();
            for x in [750, 1150] {
                r.place_sandbox_unit(RangeUnitKind::Crawler, true, [x, 16, 2500], 0)
                    .unwrap();
            }
            for z in [2400, 2650] {
                r.place_sandbox_unit(RangeUnitKind::Tank, true, [450, 16, z], 0)
                    .unwrap();
            }
            r.haul_phase();
            let store = r.mining().unwrap().haul().unwrap().store(true);
            let tank = r.mining().unwrap().tank(0).unwrap();
            assert_eq!(r.matter.economy.ledger.generate(store, 200_000_000), 200_000_000);
            assert_eq!(r.matter.economy.ledger.generate(tank, 150_000_000), 150_000_000);
            r.economic_ai_phase();
            assert!(
                r.construction_sites()
                    .iter()
                    .any(|s| !s.complete && s.allied && s.kind == RangeUnitKind::TurretT2),
                "Fortress must escalate defences into TurretT2"
            );
            assert_eq!(
                r.production_queue(f1),
                Some(vec![RangeUnitKind::KilFactoryT2]),
                "Fortress must climb to T2 for ArtilleryT2/Strider"
            );
            assert!(r.matter.economy.ledger.balanced());
        }
    }

    #[test]
    fn prospecting_respects_mining_regions_and_subsurface_converted_yields() {
        use crate::blast::battle::commands::{Command, DeliveryTarget, MiningMode, Outcome};

        // Place uniform overburden (`material: 1`, 40% conversion) at the surface everywhere,
        // with a buried Ferrite seam (`material: 17`, 90% conversion) 10 cells underground at `[0, -150]`.
        let mut l = RangeLayout::from_ron(include_str!("../../../data/fixture-drive.ron")).unwrap();
        l.size = [2048, 256, 2560];
        l.ground_level = 32;
        l.battle = true;
        l.idle_enemies = true;
        l.course = None;
        l.ready = None;
        l.shields.clear();
        l.clear_min = [1, 1];
        l.clear_max = [2047, 2559];
        l.blocks = vec![
            RangeBlock {
                min: [0; 3],
                max: [2048, 256, 2560],
                material: 0,
            },
            RangeBlock {
                min: [0; 3],
                max: [2048, 32, 2560],
                material: 1,
            },
            RangeBlock {
                min: [860, 12, 1420],
                max: [940, 24, 1500],
                material: 17,
            },
        ];
        l.units = vec![
            RangeUnitDef {
                kind: RangeUnitKind::Commander,
                allied: true,
                at: [400, 32, 600],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Base,
                allied: true,
                at: [400, 32, 950],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::KilFactoryT1,
                allied: true,
                at: [800, 32, 600],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Crawler,
                allied: true,
                at: [900, 32, 1600],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Crawler,
                allied: true,
                at: [1400, 32, 1600],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Tank,
                allied: false,
                at: [1900, 32, 2350],
                weapon: None,
            },
        ];
        l.economy = Some(modding::range_economy::RangeEconomy::stock());
        let cfg = crate::blast::ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
        let mut r = BlastRange::with_layout(cfg, l).unwrap();
        r.start_battle().unwrap();
        r.battle.autonomous = true;

        // Bind Crawler 4 to an autonomous MiningRegion so `economic_ai_phase` must leave it untouched.
        assert_eq!(
            r.execute_command(Command::CreateMiningRegion {
                min: [1320, 1320],
                max: [1520, 1520],
                mode: MiningMode::Quarry,
                delivery: DeliveryTarget::Auto,
            }),
            Outcome::Applied
        );
        assert_eq!(
            r.execute_command(Command::AssignMiningRegion {
                actor: 4,
                region: Some(0),
            }),
            Outcome::Applied
        );
        r.battle.autonomous = true;

        // Free AI Crawler 3 must detect the buried Ferrite vein at `[900, .., 1450]` (`[0, -150]`)
        // beneath surface overburden (`material: 1`), while Crawler 4 stays bound to Region 0.
        let face = r.economic_face(3).expect("prospected face");
        assert_eq!(
            [face[0], face[2]],
            [900, 1450],
            "subsurface conversion scoring must prefer buried Ferrite seam over closer barren overburden: {face:?}"
        );
        r.economic_ai_phase();
        assert_eq!(r.battle.actors[3].order, battle::Order::Dig(face));
        assert!(
            r.unit_mining_region(4).is_some_and(|b| b.region == 0),
            "economic_ai_phase must never detach a crawler bound to an active MiningRegion"
        );
        assert!(r.matter.economy.ledger.balanced());
    }

    #[test]
    fn deep_research_skirmish_doctrines_telemetry_and_strata_roi() {
        let profile = if cfg!(feature = "foundry") {
            "foundry"
        } else {
            "classic"
        };
        let stock_econ = modding::range_economy::RangeEconomy::stock();
        let rules = modding::range_economy::Balance::stock();
        let cfg = modding::explosion::ExplosionConfig::from_ron(include_str!(
            "../../../data/energy-cannon.ron"
        ))
        .unwrap();

        // 1. Compact `[384, 256, 384]` probe with full unmodified stock economy to emit
        // ground-truth 35-unit costs without baking multi-kilometre T4 nav fields 6 times.
        let mut report = String::new();
        {
            let mut pl =
                RangeLayout::from_ron(include_str!("../../../data/fixture-drive.ron")).unwrap();
            pl.size = [384, 256, 384];
            pl.gun = [128, 16, 192];
            pl.target = [256, 16, 192];
            pl.clear_min = [1, 1];
            pl.clear_max = [383, 383];
            pl.ground_level = 16;
            pl.battle = false;
            pl.course = None;
            pl.shields.clear();
            pl.units.clear();
            pl.economy = Some(stock_econ.clone());
            let probe = BlastRange::with_layout(cfg, pl).unwrap();
            for kind in RangeUnitKind::ALL {
                let c_cost = probe.construction_cost(kind).unwrap_or(0);
                let p_cost = probe.production_cost(kind).unwrap_or(0);
                let density = stock_econ.kind(kind).map_or(0, |k| k.body_density);
                let build_secs = stock_econ.kind(kind).map_or(0, |k| k.build_secs);
                use std::fmt::Write as _;
                let _ = writeln!(
                    report,
                    "UNIT profile={profile} kind={kind:?} density={density} build_secs={build_secs} construct_iu={c_cost} produce_iu={p_cost}"
                );
            }
        }

        let make_arena = |doctrine: AiDoctrine| -> BlastRange {
            let mut l =
                RangeLayout::from_ron(include_str!("../../../data/fixture-drive.ron")).unwrap();
            let sky_h = super::super::placement::catalogue_height(32)
                .max(512)
                .next_multiple_of(16);
            l.battle = true;
            l.endless_battle = true;
            l.idle_enemies = true;
            l.size = [1920, sky_h, 1920];
            l.gun = [128, 32, 336];
            l.target = [960, 32, 960];
            l.ground_level = 32;
            l.clear_min = [1, 1];
            l.clear_max = [1919, 1919];
            l.course = None;
            l.shields.clear();
            // Layered ADR-932 geology: Bedrock (6) -> Gravel (8) -> Overburden (1),
            // plus nearby Ferrite (17) and Energy (19) outcrops in the allied quarry belt.
            l.blocks = vec![
                RangeBlock {
                    min: [0, 0, 0],
                    max: [1920, sky_h as i32, 1920],
                    material: 0,
                },
                RangeBlock {
                    min: [0, 0, 0],
                    max: [1920, 12, 1920],
                    material: 6,
                },
                RangeBlock {
                    min: [0, 12, 0],
                    max: [1920, 24, 1920],
                    material: 8,
                },
                RangeBlock {
                    min: [0, 24, 0],
                    max: [1920, 32, 1920],
                    material: 1,
                },
                RangeBlock {
                    min: [740, 4, 1080],
                    max: [920, 32, 1260],
                    material: 17,
                },
                RangeBlock {
                    min: [520, 4, 1080],
                    max: [680, 32, 1260],
                    material: 19,
                },
            ];
            l.units = vec![
                RangeUnitDef {
                    kind: RangeUnitKind::Commander,
                    allied: true,
                    at: [720, 32, 860],
                    weapon: None,
                },
                RangeUnitDef {
                    kind: RangeUnitKind::Tank,
                    allied: false,
                    at: [1780, 32, 1780],
                    weapon: None,
                },
            ];
            let mut econ = stock_econ.clone();
            econ.balance.as_mut().unwrap().ai.as_mut().unwrap().doctrine = doctrine;
            // Keep T1–T2 + Greben opening rosters active without baking unused giant T3/T4 hull exit masks.
            let producers = &mut econ.production.as_mut().unwrap().producers;
            producers.retain(|p| {
                matches!(
                    p.kind,
                    RangeUnitKind::KilFactoryT1
                        | RangeUnitKind::KilFactoryT2
                        | RangeUnitKind::GrebenStorage
                )
            });
            for p in producers.iter_mut() {
                p.produces.retain(|k| {
                    !matches!(
                        k,
                        RangeUnitKind::KilFactoryT3
                            | RangeUnitKind::LightningTank
                            | RangeUnitKind::ArtilleryT2
                    )
                });
            }
            l.economy = Some(econ);
            l.ready = Some(modding::range::RangeReady {
                commander_stock: rules.initial_matter,
                ..Default::default()
            });
            let mut r = BlastRange::with_layout(cfg, l).unwrap();
            r.set_physics_workers(1);
            r.set_navigation_workers(1);
            r.start_battle().unwrap();
            r.battle.autonomous = true;
            r.units[1].status.weapon = false;
            r
        };

        #[derive(Debug, Default)]
        struct Telemetry {
            first_factory_tick: Option<u32>,
            second_factory_tick: Option<u32>,
            first_combat_tick: Option<u32>,
            first_dock_tick: Option<u32>,
            first_miner_tick: Option<u32>,
            t2_started_tick: Option<u32>,
            max_tier: u8,
            factories: usize,
            combat: usize,
            crawlers: usize,
            drones: usize,
            turrets: usize,
            plants: usize,
            has_base: bool,
            has_greben: bool,
            greben_permille: u32,
            ledger_in: u64,
            refining_loss: u64,
            over_cap: u64,
            store_held: u64,
            store_cap: u64,
        }

        let mut results = std::collections::BTreeMap::new();
        for (idx, doctrine) in [
            AiDoctrine::Adaptive,
            AiDoctrine::Blitz,
            AiDoctrine::Industrial,
            AiDoctrine::TechSurge,
            AiDoctrine::Fortress,
        ]
        .into_iter()
        .enumerate()
        {
            let mut r = make_arena(doctrine);
            let initial_ledger = r.matter.economy.ledger.initial();
            let mut t = Telemetry::default();
            for _ in 0..1300 {
                r.step();
                let mut f_done = 0usize;
                let mut c_done = 0usize;
                let mut dock_done = false;
                let mut miner_done = 0usize;
                let mut max_tier = 0u8;
                let mut upgrading_t2 = false;
                for (id, u) in r.units.iter().enumerate() {
                    if !u.status.alive || !r.allied(id) {
                        continue;
                    }
                    if r.factory_upgrading(id) {
                        upgrading_t2 = true;
                    }
                    if r.unit_under_construction(id) {
                        continue;
                    }
                    let tier = factory_tier_num(u.kind);
                    if tier > 0 {
                        f_done += 1;
                        max_tier = max_tier.max(tier);
                    }
                    if combat_unit(u) {
                        c_done += 1;
                    }
                    if u.kind == RangeUnitKind::Crawler {
                        miner_done += 1;
                    }
                    if matches!(u.kind, RangeUnitKind::Base | RangeUnitKind::GrebenStorage) {
                        dock_done = true;
                    }
                }
                if f_done >= 1 && t.first_factory_tick.is_none() {
                    t.first_factory_tick = Some(r.tick);
                }
                if f_done >= 2 && t.second_factory_tick.is_none() {
                    t.second_factory_tick = Some(r.tick);
                }
                if c_done >= 1 && t.first_combat_tick.is_none() {
                    t.first_combat_tick = Some(r.tick);
                }
                if dock_done && t.first_dock_tick.is_none() {
                    t.first_dock_tick = Some(r.tick);
                }
                if miner_done >= 1 && t.first_miner_tick.is_none() {
                    t.first_miner_tick = Some(r.tick);
                }
                if (upgrading_t2 || max_tier >= 2) && t.t2_started_tick.is_none() {
                    t.t2_started_tick = Some(r.tick);
                }
            }

            for (id, u) in r.units.iter().enumerate() {
                if !u.status.alive || !r.allied(id) || r.unit_under_construction(id) {
                    continue;
                }
                let tier = factory_tier_num(u.kind);
                if tier > 0 {
                    t.factories += 1;
                    t.max_tier = t.max_tier.max(tier);
                }
                if combat_unit(u) {
                    t.combat += 1;
                }
                match u.kind {
                    RangeUnitKind::Crawler => t.crawlers += 1,
                    RangeUnitKind::SkobaDrone => t.drones += 1,
                    RangeUnitKind::Base => t.has_base = true,
                    RangeUnitKind::GrebenStorage => t.has_greben = true,
                    RangeUnitKind::TurretT1
                    | RangeUnitKind::TurretT2
                    | RangeUnitKind::ArtilleryTurretT2
                    | RangeUnitKind::ArtilleryTurretT3
                    | RangeUnitKind::RazlomT3 => t.turrets += 1,
                    RangeUnitKind::PowerPlantT1
                    | RangeUnitKind::PowerPlantT2
                    | RangeUnitKind::PowerPlantT3 => t.plants += 1,
                    _ => {}
                }
            }
            t.greben_permille = if t.has_greben {
                1000
            } else {
                r.construction_sites()
                    .into_iter()
                    .filter(|s| s.allied && s.kind == RangeUnitKind::GrebenStorage && s.required > 0)
                    .map(|s| ((s.delivered as u128 * 1000) / s.required as u128) as u32)
                    .max()
                    .unwrap_or(0)
            };
            t.ledger_in = r.matter.economy.ledger.initial().saturating_sub(initial_ledger);
            t.refining_loss = r
                .matter
                .economy
                .ledger
                .sunk(crate::matter::Sink::RefiningLoss);
            t.over_cap = r.matter.economy.ledger.sunk(crate::matter::Sink::OverCap);
            if let Some((held, cap)) = r.side_store(true) {
                t.store_held = held;
                t.store_cap = cap;
            }
            {
                use std::fmt::Write as _;
                let _ = writeln!(report, "DOCTRINE profile={profile} doctrine={doctrine:?} {t:?}");
            }
            assert!(
                r.matter.economy.ledger.balanced(),
                "{doctrine:?} broke ledger conservation: imbalance={}",
                r.matter.economy.ledger.imbalance()
            );
            let snap = r.snapshot();
            let mut last_obs = ("start", 0usize, None);
            let mut sections = Vec::new();
            let restored = BlastRange::restore_observed(r.config, &snap, |sec, off, uid| {
                last_obs = (sec, off, uid);
                sections.push((off, sec, uid));
            })
            .unwrap_or_else(|| {
                let uinfo = last_obs.2.and_then(|uid| {
                    r.units.get(uid).map(|u| {
                        (
                            u.kind,
                            u.at,
                            u.status.alive,
                            u.status.detached,
                            u.removed.len(),
                            r.unit_under_construction(uid),
                        )
                    })
                });
                let roster_dbg: Vec<_> = r
                    .units
                    .iter()
                    .enumerate()
                    .map(|(i, u)| (i, u.kind, u.at, u.skoba_form, r.battle.actors[i].order))
                    .collect();
                panic!(
                    "{doctrine:?} snapshot restore failed at {last_obs:?} / len={}, uinfo={uinfo:?}, roster={roster_dbg:?}, sites={:?}",
                    snap.len(),
                    r.construction_sites()
                )
            });
            let rsnap = restored.snapshot();
            if rsnap != snap {
                let diff_at = snap
                    .iter()
                    .zip(&rsnap)
                    .position(|(a, b)| a != b)
                    .unwrap_or_else(|| snap.len().min(rsnap.len()));
                let sec = sections.iter().rev().find(|&&(off, _, _)| off <= diff_at);
                let next_sec = sections.iter().find(|&&(off, _, _)| off > diff_at);
                let lo = diff_at.saturating_sub(8);
                let hi_a = (diff_at + 16).min(snap.len());
                let hi_b = (diff_at + 16).min(rsnap.len());
                panic!(
                    "{doctrine:?} snapshot byte mismatch at {diff_at} (len {} vs {}), sec={sec:?}, next={next_sec:?}, a={:?}, b={:?}",
                    snap.len(),
                    rsnap.len(),
                    &snap[lo..hi_a],
                    &rsnap[lo..hi_b],
                );
            }
            assert_eq!(restored.state_hash(), r.state_hash(), "{doctrine:?} hash");
            assert!(
                t.first_factory_tick.is_some() && t.combat >= 1,
                "{doctrine:?} failed opening: {t:?}"
            );
            results.insert(idx, t);
        }

        let blitz = &results[&1];
        let industrial = &results[&2];
        let fortress = &results[&4];
        assert!(
            blitz.second_factory_tick.is_some()
                && blitz.second_factory_tick.unwrap()
                    < blitz.first_dock_tick.unwrap_or(u32::MAX),
            "Blitz must complete 2nd KilFactoryT1 before building a dock: {blitz:?}"
        );
        assert!(
            if cfg!(feature = "foundry") {
                industrial.has_greben
            } else {
                industrial.greben_permille >= 600
            },
            "Industrial must rush GrebenStorage (completed in Foundry, >=60% printed at 50s for 1758M Classic full_greben): {industrial:?}"
        );
        assert!(
            fortress.turrets > blitz.turrets,
            "Fortress must construct strictly more static defences than Blitz: fortress={fortress:?} blitz={blitz:?}"
        );
        let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../out/economy-543");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join(format!("deep-research-{profile}.txt")), report).unwrap();
    }

    #[test]
    fn t4_support_does_not_steal_combat_army_slots_or_duplicate_in_same_tick() {
        let mut layout = modding::laboratory::Definition::stock().layout;
        layout.size = [2048, 256, 2048];
        layout.clear_max = [2047, 2047];
        layout.battle = true;
        layout.units = vec![
            RangeUnitDef { kind: RangeUnitKind::Commander, allied: true, at: [220, 16, 220], weapon: None },
            RangeUnitDef { kind: RangeUnitKind::Base, allied: true, at: [420, 16, 260], weapon: None },
            RangeUnitDef { kind: RangeUnitKind::PowerPlantT3, allied: true, at: [640, 16, 260], weapon: None },
            RangeUnitDef { kind: RangeUnitKind::KilFactoryT4, allied: true, at: [260, 16, 560], weapon: None },
            RangeUnitDef { kind: RangeUnitKind::KilFactoryT4, allied: true, at: [620, 16, 560], weapon: None },
            RangeUnitDef { kind: RangeUnitKind::TurretT1, allied: true, at: [960, 16, 260], weapon: None },
            RangeUnitDef { kind: RangeUnitKind::Crawler, allied: true, at: [260, 16, 1400], weapon: None },
            RangeUnitDef { kind: RangeUnitKind::Crawler, allied: true, at: [520, 16, 1400], weapon: None },
            RangeUnitDef { kind: RangeUnitKind::Crawler, allied: true, at: [780, 16, 1400], weapon: None },
            RangeUnitDef { kind: RangeUnitKind::Tank, allied: true, at: [260, 16, 960], weapon: None },
            RangeUnitDef { kind: RangeUnitKind::Tank, allied: true, at: [420, 16, 960], weapon: None },
            RangeUnitDef { kind: RangeUnitKind::Tank, allied: true, at: [580, 16, 960], weapon: None },
            RangeUnitDef { kind: RangeUnitKind::Tank, allied: true, at: [740, 16, 960], weapon: None },
            RangeUnitDef { kind: RangeUnitKind::Commander, allied: false, at: [1700, 16, 1700], weapon: None },
            RangeUnitDef { kind: RangeUnitKind::SkobaDrone, allied: false, at: [1520, 32, 1700], weapon: None },
        ];
        let mut econ = modding::range_economy::RangeEconomy::stock();
        let ai_cfg = econ.balance.as_mut().unwrap().ai.as_mut().unwrap();
        ai_cfg.max_combat_units = 5;
        ai_cfg.allied_doctrine = Some(AiDoctrine::Adaptive);
        layout.economy = Some(econ);
        let config = modding::explosion::ExplosionConfig::from_ron(include_str!(
            "../../../data/energy-cannon.ron"
        ))
        .unwrap();
        let mut r = BlastRange::with_layout(config, layout).unwrap();
        r.set_ai_vs_ai(true);
        r.start_battle().unwrap();
        let store = r.mining().unwrap().haul().unwrap().store(true);
        let room = r.matter.economy.ledger.room(store);
        r.matter.economy.ledger.generate(store, room);
        r.economic_ai_phase();
        let q1 = r.production_queue(3).unwrap_or_default();
        let q2 = r.production_queue(4).unwrap_or_default();
        let total_pryaha = q1.iter().chain(&q2).filter(|&&k| k == RangeUnitKind::PryahaT4).count();
        assert_eq!(total_pryaha, 1, "two T4 factories must queue exactly one PryahaT4 without duplicating: {q1:?} {q2:?}");
        // With 4 tanks + max_combat_units=5, queueing PryahaT4 at factory 1
        // must still leave the 5th combat slot available for factory 2.
        let queued_combat = q1
            .iter()
            .chain(&q2)
            .filter(|&&k| !matches!(k, RangeUnitKind::PryahaT4 | RangeUnitKind::KupelT4 | RangeUnitKind::Crawler))
            .count();
        assert_eq!(queued_combat, 1, "PryahaT4 must not consume a combat army slot: {q1:?} {q2:?}");
    }

    #[test]
    fn economic_ai_reservations_track_upgrade_debit_disjoint_sources_and_greben_orders() {
        let config = modding::explosion::ExplosionConfig::from_ron(include_str!(
            "../../../data/energy-cannon.ron"
        ))
        .unwrap();

        // 1. Factory upgrade reserves only incremental upgrade debit (`full - body_held`),
        //    leaving sibling factory budget intact when store holds `upgrade_debit + tank_cost`.
        {
            let mut layout = battle_layout();
            layout.units = vec![
                RangeUnitDef { kind: RangeUnitKind::Commander, allied: true, at: [220, 16, 220], weapon: None },
                RangeUnitDef { kind: RangeUnitKind::Base, allied: true, at: [420, 16, 260], weapon: None },
                RangeUnitDef { kind: RangeUnitKind::PowerPlantT2, allied: true, at: [660, 16, 260], weapon: None },
                RangeUnitDef { kind: RangeUnitKind::TurretT1, allied: true, at: [860, 16, 260], weapon: None },
                RangeUnitDef { kind: RangeUnitKind::KilFactoryT1, allied: true, at: [260, 16, 560], weapon: None },
                RangeUnitDef { kind: RangeUnitKind::KilFactoryT1, allied: true, at: [620, 16, 560], weapon: None },
                RangeUnitDef { kind: RangeUnitKind::Crawler, allied: true, at: [260, 16, 1400], weapon: None },
                RangeUnitDef { kind: RangeUnitKind::Crawler, allied: true, at: [520, 16, 1400], weapon: None },
                RangeUnitDef { kind: RangeUnitKind::Tank, allied: true, at: [260, 16, 960], weapon: None },
                RangeUnitDef { kind: RangeUnitKind::Commander, allied: false, at: [2800, 16, 2800], weapon: None },
            ];
            let mut econ = modding::range_economy::RangeEconomy::stock();
            econ.balance.as_mut().unwrap().timed_upgrades = true;
            let ai_cfg = econ.balance.as_mut().unwrap().ai.as_mut().unwrap();
            ai_cfg.allied_doctrine = Some(AiDoctrine::TechSurge);
            layout.economy = Some(econ);
            let mut r = BlastRange::with_layout(config.clone(), layout).unwrap();
            r.set_physics_workers(1);
            r.set_navigation_workers(1);
            r.set_ai_vs_ai(true);
            r.start_battle().unwrap();
            let store = r.mining().unwrap().haul().unwrap().store(true);
            let cur = r.matter.economy.ledger.held(store);
            if cur > 0 {
                r.matter.economy.ledger.sink(store, cur, crate::matter::Sink::RefiningLoss);
            }
            if let Some((_, c_held)) = r.tank_fill(0).map(|(h, c)| (c, h)) {
                if c_held > 0 {
                    let c_tank = r.mining().unwrap().tank(0).unwrap();
                    r.matter.economy.ledger.sink(c_tank, c_held, crate::matter::Sink::RefiningLoss);
                }
            }
            let upgrade_debit = r.production_quote(4, RangeUnitKind::KilFactoryT2).unwrap().0;
            let full_t2 = r.production_cost(RangeUnitKind::KilFactoryT2).unwrap();
            let tank_cost = r.production_cost(RangeUnitKind::Tank).unwrap();
            assert!(upgrade_debit < full_t2, "timed upgrade debit must subtract existing T1 hull");
            // Fund store with `upgrade_debit + tank_cost` (strictly less than `full_t2 + tank_cost`).
            let target_fund = upgrade_debit + tank_cost;
            assert!(target_fund < full_t2 + tank_cost);
            r.matter.economy.ledger.generate(store, target_fund);
            r.economic_ai_phase();
            assert!(
                r.construction_sites().iter().all(|s| !s.allied),
                "allied base already has T2 power and defence"
            );
            assert_eq!(
                r.production_queue(4),
                Some(vec![RangeUnitKind::KilFactoryT2]),
                "lead T1 factory should start T2 upgrade"
            );
            assert!(
                r.production_queue(5).is_some_and(|q| !q.is_empty()),
                "sibling T1 factory must still afford a combat unit after subtracting only upgrade debit"
            );
        }

        // 2. Disjoint funding sources: a forward Commander-only factory must not deduct
        //    its Commander reservation from a rear store-only factory's budget.
        {
            let mut layout = battle_layout();
            layout.units = vec![
                // Forward Commander + forward factory (far outside Base supply_radius).
                RangeUnitDef { kind: RangeUnitKind::Commander, allied: true, at: [2200, 16, 400], weapon: None },
                RangeUnitDef { kind: RangeUnitKind::KilFactoryT1, allied: true, at: [2320, 16, 720], weapon: None },
                RangeUnitDef { kind: RangeUnitKind::PowerPlantT1, allied: true, at: [2640, 16, 400], weapon: None },
                // Rear Base + rear factory (outside Commander supply reach).
                RangeUnitDef { kind: RangeUnitKind::Base, allied: true, at: [350, 16, 350], weapon: None },
                RangeUnitDef { kind: RangeUnitKind::PowerPlantT1, allied: true, at: [660, 16, 350], weapon: None },
                RangeUnitDef { kind: RangeUnitKind::TurretT1, allied: true, at: [920, 16, 350], weapon: None },
                RangeUnitDef { kind: RangeUnitKind::KilFactoryT1, allied: true, at: [350, 16, 720], weapon: None },
                RangeUnitDef { kind: RangeUnitKind::Crawler, allied: true, at: [350, 16, 1200], weapon: None },
                RangeUnitDef { kind: RangeUnitKind::Crawler, allied: true, at: [650, 16, 1200], weapon: None },
                RangeUnitDef { kind: RangeUnitKind::Tank, allied: true, at: [520, 16, 980], weapon: None },
                RangeUnitDef { kind: RangeUnitKind::Commander, allied: false, at: [2800, 16, 2800], weapon: None },
            ];
            let mut econ = modding::range_economy::RangeEconomy::stock();
            econ.production.as_mut().unwrap().supply_radius = 600;
            econ.balance.as_mut().unwrap().timed_upgrades = false;
            layout.economy = Some(econ);
            let mut r = BlastRange::with_layout(config.clone(), layout).unwrap();
            r.set_physics_workers(1);
            r.set_navigation_workers(1);
            r.set_ai_vs_ai(true);
            r.start_battle().unwrap();
            assert_eq!(r.producer_funding_sources(1, true), (false, vec![(r.producer_funding_sources(1, true).1[0].0, 0)]));
            assert_eq!(r.producer_funding_sources(6, true), (true, Vec::new()));

            let tank_cost = r.production_cost(RangeUnitKind::Tank).unwrap();
            let store = r.mining().unwrap().haul().unwrap().store(true);
            let cur_s = r.matter.economy.ledger.held(store);
            if cur_s > 0 {
                r.matter.economy.ledger.sink(store, cur_s, crate::matter::Sink::RefiningLoss);
            }
            let c_tank = r.mining().unwrap().tank(0).unwrap();
            let cur_c = r.matter.economy.ledger.held(c_tank);
            if cur_c > 0 {
                r.matter.economy.ledger.sink(c_tank, cur_c, crate::matter::Sink::RefiningLoss);
            }
            // Give forward Commander 1 tank worth of matter, and rear store 1 tank worth of matter.
            r.matter.economy.ledger.generate(c_tank, tank_cost);
            r.matter.economy.ledger.generate(store, tank_cost);

            r.economic_ai_phase();
            assert!(
                r.construction_sites().iter().all(|s| !s.allied),
                "no allied construction reservation should fire"
            );
            assert!(
                r.production_queue(1).is_some_and(|q| !q.is_empty()),
                "Commander-funded forward factory must enqueue using Commander tank"
            );
            assert!(
                r.production_queue(6).is_some_and(|q| !q.is_empty()),
                "Store-funded rear factory must also enqueue without losing budget to disjoint Commander spend"
            );
        }

        // 3. Accepted GrebenStorage order reserves from side_store before the Kil factory loop.
        {
            let mut layout = battle_layout();
            layout.units = vec![
                RangeUnitDef { kind: RangeUnitKind::Commander, allied: true, at: [240, 16, 240], weapon: None },
                RangeUnitDef { kind: RangeUnitKind::GrebenStorage, allied: true, at: [560, 16, 300], weapon: None },
                RangeUnitDef { kind: RangeUnitKind::PowerPlantT1, allied: true, at: [900, 16, 300], weapon: None },
                RangeUnitDef { kind: RangeUnitKind::TurretT1, allied: true, at: [1160, 16, 300], weapon: None },
                RangeUnitDef { kind: RangeUnitKind::KilFactoryT1, allied: true, at: [320, 16, 700], weapon: None },
                RangeUnitDef { kind: RangeUnitKind::Tank, allied: true, at: [640, 16, 960], weapon: None },
                RangeUnitDef { kind: RangeUnitKind::Crawler, allied: true, at: [320, 16, 1200], weapon: None },
                RangeUnitDef { kind: RangeUnitKind::Crawler, allied: true, at: [620, 16, 1200], weapon: None },
                RangeUnitDef { kind: RangeUnitKind::Commander, allied: false, at: [2800, 16, 2800], weapon: None },
            ];
            let mut econ = modding::range_economy::RangeEconomy::stock();
            econ.balance.as_mut().unwrap().timed_upgrades = false;
            econ.balance.as_mut().unwrap().greben_crew_drones = 1;
            layout.economy = Some(econ);
            let mut r = BlastRange::with_layout(config, layout).unwrap();
            r.set_physics_workers(1);
            r.set_navigation_workers(1);
            r.set_ai_vs_ai(true);
            r.start_battle().unwrap();
            // Simulate a lost crew drone so GrebenStorage replenishes it during economic_ai_phase.
            for u in &mut r.units {
                if u.kind == RangeUnitKind::SkobaDrone {
                    u.status.alive = false;
                }
            }
            let store = r.mining().unwrap().haul().unwrap().store(true);
            let cur_s = r.matter.economy.ledger.held(store);
            if cur_s > 0 {
                r.matter.economy.ledger.sink(store, cur_s, crate::matter::Sink::RefiningLoss);
            }
            let c_tank = r.mining().unwrap().tank(0).unwrap();
            let cur_c = r.matter.economy.ledger.held(c_tank);
            if cur_c > 0 {
                r.matter.economy.ledger.sink(c_tank, cur_c, crate::matter::Sink::RefiningLoss);
            }
            let drone_cost = r.production_cost(RangeUnitKind::SkobaDrone).unwrap();
            let tank_cost = r.production_cost(RangeUnitKind::Tank).unwrap();
            let exact_fund = drone_cost.max(tank_cost);
            assert!(exact_fund.saturating_sub(drone_cost) < tank_cost);
            assert_eq!(r.matter.economy.ledger.generate(store, exact_fund), exact_fund);

            r.economic_ai_phase();
            assert!(
                r.construction_sites().iter().all(|s| !s.allied),
                "no allied construction reservation should fire"
            );
            assert_eq!(
                r.production_queue(1),
                Some(vec![RangeUnitKind::SkobaDrone]),
                "GrebenStorage must enqueue its crew SkobaDrone"
            );
            assert_eq!(
                r.production_queue(4),
                None,
                "KilFactoryT1 must see Greben's same-tick store reservation and avoid overcommitting"
            );
        }
    }
}
