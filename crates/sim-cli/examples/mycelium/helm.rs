//! Observer-only sector instrument and two ordinary player commands.
//! A checkpoint is taken while the guidance order is active. The second
//! pass must restore it unaided and execute just the logged cancellation.
use super::{BlastRange, Order, Run};
use modding::range_colony::Seed;
use std::collections::BTreeSet;

pub(super) struct Sector {
    id: usize,
    point: [i32; 2],
    window: Option<(u32, u32)>,
}

fn inside([dx, dz]: [i64; 2], [ax, az]: [i64; 2]) -> bool {
    // Ignore the common root flare inside ten metres. The angular
    // half-width is atan(1/2). Horizontal coordinates are decimetres.
    let dot = dx * ax + dz * az;
    let cross = dx * az - dz * ax;
    dx * dx + dz * dz >= 100 * 100 && dot > 0 && cross.abs() * 2 <= dot
}

impl Sector {
    pub(super) fn new(
        r: &BlastRange,
        opt: &Run,
        seed: Option<Seed>,
        size: [u32; 3],
    ) -> Result<Option<Self>, String> {
        let Some(point) = opt.sector else {
            return Ok(None);
        };
        let c = seed.ok_or("no colony seed")?;
        let delta = [
            i64::from(point[0]) - i64::from(c.root[0]),
            i64::from(point[1]) - i64::from(c.root[2]),
        ];
        if point[0] < 40
            || point[1] < 40
            || point[0] >= size[0] as i32 - 40
            || point[1] >= size[2] as i32 - 40
            || delta == [0, 0]
            || delta[0] * delta[0] + delta[1] * delta[1] > i64::from(c.reach).pow(2)
        {
            return Err("select a nonzero bearing inside the root radius and playable map".into());
        }
        let id = (0..r.units.len())
            .find(|&i| r.local_colony_base(i))
            .ok_or("no local colony Base")?;
        Ok(Some(Self {
            id,
            point,
            window: opt.guide,
        }))
    }

    pub(super) fn command(&self, t: u32) -> Option<(usize, Order)> {
        let (set, clear) = self.window?;
        if t == set {
            Some((self.id, Order::Rally(self.point)))
        } else if t == clear {
            Some((self.id, Order::Hold))
        } else {
            None
        }
    }
    pub(super) fn cancel_at(&self, t: u32) -> bool {
        self.window.is_some_and(|(_, clear)| t == clear)
    }
    pub(super) fn needs_more(&self, t: u32) -> bool {
        self.window.is_some_and(|(_, clear)| t <= clear)
    }
    pub(super) fn verify(&self, r: &BlastRange) -> Result<(), String> {
        // State at tick t precedes commands stamped t.
        let active = self
            .window
            .is_some_and(|(set, clear)| set < r.tick && r.tick <= clear);
        if r.local_colony_marker(self.id) != active.then_some(self.point) {
            return Err(format!(
                "tick={} Base marker mismatch expected_active={active}",
                r.tick
            ));
        }
        Ok(())
    }
    pub(super) fn report(&self, r: &BlastRange) -> Result<(), String> {
        let v = r.colony_view().ok_or("missing colony projection")?;
        let [x, _, z] = v.root;
        let axis = [i64::from(self.point[0] - x), i64::from(self.point[1] - z)];
        let mut children = vec![0u8; v.nodes.len()];
        for n in v.nodes.iter().filter(|n| n.connected) {
            if let Some(parent) = n.parent {
                children[parent as usize] += 1;
            }
        }
        let mut tiles = BTreeSet::new();
        let (mut nodes, mut scouts, mut tips, mut forks, mut flowing, mut sources, mut near) =
            (0, 0, 0, 0, 0, 0, 0);
        let mut extent = 0_i64;
        for (id, n) in v.nodes.iter().enumerate().filter(|(_, n)| n.connected) {
            let [u, _, w] = n.at;
            let [dx, dz] = [i64::from(u - x), i64::from(w - z)];
            if !inside([dx, dz], axis) {
                continue;
            }
            nodes += 1;
            scouts += usize::from(n.scout);
            tips += usize::from(n.front);
            forks += usize::from(children[id] >= 2);
            flowing += usize::from(n.flow);
            sources += usize::from(n.source);
            near += usize::from(
                i64::from(u - self.point[0]).pow(2) + i64::from(w - self.point[1]).pow(2)
                    <= 50 * 50,
            );
            tiles.insert((u / 20, w / 20));
            extent = extent.max(dx * dx + dz * dz);
        }
        println!("FRONTIER_SECTOR tick={} base={} x={} z={} active={} cells={nodes} scouts={scouts} fronts={tips} forks={forks} flow={flowing} sources={sources} tiles_2m={} extent_dm={} near_5m={near}",
            r.tick,self.id,self.point[0],self.point[1],r.local_colony_marker(self.id).is_some(),tiles.len(),extent.isqrt());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frontier_guide_sector_is_directional_and_excludes_the_common_root() {
        assert!(inside([100, 50], [3, 0]));
        assert!(inside([-100, 50], [-3, 0]));
        assert!(!inside([100, 51], [3, 0]));
        assert!(!inside([-100, 0], [3, 0]));
        assert!(!inside([99, 0], [3, 0]));
        let sector = Sector {
            id: 2,
            point: [80, 120],
            window: Some((20, 80)),
        };
        assert_eq!(sector.command(20), Some((2, Order::Rally([80, 120]))));
        assert!(sector.command(40).is_none());
        assert_eq!(sector.command(80), Some((2, Order::Hold)));
        assert!(sector.needs_more(80) && !sector.needs_more(81));
    }
}
