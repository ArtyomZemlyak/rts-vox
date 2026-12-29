//! Interpolate only across confirmed transfer edges. A skipped tick, broken
//! path or unmatched load starts at its published position without a sweep.
use super::*;

const MAX_PULSES: usize = 96;
const MAX_HOPS: usize = 128;

#[derive(Clone, Copy)]
struct Load {
    at: Cell,
    id: usize,
    material: u16,
    amount: u64,
}

#[derive(Default)]
struct Pulse {
    entity: Option<Entity>,
    isolated: bool,
    material_dirty: bool,
    route: Vec<Vec3>,
    material: u16,
    amount: u64,
}

impl Pulse {
    fn place(&self, fraction: f32, tick: u32, index: usize) -> Transform {
        let last = self.route.len()-1;
        let t = fraction*last as f32;
        let i = (t as usize).min(last.saturating_sub(1));
        let a = self.route[i];
        let b = self.route[(i+1).min(last)];
        let angle = ((tick%72) as f32 + fraction)*(std::f32::consts::TAU/9.) + index as f32*1.8;
        // The ledger still owns cargo on an isolated live branch. Its
        // position and appearance must stay still until the route reopens.
        let wave = if self.isolated { 0. } else { angle.sin() };
        let amount = (self.amount.max(1).ilog2() as f32/24.).min(1.);
        let r = (0.316 + 0.12*amount)*(1. + 0.13*wave);
        let direction = (b-a).try_normalize().unwrap_or(Vec3::Z);
        Transform {
            translation: a.lerp(b, t-i as f32) + Vec3::Y*(0.17 + wave*0.026),
            rotation: Quat::from_rotation_arc(Vec3::Z, direction),
            scale: Vec3::new(r, r*0.91, r * if last == 0 { 1.09 } else { 1.83 }),
        }
    }
}

#[derive(Default)]
pub(super) struct Stream {
    previous: Vec<Load>,
    current: Vec<Load>,
    pulses: Vec<Pulse>,
    mesh: Option<Handle<Mesh>>,
    shown: usize,
}

fn add_route(route: &mut Vec<Vec3>, view: &ColonyView, mut id: usize, dest: usize) {
    route.clear();
    route.push(veins::center(view, id));
    for _ in 0..MAX_HOPS {
        if id == dest { return; }
        let Some(j) = view.nodes[id].parent.map(|p| p as usize) else { break };
        let p = veins::center(view, id);
        let q = veins::center(view, j);
        route.push(if id < j { veins::midpoint(p, q, id^j) } else { veins::midpoint(q, p, id^j) });
        route.push(q);
        id = j;
    }
}

impl Stream {
    pub(super) fn clear(&mut self, commands: &mut Commands, meshes: &mut Assets<Mesh>) {
        for pulse in &mut self.pulses {
            if let Some(e) = pulse.entity.take() { commands.entity(e).try_despawn(); }
        }
        if let Some(m) = self.mesh.take() { meshes.remove(m.id()); }
    }

    pub(super) fn prepare(&mut self, view: &ColonyView, consecutive: bool, commands: &mut Commands) {
        self.current.clear();
        let n = view.cargo.len().min(MAX_PULSES);
        for i in 0..n {
            let (at, material, amount) = view.cargo[i*view.cargo.len()/n];
            if amount != 0 {
                self.current.push(Load { at, material, amount, id: usize::MAX });
            }
        }
        if !self.current.is_empty() {
            self.current.sort_unstable_by_key(|p| (p.at, p.material, p.amount));
            // Multiple packets in exactly the same cell share one visible
            // droplet. Keep an actual load rather than inventing a new ID.
            self.current.dedup_by_key(|p| p.at);
            for (id, node) in view.nodes.iter().enumerate() {
                if !node.live { continue; }
                let i = self.current.partition_point(|v| v.at < node.at);
                for load in &mut self.current[i..] {
                    if load.at != node.at { break; }
                    load.id = id;
                }
            }
            self.current.retain(|l| l.id != usize::MAX);
        }
        let count = self.current.len();
        for i in count..self.shown {
            if let Some(e) = self.pulses[i].entity.take() { commands.entity(e).try_despawn(); }
        }
        self.shown = count;
        if self.pulses.len() < count { self.pulses.resize_with(count, Pulse::default); }
        for (pulse, load) in self.pulses.iter_mut().zip(&self.current) {
            pulse.route.clear();
            let isolated = !view.nodes[load.id].connected;
            pulse.material_dirty |= pulse.isolated != isolated;
            pulse.isolated = isolated;
            pulse.material = load.material;
            pulse.amount = load.amount;
        }
        if consecutive && count > 0 {
            for old in &self.previous {
                let mut id = old.id;
                if !view.nodes.get(id).is_some_and(|n| n.at == old.at) { continue; }
                for _ in 0..MAX_HOPS {
                    let node = &view.nodes[id];
                    if !node.live || !node.connected || !node.flow { break; }
                    let Some(j) = node.parent.map(|k| k as usize) else { break };
                    let Some(next) = view.nodes.get(j).filter(|n| n.live && n.connected) else { break };
                    if !node.neighbours().contains(&(j as u32)) { break; }
                    id = j;
                    let lo = self.current.partition_point(|v| v.at < next.at);
                    let matched = (lo..count).take_while(|&k| self.current[k].at == next.at).find(|&k| {
                        let p = &self.pulses[k];
                        p.route.is_empty() && p.material == old.material && p.amount == old.amount
                    });
                    if let Some(k) = matched {
                        add_route(&mut self.pulses[k].route, view, old.id, id);
                        break;
                    }
                }
            }
        }
        for (pulse, load) in self.pulses.iter_mut().zip(&self.current) {
            if pulse.route.is_empty() { pulse.route.push(veins::center(view, load.id)); }
        }
        std::mem::swap(&mut self.previous, &mut self.current);
    }

    pub(super) fn display(
        &mut self, tick: u32, fraction: f32, commands: &mut Commands,
        meshes: &mut Assets<Mesh>, tissue: &Tissue,
    ) {
        if self.shown == 0 { return; }
        let mesh = self.mesh.get_or_insert_with(|| {
            let mut drop = Skin::default();
            drop.bud(Vec3::ZERO, Vec3::Z, 1., LIGHT, 9);
            // A narrow secondary droplet on the trailing edge.
            drop.bud(Vec3::new(0., 0.24, -0.94), Vec3::Z*0.46, 0.36, GOLD, 7);
            meshes.add(drop.finish().0)
        });
        for (i, p) in self.pulses[..self.shown].iter_mut().enumerate() {
            let pose = p.place(fraction, tick, i);
            let material = if p.isolated { &tissue.dry } else { &tissue.nectar };
            if let Some(e) = p.entity {
                commands.entity(e).insert(pose);
                if p.material_dirty {
                    commands.entity(e).insert(MeshMaterial3d(material.clone()));
                }
            } else {
                p.entity = Some(commands.spawn((
                    Mesh3d(mesh.clone()), MeshMaterial3d(material.clone()),
                    pose, Visibility::Inherited, bevy::light::NotShadowCaster,
                )).id());
            }
            p.material_dirty = false;
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mycelium_isolated_live_cargo_waits_until_reconnection_or_loss() {
        use sim_core::blast::mycelium::{Config, Network};
        let root = [8, 2, 4];
        let net = Network::new(root, Config {
            max_nodes: 32, search_budget: 8, growth_budget: 2, packet_limit: 4,
            hops_per_tick: 1, reinforcement: 8, decay: 1,
        }).unwrap();
        let at = [10, 2, 4];
        let mut island = net.nodes()[0].clone();
        island.at = at;
        island.connected = false;
        let mut view = ColonyView {
            root, nodes: vec![net.nodes()[0].clone(), island], sources: vec![],
            cargo: vec![(at, 17, 420)], delivered: 0, mined: 420, tick: 5, attacks: vec![],
        };
        let mut world = bevy::prelude::World::new();
        let mut stream = Stream::default();
        let mut meshes = Assets::<Mesh>::default();
        let mut materials = Assets::<StandardMaterial>::default();
        let tissue = Tissue::new(&mut materials);
        stream.prepare(&view, false, &mut world.commands());
        stream.display(view.tick, 0., &mut world.commands(), &mut meshes, &tissue);
        world.flush();
        assert_eq!(stream.shown, 1);
        let p = &stream.pulses[0];
        assert_eq!(p.route, [veins::center(&view, 1)]);
        assert_eq!(p.place(0., 5, 0), p.place(0.9, 22, 3));
        let id = p.entity.unwrap();
        let handle = |w: &bevy::prelude::World| {
            w.get::<MeshMaterial3d<StandardMaterial>>(id).unwrap().0.id()
        };
        assert_eq!(handle(&world), tissue.dry.id());
        view.nodes[1].connected = true;
        view.tick += 1;
        stream.prepare(&view, true, &mut world.commands());
        stream.display(view.tick, 0., &mut world.commands(), &mut meshes, &tissue);
        world.flush();
        assert_eq!(handle(&world), tissue.nectar.id());
        view.nodes[1].live = false;
        view.nodes[1].connected = false;
        view.cargo.clear();
        stream.prepare(&view, true, &mut world.commands());
        world.flush();
        assert_eq!(stream.shown, 0);
        assert!(world.get::<Mesh3d>(id).is_none());
    }

    #[test]
    fn mycelium_reused_slot_moves_between_pages_without_a_cargo_trail() {
        use sim_core::blast::mycelium::{Config, Network};
        use voxel::{Edit, Generator};
        struct Site;
        impl Generator for Site {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                match (x, y, z) {
                    (116, 3, 12) | (12, 3, 14) => 17,
                    (_, 0..=3, _) => 2,
                    _ => 0,
                }
            }
        }
        let mut grid = voxel::World::new(128, 32, 32, 128, Box::new(Site));
        let root = [12, 4, 12];
        let mut net = Network::new(root, Config {
            max_nodes: 104, search_budget: 512, growth_budget: 128, packet_limit: 4,
            hops_per_tick: 1, reinforcement: 8, decay: 1,
        }).unwrap();
        let mut collect = |net: &mut Network, source: Cell| {
            for _ in 0..32 {
                net.grow(&grid, &[source]);
                if net.request() == Some(source) {
                    let [x,y,z] = source.map(|v| v as u32);
                    grid.queue_edit(Edit::dig_if(x, y, z, 17));
                    grid.flush();
                    assert_eq!(grid.material(x, y, z), 0);
                    assert!(net.resolve(source, 17, 420));
                    return;
                }
            }
            panic!("source never reached");
        };
        let snapshot = |net: &Network, tick, mined| ColonyView {
            root, nodes: net.nodes().to_vec(), sources: vec![],
            cargo: net.cargo().collect(), delivered: 0, mined, tick, attacks: vec![],
        };
        collect(&mut net, [116, 3, 12]);
        let old = snapshot(&net, 10, 420);
        let slot = 103;
        assert_eq!(old.nodes[slot].at, [115, 4, 12]);
        let mut world = bevy::prelude::World::new();
        let mut stream = Stream::default();
        stream.prepare(&old, false, &mut world.commands());
        assert_eq!(stream.previous[0].id, slot);
        assert!(net.cut(old.nodes[slot].at));
        assert_eq!(net.take_stranded(), Some(([115, 4, 12], 17, 420)));
        collect(&mut net, [12, 3, 14]);
        net.grow(&grid, &[]);
        let now = snapshot(&net, 11, 840);
        assert_eq!(now.nodes[slot].at, [12, 4, 13]);
        assert!(now.nodes[slot].flow);
        assert_eq!(now.nodes[slot].parent, Some(0));
        assert_eq!(now.cargo, [(root, 17, 420)]);
        assert!(slot >= veins::PATCH);
        for page in [0, slot / veins::PATCH] {
            assert_ne!(veins::signature(&old, page), veins::signature(&now, page));
        }
        let skin = veins::patch(&now, slot / veins::PATCH);
        assert!(!skin.xyz.is_empty());
        assert!(skin.xyz.iter().all(|p| p[0] < 20. || (100.0..115.25).contains(&p[0])));
        // Deliberately present these snapshots as adjacent. The new flow
        // carries the same amount and material, but has a different origin.
        stream.prepare(&now, true, &mut world.commands());
        assert_eq!(stream.shown, 1);
        assert_eq!(stream.pulses[0].route, [veins::center(&now, 0)]);
    }

    #[test]
    fn mycelium_pulse_rounds_the_actual_corner_instead_of_crossing_a_gap() {
        let mut pulse = Pulse {
            route: vec![Vec3::ZERO, Vec3::X, Vec3::X+Vec3::Z],
            amount: 100,
            ..default()
        };
        for (fraction, expected) in [(0., Vec3::ZERO), (0.5, Vec3::X), (1., Vec3::X+Vec3::Z)] {
            let pose = pulse.place(fraction, 115, 3);
            assert!(pose.translation.with_y(0.).distance(expected) < 0.001);
            assert!(pose.rotation.is_finite() && pose.scale.min_element() > 0.);
        }
        pulse.route.truncate(1);
        assert_eq!(pulse.place(1., 115, 0).translation.with_y(0.), Vec3::ZERO);
    }
}
