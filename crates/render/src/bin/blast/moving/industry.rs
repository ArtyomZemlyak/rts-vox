//! Only confirmed, player-owned transfers can drive presentation.
use super::*;
use sim_core::blast::frontier::IndustryWork;

/// Fraction of this tick's nominal full-power conversion actually stored.
/// No previous tick can sustain a live coupler after power loss.
fn conversion_load(
    events: &[IndustryWork],
    station: usize,
    tick: u32,
    spec: modding::range_frontier::Fabricator,
) -> f32 {
    if spec.flux_per_second == 0 {
        return 0.;
    }
    let made = events
        .iter()
        .rev()
        .find(|e| e.station == station && e.tick == tick && e.edge.is_none())
        .map_or(0, |e| e.amount);
    (made as f32 * spec.energy_per_mass as f32 * sim_core::TICKS_PER_SECOND as f32
        / spec.flux_per_second as f32)
        .clamp(0., 1.)
}

fn fresh(last: Option<(u64, u32)>, generation: u64, tick: u32, event: &IndustryWork) -> bool {
    event.amount > 0
        && tick.checked_sub(event.tick).is_some_and(|age| age < 8)
        && match last {
            Some((g, old)) if generation == g && old <= tick => event.tick > old,
            _ => event.tick == tick,
        }
}

#[path = "industry_art.rs"]
mod art;
pub(super) use art::Art;
#[cfg(test)]
#[path = "industry_tests.rs"]
mod tests;

#[derive(Clone, Copy)]
pub(crate) enum Part {
    Cutter,
    Mill,
    Bed,
    Press,
    Housing(usize),
    Vane(usize, f32),
    Coil(usize),
}

#[derive(Default)]
pub(super) struct State {
    last: Option<(u64, u32)>,
    heads: Vec<(usize, [Vec3; 2])>,
    // A station has several fittings. Resolve production and construction
    // once per published tick instead of once per fitting per render frame.
    stations: std::collections::BTreeMap<usize, Option<f32>>,
}

fn surface(scene: &Scene, edge: [i32; 3]) -> Option<Vec3> {
    let [x, y, z] = edge;
    let world = &scene.sim.world;
    (x >= 0
        && y > 0
        && z >= 0
        && (x as u32) < world.nx
        && (z as u32) < world.nz
        && (y as u32) < world.ny
        && world.column_ceiling(x as u32, z as u32) <= y as u32)
        .then(|| Vec3::from_array(edge.map(|v| v as f32 + 0.5)))
}

// Each receipt identifies one of many removed cells, not the position of
// a flying unit. Average the most recent contiguous patch, never a route
// to the station. A replacement patch needs two samples of its own.
fn patch(
    events: &[IndustryWork],
    station: usize,
    tick: u32,
    contact: impl Fn([i32; 3]) -> Option<Vec3>,
) -> Option<[Vec3; 2]> {
    let mut samples = [Vec3::ZERO; 6];
    let mut count = 0;
    for e in events
        .iter()
        .rev()
        .filter(|e| e.station == station && e.tick <= tick)
    {
        if e.amount == 0 || tick - e.tick != count as u32 {
            break;
        }
        let Some(p) = e.edge.and_then(&contact) else {
            break;
        };
        if count != 0 && p.distance_squared(samples[count - 1]) > 36. * 36. {
            break;
        }
        samples[count] = p;
        count += 1;
        if count == samples.len() {
            break;
        }
    }
    if count < 2 {
        return None;
    }
    let mean = |slice: &[Vec3]| slice.iter().copied().sum::<Vec3>() / slice.len() as f32;
    Some([mean(&samples[1..count]), mean(&samples[..count.min(5)])])
}

// Both pitches share the authored interfaces. Sample the actual centre and
// feet before adding anything to the roof. Do not substitute an adjacent cell.
fn socket(u: &RangeUnit, bay: usize) -> Option<Vec3> {
    let vol = &u.body.vol;
    let has = |p| {
        let [x, y, z] = u.greben_local_point(p);
        vol.try_get(x, y, z)
    };
    let mount = [116, 103, bay];
    if !u.full_greben()
        || !has(mount)
        || ![94, 138]
            .into_iter()
            .all(|x| [bay - 9, bay + 9].into_iter().all(|z| has([x, 103, z])))
    {
        return None;
    }
    let [x, y, z] = u.greben_local_point(mount);
    let cell = f32::from(u.body.mm) / voxel::unit::WORLD_MM as f32;
    Some(
        Vec3::new(
            x as f32 + 0.5 - vol.nx as f32 * 0.5,
            y as f32 + 1.,
            z as f32 + 0.5 - vol.nz as f32 * 0.5,
        ) * cell,
    )
}

fn feed(product: Option<RangeUnitKind>, progress: Option<(u32, u32, u64, u64)>) -> f32 {
    if !matches!(
        product,
        Some(RangeUnitKind::Crawler | RangeUnitKind::SkobaDrone)
    ) {
        return 0.;
    }
    let Some((ticks, total, paid, cost)) = progress else {
        return 0.;
    };
    if total == 0 || cost == 0 {
        return 0.;
    }
    (ticks as f32 / total as f32)
        .min(paid as f32 / cost as f32)
        .min(1.)
}

fn stroke(load: f32, bay: usize, seconds: f32) -> f32 {
    let offset = if bay == 20 { 1. } else { -1. };
    let cycle = (seconds * std::f32::consts::PI).cos() * offset;
    load * (1.12 + 0.26 * cycle)
}

impl State {
    pub(super) fn register(&mut self, id: usize) {
        self.stations.insert(id, None);
    }

    pub(super) fn update(
        &mut self,
        scene: &Scene,
        diagnostic: bool,
        mut dust: Option<&mut fire::Effects>,
    ) {
        let sim = &scene.sim;
        let stamp = (scene.generation, sim.tick);
        let previous = self.last.replace(stamp);
        if previous == Some(stamp) {
            return;
        }
        self.heads.clear();
        if self.stations.is_empty() {
            return;
        }
        let Some((rules, _)) = sim.frontier() else {
            return;
        };
        for (&id, reading) in &mut self.stations {
            *reading = if !sim.allied(id)
                || !sim
                    .units
                    .get(id)
                    .is_some_and(|u| u.status.alive && u.kind == RangeUnitKind::GrebenStorage)
            {
                None
            } else if sim.mass_fabricator(id) {
                Some(conversion_load(
                    sim.industry_work(),
                    id,
                    sim.tick,
                    rules.fabricator,
                ))
            } else if rules.player.replicates() && !sim.unit_under_construction(id) {
                Some(feed(sim.production_front(id), sim.production_progress(id)))
            } else {
                None
            };
        }
        if sim.battle.phase != sim_core::blast::battle::Phase::Fighting
            || !rules.player.replicates()
        {
            return;
        }
        let events = sim.industry_work();
        let now = fire::timeline::seconds(sim.tick, fraction(scene));
        let mut emitted = 0;
        for event in events.iter().rev() {
            let Some(edge) = event.edge else { continue };
            let emit = dust.is_some()
                && !diagnostic
                && !scene.paused
                && emitted < 8
                && fresh(previous, scene.generation, sim.tick, event);
            if event.amount == 0 || (!emit && event.tick != sim.tick) {
                continue;
            }
            let id = event.station;
            if !self.stations.get(&id).is_some_and(Option::is_some) {
                continue;
            }
            let Some(at) = surface(scene, edge) else {
                continue;
            };
            if event.tick == sim.tick {
                if let Some(mut points) = patch(events, id, sim.tick, |p| surface(scene, p)) {
                    // Keep the sample head above neighbouring ledges. Reject
                    // tall cliffs rather than raising the tool out of reach.
                    if points.iter_mut().all(|p| clear_head(scene, p))
                        && continuous_floor(points, |x, z| sim.world.column_ceiling(x, z))
                    {
                        self.heads.push((id, points));
                    }
                }
            }
            if !emit {
                continue;
            }
            let Some(fx) = dust.as_deref_mut() else {
                continue;
            };
            let [x, y, z] = edge.map(|v| v as u32);
            let mat = sim.world.material(x, y - 1, z);
            let angle = (event.tick.wrapping_mul(137).wrapping_add(id as u32) % 360) as f32;
            let (s, c) = angle.to_radians().sin_cos();
            let born = now - (sim.tick - event.tick) as f32 / sim_core::TICKS_PER_SECOND as f32;
            fx.emit_rail_dust(at, Vec3::new(c * 6., 11., s * 6.), born, mat);
            emitted += 1;
        }
    }

    pub(super) fn pose(
        &self,
        scene: &Scene,
        visual: &Visual,
        id: usize,
        part: Part,
        diagnostic: bool,
    ) -> Option<Transform> {
        let sim = &scene.sim;
        let u = sim.units.get(id)?;
        if diagnostic
            || !u.status.alive
            || u.kind != RangeUnitKind::GrebenStorage
            || !sim.allied(id)
        {
            return None;
        }
        let reading = self.stations.get(&id).copied().flatten()?;
        let bay = match part {
            Part::Cutter | Part::Mill => {
                let (_, [from, to]) = self.heads.iter().find(|(station, _)| *station == id)?;
                let at = from.lerp(*to, fraction(scene));
                let phase =
                    fire::timeline::seconds(sim.tick, fraction(scene)) * std::f32::consts::TAU;
                return Some(match part {
                    Part::Mill => {
                        Transform::from_translation(at).with_rotation(Quat::from_rotation_y(phase))
                    }
                    _ => Transform::from_translation(at + Vec3::Y * 12.),
                });
            }
            Part::Press | Part::Bed => 20,
            Part::Coil(bay) | Part::Housing(bay) | Part::Vane(bay, _) => bay,
        };
        let local = socket(u, bay)?;
        let (origin, hull) = visual
            .displayed_hull(id, u.kind, scene.generation)
            .unwrap_or_else(|| {
                let p = visible(u, visual.previous.get(id), scene);
                (p.pos, render::realtime::hull_rotation(p.up, p.yaw))
            });
        let mut t = Transform::from_translation(origin + hull * local).with_rotation(hull);
        match part {
            Part::Press => {
                let progress = reading;
                // Out and back over one paid order. A blocked order stalls
                // in place and a completed one is already home.
                let travel = 1. - (2. * progress - 1.).abs();
                t.translation += hull * Vec3::X * (92. * travel - 46.);
            }
            Part::Coil(_) | Part::Vane(_, _) => {
                let load = reading;
                let angle = stroke(
                    load,
                    bay,
                    fire::timeline::seconds(sim.tick, fraction(scene)),
                );
                if let Part::Vane(_, side) = part {
                    t.translation += hull * Vec3::new(0., 16., side * 20.);
                    let flip = if side < 0. { std::f32::consts::PI } else { 0. };
                    t.rotation = hull * Quat::from_rotation_y(flip) * Quat::from_rotation_x(angle);
                } else if load == 0. {
                    return None;
                } else {
                    t.scale.x = 0.25 + 0.75 * load;
                }
            }
            _ => {}
        }
        Some(t)
    }
}

// Consecutive samples may be on opposite lips of a narrow cut.
// Suppress the whole stroke if the interpolated centre loses the floor.
fn continuous_floor([from, to]: [Vec3; 2], ceiling: impl Fn(u32, u32) -> u32) -> bool {
    let steps = ((to - from).abs().max_element().ceil() as u32).max(1);
    (0..=steps).all(|i| {
        let at = from.lerp(to, i as f32 / steps as f32);
        let top = ceiling(at.x as u32, at.z as u32);
        top > 0 && (top as f32 - at.y).abs() <= 10.
    })
}

fn clear_head(scene: &Scene, point: &mut Vec3) -> bool {
    let world = &scene.sim.world;
    let mut top = point.y;
    for x in [-18, 0, 18] {
        for z in [-11, 0, 11] {
            let x = (point.x as i32 + x) as u32;
            let z = (point.z as i32 + z) as u32;
            if x >= world.nx || z >= world.nz {
                return false;
            }
            top = top.max(world.column_ceiling(x, z) as f32);
        }
    }
    if top - point.y > 10. {
        return false;
    }
    point.y = top;
    true
}
