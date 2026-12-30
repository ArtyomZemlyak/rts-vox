//! Optional observer of completed ticks. No orders, RNG, state or replay writes.
use super::{BlastRange, Kind};
use sim_core::blast::material;

type Position = [i32; 3];

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Ground {
    support: u16,
    obstruction: u16,
    water: u32,
}

impl Ground {
    fn fault(self) -> Option<&'static str> {
        if self.support == 0 {
            Some("support_removed")
        } else if self.obstruction != 0 {
            Some("buried")
        } else if self.water > 0 {
            Some("flooded")
        } else {
            None
        }
    }
}

fn cause(direct: bool, before: Option<Ground>, now: Ground) -> &'static str {
    if direct {
        "contact_root_or_support"
    } else {
        // The world edit flush can become visible one tick before refresh severs a node.
        before
            .and_then(Ground::fault)
            .or_else(|| now.fault())
            .unwrap_or("unknown")
    }
}

fn distance2(a: Position, b: Position) -> i64 {
    (0..3)
        .map(|i| (i64::from(a[i]) - i64::from(b[i])).pow(2))
        .sum()
}

#[derive(Default)]
struct Timeline {
    linked: bool,
    detached: Option<u32>,
    unsupported: Option<u32>,
    killed: Option<u32>,
    hq_down: Option<u32>,
    last_delivery: Option<u32>,
    delivered: u64,
}

impl Timeline {
    fn observe(
        &mut self,
        t: u32,
        live: bool,
        linked: bool,
        bad_ground: bool,
        hq: bool,
        delivered: u64,
    ) {
        if self.linked && !linked {
            self.detached.get_or_insert(t);
        }
        self.linked = linked;
        if bad_ground {
            self.unsupported.get_or_insert(t);
        }
        if !live {
            self.killed.get_or_insert(t);
        }
        if !hq {
            self.hq_down.get_or_insert(t);
        }
        if self.delivered < delivered {
            self.last_delivery = Some(t);
        }
        self.delivered = delivered;
    }
}

pub(super) struct Audit {
    allied: bool,
    prev: Option<Ground>,
    timeline: Timeline,
}

impl Audit {
    pub(super) fn new(allied: bool) -> Self {
        Self {
            allied,
            prev: None,
            timeline: Timeline::default(),
        }
    }

    pub(super) fn observe(&mut self, r: &BlastRange, progress: bool) -> Result<(), String> {
        let t = r.tick;
        let v = r.colony_view().ok_or("missing colony projection")?;
        let n = v.nodes.first().ok_or("missing root slot")?;
        let root @ [x, y, z] = v.root;
        let below = [x, y - 1, z];
        let ground = Ground {
            support: material(&r.world, below),
            obstruction: material(&r.world, root),
            water: r.water.amount(root.map(|a| a as u32)),
        };
        let on_side = |i: usize| self.allied == r.allied(i);
        let hq = r.units.iter().enumerate().any(|(i, u)| {
            u.kind == Kind::Base && u.status.alive && on_side(i) && !r.unit_under_construction(i)
        });
        let linked = n.live && n.connected && !n.neighbours().is_empty();
        let line = &mut self.timeline;
        let previous_link = line.linked;
        line.observe(t, n.live, linked, ground.fault().is_some(), hq, v.delivered);
        let killed = line.killed == Some(t);
        let changed = line.unsupported == Some(t)
            || killed
            || previous_link != linked
            || line.hq_down == Some(t);
        let mut direct = false;
        // Log the actual transient battle contacts near the root, including those
        // whose waves may remove support later. They do not identify the shooter.
        if line.killed.is_none() || killed {
            for hit in &r.battle.impacts {
                direct |= hit.at == root || hit.at == below;
                if distance2(hit.at, root) <= 100 * 100 {
                    println!(
                        "FRONTIER_ROOT_CONTACT tick={t} weapon={:?} at={:?} from={:?} d2_dm={}",
                        hit.weapon,
                        hit.at,
                        hit.from,
                        distance2(hit.at, root)
                    );
                }
            }
        }
        let before = self.prev.replace(ground);
        if !(progress || changed || t == 0) {
            return Ok(());
        }
        let reason = if killed {
            cause(direct, before, ground)
        } else {
            "none"
        };
        let mut live = 0;
        let mut connected = 0;
        let mut flow = 0;
        let mut fronts = 0;
        for node in &v.nodes {
            live += usize::from(node.live);
            connected += usize::from(node.connected);
            flow += usize::from(node.flow);
            fronts += usize::from(node.front);
        }
        let cargo = v.cargo.iter().map(|p| p.2).sum::<u64>();
        let lost = v
            .mined
            .checked_sub(v.delivered)
            .and_then(|a| a.checked_sub(cargo))
            .ok_or("negative colony losses")?;
        let stock = r.side_store(self.allied).ok_or("missing colony store")?.0;
        let armed = r
            .units
            .iter()
            .enumerate()
            .filter(|(i, u)| {
                on_side(*i) && u.status.alive && u.status.weapon && !r.unit_under_construction(*i)
            })
            .count();
        println!("FRONTIER_ROOT tick={t} phase={:?} allied={} at={root:?} live={} links={} linked={linked} ground={} support={} obstruction={} water={} death={reason} live_nodes={live} connected={connected} flow={flow} fronts={fronts} contacts={} mined={} delivered={} transit={cargo} lost={lost} stock={stock} hq={hq} weapon_online={armed}",
            r.battle.phase,self.allied,n.live,n.neighbours().len(),ground.fault().unwrap_or("ok"),
            ground.support,ground.obstruction,ground.water,v.attacks.len(),v.mined,v.delivered);
        for (i, u) in r
            .units
            .iter()
            .enumerate()
            .filter(|(i, u)| u.kind == Kind::Base && on_side(*i))
        {
            let threats: Vec<_> = r
                .battle
                .actors
                .iter()
                .enumerate()
                .filter(|(j, a)| !on_side(*j) && a.target == Some(i))
                .map(|(j, a)| (j, r.units[j].kind, r.units[j].at, a.fired))
                .collect();
            println!("FRONTIER_ROOT_HQ tick={t} slot={i} at={:?} bounds={:?} occupies_root={} alive={} attached={} detached={} attackers_now={threats:?}",
                u.at,u.bounds(),u.hit(root).is_some(),u.status.alive,u.status.attached,u.status.detached);
        }
        if changed {
            for w in r
                .battle
                .wave_progress()
                .filter(|w| distance2(w.at, root) <= 150 * 150)
            {
                println!(
                    "FRONTIER_ROOT_WAVE tick={t} weapon={:?} at={:?} energy_mj={}",
                    w.weapon, w.at, w.energy_mj
                );
            }
        }
        Ok(())
    }

    pub(super) fn summary(&self) {
        let l = &self.timeline;
        println!("FRONTIER_ROOT_END first_bad_ground={:?} first_link_loss={:?} first_root_loss={:?} first_hq_loss={:?} last_delivery={:?} delivered={}",l.unsupported,l.detached,l.killed,l.hq_down,l.last_delivery,l.delivered);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolation_is_distinct_from_root_or_hq_death() {
        let mut l = Timeline::default();
        for (t, linked) in [false, true, false, true].into_iter().enumerate() {
            l.observe(t as u32, true, linked, false, true, 0);
        }
        l.observe(4, true, true, true, true, 300);
        l.observe(5, false, false, true, true, 300);
        l.observe(6, false, false, true, false, 300);
        assert_eq!(
            (
                l.detached,
                l.unsupported,
                l.killed,
                l.hq_down,
                l.last_delivery
            ),
            (Some(2), Some(4), Some(5), Some(6), Some(4))
        );
    }

    #[test]
    fn crater_precedes_refresh_and_nearby_hits_are_not_direct() {
        let dry = Ground {
            support: 7,
            ..Ground::default()
        };
        let crater = Ground::default();
        assert_eq!(cause(false, Some(crater), dry), "support_removed");
        assert_eq!(cause(true, Some(dry), crater), "contact_root_or_support");
        assert_eq!(cause(false, Some(dry), dry), "unknown");
        assert_eq!(Ground { water: 1, ..dry }.fault(), Some("flooded"));
        assert_eq!(
            Ground {
                obstruction: 5,
                ..dry
            }
            .fault(),
            Some("buried")
        );
    }
}
