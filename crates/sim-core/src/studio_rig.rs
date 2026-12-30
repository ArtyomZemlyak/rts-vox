//! Partition imported art in its rest pose. No voxels are synthesized.
//! This preset expects four separate contact patches, one per quadrant.
use crate::damage::Frame;
use modding::range::StudioDrive;
use voxel::unit::{Attach, Leg, Part, UnitBody};

/// One pristine template per shipped drive. The simulation owns this data
/// even on a headless client with no GLB reader or graphical assets.
pub(super) fn vehicle(kind: super::RangeUnitKind, at: [i32; 3]) -> super::RangeUnit {
    use super::{RangeUnit, RangeUnitKind};
    use std::sync::{Arc, OnceLock};
    struct Vehicle {
        template: Arc<UnitBody>,
        fuel: Option<[u8; 3]>,
    }
    static MODELS: [OnceLock<Vehicle>; RangeUnitKind::COUNT] =
        [const { OnceLock::new() }; RangeUnitKind::COUNT];
    let model = MODELS[kind.index()].get_or_init(|| {
        let def = kind.studio_blueprint().expect("registered vehicle");
        let body = RangeUnit::authored_body(kind, &def).expect("shipped vehicle");
        Vehicle {
            template: Arc::new(body),
            fuel: def.fuel,
        }
    });
    let mut unit = RangeUnit::with_body(kind, at, (*model.template).clone());
    unit.authored_template = Some(Arc::clone(&model.template));
    unit.authored_fuel = model.fuel;
    unit
}

type Cell = [usize; 3];
fn joint([x, y, z]: Cell) -> (i16, i16, i16) {
    (x as i16, y as i16, z as i16)
}
fn middle(points: &[Cell], height: usize) -> Result<Cell, String> {
    let count = points.iter().filter(|p| p[1] == height).count();
    if count == 0 {
        return Err(format!("missing joint at height {height}"));
    }
    let mut sum = [0; 3];
    for p in points.iter().filter(|p| p[1] == height) {
        for a in [0, 2] {
            sum[a] += p[a] + 1;
        }
    }
    Ok([sum[0] / count, height, sum[2] / count])
}

/// Centre a pin on the bearing shared by the two solids. A separate
/// outboard knuckle may reach the same height as the hip. Taking the
/// centroid of both footprints can put the pivot entirely in air.
fn bearing(body: &UnitBody, link: &[Cell], layer: usize, neighbour: usize) -> Result<Cell, String> {
    let patch: Vec<_> = link
        .iter()
        .copied()
        .filter(|&[x, y, z]| y == layer && body.vol.get(x, neighbour, z))
        .collect();
    if patch.is_empty() {
        // Older sheets can leave intentional gaps between the links.
        return middle(link, layer);
    }
    let centre = middle(&patch, layer)?;
    // A pin lies on a cell corner. Choose its nearest supported corner
    // even for a non-convex bearing or two separated mounting pads.
    let mut best = None;
    for [x, _, z] in patch {
        for a in [x, x + 1] {
            for b in [z, z + 1] {
                let d = a.abs_diff(centre[0]).pow(2) + b.abs_diff(centre[2]).pow(2);
                let candidate = (d, [a, layer, b]);
                if best.is_none_or(|old| candidate < old) {
                    best = Some(candidate);
                }
            }
        }
    }
    Ok(best.unwrap().1)
}

// Keep local grids tight. Pivot and parent offset are in the same rest grid.
fn take(
    body: &mut UnitBody,
    cells: &[Cell],
    pivot: Cell,
    parent: Option<(u8, Cell)>,
) -> Result<(u8, Cell), String> {
    if cells.is_empty() {
        return Err("empty limb".into());
    }
    let mut lo = pivot;
    let mut hi = pivot;
    for p in cells {
        for a in 0..3 {
            lo[a] = lo[a].min(p[a]);
            hi[a] = hi[a].max(p[a] + 1);
        }
    }
    let [nx, ny, nz] = std::array::from_fn(|i| (hi[i] - lo[i]) as u8);
    let mut part = UnitBody::new_scaled(nx, ny, nz, 1, body.mm);
    for &[x, y, z] in cells {
        let finish = body.finish_at(x, y, z);
        let code = body.cut_at(x, y, z);
        if body.part_at(x, y, z) != Part::Armour || !body.remove(x, y, z) {
            return Err("joint would split a functional cell or duplicate a limb".into());
        }
        let [a, b, c] = [x - lo[0], y - lo[1], z - lo[2]];
        part.set(a, b, c, Part::Armour);
        part.set_finish(a, b, c, finish);
        if code != 0 {
            part.set_cut(a, b, c, code);
        }
    }
    let (parent, offset) = parent.map_or((0, [0; 3]), |(i, o)| (i + 1, o));
    let [a, b, c] = std::array::from_fn(|j| pivot[j] as i16 - offset[j] as i16);
    let [x, y, z] = std::array::from_fn(|j| (pivot[j] - lo[j]) as u8);
    let mut attach = Attach::flat((a, b, c), (x, y, z));
    attach.parent = parent;
    let i = body.segments.len() as u8;
    body.push_segment(attach, part);
    Ok((i, lo))
}

// Do not rotate painted side panels that share the wheel lane but
// have no six-connected path to the tire touching the ground.
fn rolling_component(points: Vec<Cell>) -> Result<Vec<Cell>, String> {
    let mut free = points
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>();
    let seed = free
        .iter()
        .find(|p| p[1] == 0)
        .copied()
        .ok_or("no wheel on the ground")?;
    free.remove(&seed);
    let mut cells = vec![seed];
    let mut i = 0;
    while i < cells.len() {
        for axis in 0..3 {
            for delta in [-1, 1] {
                let mut p = cells[i];
                p[axis] = p[axis].wrapping_add_signed(delta);
                if free.remove(&p) {
                    cells.push(p);
                }
            }
        }
        i += 1;
    }
    if free.iter().any(|p| p[1] == 0) {
        return Err("multiple disjoint tires in a quarter".into());
    }
    Ok(cells)
}

/// Checking connectivity on the combined body can take a shortcut across
/// the bearing. Repeat the bit-column flood on each half at import only.
pub(super) fn check_bearing(
    b: &UnitBody,
    [x, y, z]: [u8; 3],
    scratch: &mut voxel::topo::unit::CoreBufs,
) -> Result<(), String> {
    let v = &b.vol;
    let stride = usize::from(v.words) * usize::from(v.ny);
    let at = usize::from(v.words) * usize::from(b.turret_y);
    if at == 0 || at >= stride || y < b.turret_y || x >= v.nx || y >= v.ny || z >= v.nz {
        return Err("invalid moving bearing".into());
    }
    let mut half = v.clone();
    for (keep, seed) in [(0..at, b.core), (at..stride, (x, y, z))] {
        for (row, source) in half
            .cols
            .chunks_exact_mut(stride)
            .zip(v.cols.chunks_exact(stride))
        {
            row.fill(0);
            row[keep.clone()].copy_from_slice(&source[keep.clone()]);
        }
        let status = voxel::topo::unit::core_connectivity(&half, scratch, seed, 1);
        if !status.core_alive || status.detached != 0 {
            return Err("disconnected layer at the bearing".into());
        }
    }
    Ok(())
}

pub(super) fn split(b: &mut UnitBody, mode: StudioDrive) -> Result<(), String> {
    let [nx, ny, nz] = [b.vol.nx, b.vol.ny, b.vol.nz].map(usize::from);
    if nx < 12 || nz < 12 || ny < 12 {
        return Err("mobility requires a larger grid".into());
    }
    if mode == StudioDrive::Joint {
        // The narrow neck crosses the longitudinal midpoint. Each half
        // carries a left and a right track. Keep functional roles in front.
        let mid = nx / 2;
        let mut rear = Vec::new();
        let mut contacts = [false; 4];
        let mut neck = Vec::new();
        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    if !b.vol.get(x, y, z) {
                        continue;
                    }
                    if y == 0 {
                        if x.abs_diff(mid) < 2 || z.abs_diff(nz / 2) < 2 {
                            return Err("joint needs four distinct track contacts".into());
                        }
                        contacts[usize::from(x >= mid) + 2 * usize::from(z >= nz / 2)] = true;
                    }
                    // A traversing crown belongs to the front section even
                    // where its upper geometry overhangs the articulation.
                    if x < mid && (b.turret_y == 0 || y < usize::from(b.turret_y)) {
                        rear.push([x, y, z]);
                        if x + 1 == mid && b.vol.get(mid, y, z) {
                            neck.push([mid, y, z]);
                        }
                    }
                }
            }
        }
        if neck.is_empty()
            || contacts.contains(&false)
            || neck.iter().any(|p| p[2].abs_diff(nz / 2) > nz / 4)
        {
            return Err("joint needs a central hinge between two tracked chassis".into());
        }
        let pivot = *neck
            .iter()
            .min_by_key(|p| p[2].abs_diff(nz / 2) * ny + p[1].abs_diff(ny / 2))
            .unwrap();
        take(b, &rear, pivot, None)?;
        b.rear_trailer = true;
        return Ok(());
    }
    let mut points: [Vec<Cell>; 4] = std::array::from_fn(|_| Vec::new());
    let mut deck = ny;
    let mut tread = 0;
    let mut diameter = 0;
    let mut lane_bridge = ny;
    for z in 0..nz {
        for y in 0..ny {
            for x in 0..nx {
                if !b.vol.get(x, y, z) {
                    continue;
                }
                if x == nx / 2 || z == nz / 2 || b.part_at(x, y, z) != Part::Armour {
                    deck = deck.min(y)
                }
                let outer = z.min(nz - 1 - z);
                if y <= 3 {
                    tread = tread.max(outer + 1)
                }
                if outer < (nz / 16).max(1) && y < ny / 2 {
                    if x == nx / 2 {
                        lane_bridge = lane_bridge.min(y)
                    }
                    diameter = diameter.max(y + 1);
                }
                points[usize::from(x >= nx / 2) + 2 * usize::from(z >= nz / 2)].push([x, y, z]);
            }
        }
    }
    if deck < 6 || deck >= ny {
        return Err("expected separate legs below the deck".into());
    }
    // A bridge between the wheel lanes need not cap an outboard wheel.
    // Only the contour along the wheel itself determines its upper limit.
    diameter = diameter.min(lane_bridge);
    // Fenders may touch tires in the visual hull. If all four lower
    // footprints agree on a smaller diameter, mirror their occupied
    // tread into the upper half to separate the stationary arches.
    let mut under_arch = false;
    if mode == StudioDrive::Wheels && diameter >= 8 {
        let spans = points.each_ref().map(|pts| {
            let mut rows = vec![(nx, 0usize); diameter / 2];
            for &[x, y, z] in pts {
                if y < rows.len() && z.min(nz - 1 - z) < tread {
                    let row = &mut rows[y];
                    row.0 = row.0.min(x);
                    row.1 = row.1.max(x + 1);
                }
            }
            rows.iter()
                .map(|&(a, b)| b.saturating_sub(a))
                .max()
                .unwrap_or(0)
        });
        let width = spans[0];
        if width >= 6 && width + 2 < diameter && spans.iter().all(|&d| d == width) {
            diameter = width;
            under_arch = true;
        }
    }
    if mode != StudioDrive::Walk {
        if diameter < 6 || tread >= nz / 2 {
            return Err("expected two outboard wheel lanes".into());
        }
        b.wheel_radius = (diameter / 2) as u8;
    }
    for (q, pts) in points.iter().enumerate() {
        let wheel = |p: &&Cell| p[1] < diameter && p[2].min(nz - 1 - p[2]) < tread;
        if mode == StudioDrive::Wheels {
            let drum = rolling_component(
                pts.iter()
                    .filter(wheel)
                    .copied()
                    .filter(|&[x, y, z]| {
                        !under_arch || y < diameter / 2 || b.vol.get(x, diameter - 1 - y, z)
                    })
                    .collect(),
            )?;
            let mut pivot = middle(&drum, diameter / 2)?;
            // The axle is parallel to Z. Anchor its inner end to the hull.
            pivot[2] = if pivot[2] < nz / 2 { tread } else { nz - tread };
            take(b, &drum, pivot, None)?;
            continue;
        }
        let hybrid = mode == StudioDrive::Hybrid;
        let ankle_h = if hybrid { diameter / 2 } else { deck / 5 };
        if ankle_h + 3 >= deck {
            return Err("wheel leaves no space for a knee".into());
        }
        let knee_h = (deck + ankle_h) / 2;
        let (foot, link): (Vec<_>, Vec<_>) =
            pts.iter()
                .copied()
                .partition(|p| if hybrid { wheel(&p) } else { p[1] < ankle_h });
        let (lower, upper): (Vec<_>, Vec<_>) = link
            .into_iter()
            .filter(|p| p[1] < deck)
            .partition(|p| p[1] < knee_h);
        let mut hip = bearing(b, &upper, deck - 1, deck)?;
        hip[1] = deck;
        let knee = bearing(b, &upper, knee_h, knee_h - 1)?;
        let mut ankle = if hybrid {
            middle(&foot, ankle_h)?
        } else {
            bearing(b, &foot, ankle_h - 1, ankle_h)?
        };
        ankle[1] = ankle_h;
        let thigh = take(b, &upper, hip, None)?;
        let shin = take(b, &lower, knee, Some(thigh))?;
        let sole = take(b, &foot, ankle, Some(shin))?;
        b.push_leg(Leg {
            hip: joint(hip),
            knee: joint(knee),
            ankle: joint(ankle),
            thigh: thigh.0,
            shin: shin.0,
            knee_ball: None,
            ankle_ball: None,
            foot: Some(sole.0),
            // ride::supports_of orders +X/+Z, +X/-Z, -X/+Z, -X/-Z.
            support: [3, 1, 2, 0][q],
            phase_shift_pct: 0,
        });
    }
    Ok(())
}

pub(super) fn roll(body: &UnitBody, phases: [i32; 2], frames: &mut [Frame]) {
    let lanes = phases.map(|angle| (fx::angle::cos(angle), fx::angle::sin(angle)));
    for (i, f) in frames.iter_mut().enumerate() {
        if !body.legs.is_empty() && !body.legs.iter().any(|l| l.foot == Some(i as u8)) {
            continue;
        }
        // Rigid Studio wheels are ordered rear/front on the negative
        // Z lane, then rear/front on the opposite lane.
        let (c, s) = lanes[usize::from(body.legs.is_empty() && i >= 2)];
        let (x, y) = (f.x, f.y);
        f.x = x.scale(c).sub(y.scale(s));
        f.y = y.scale(c).add(x.scale(s));
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imported_bearing_keeps_two_independently_connected_frames() {
        use crate::blast::{RangeUnit, RangeUnitKind};
        use modding::range::RangeBody;
        let check = |bytes: &str, fuel| {
            let def = RangeBody {
                assembly: None,
                size: [3, 2, 1],
                core_size: 1,
                cell_mm: Some(200),
                parts: vec![],
                voxels: Some(bytes.into()),
                micro: String::new(),
                cuts: String::new(),
                mobility: None,
                rotating_at: Some(1),
                barrel: Some(([0, 1, 0], [1, 2, 1], 0)),
                fuel: Some(fuel),
                surface: None,
            };
            RangeUnit::authored_body(RangeUnitKind::Tank, &def)
                .map(|_| ())
                .err()
        };
        assert_eq!(check("121315141111", [1, 0, 0]), None);
        // Both half-islands are reachable through the opposite frame.
        for (cells, fuel) in [
            ("121315140011", [1, 0, 0]),
            ("120013141115", [2, 0, 0]),
            ("121115141311", [1, 1, 0]),
            ("111315141211", [1, 0, 0]),
        ] {
            let error = check(cells, fuel).expect("invalid moving assembly");
            assert!(error.contains("bearing"), "{cells} {error}");
        }
    }

    #[test]
    fn opposing_lanes_on_a_tight_turn_survive_snapshot_and_reversal() {
        use crate::blast::{battle::Order, BlastRange, SnapshotLimits};
        use modding::{explosion::ExplosionConfig, range::RangeLayout};
        let config =
            ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
        let layout = RangeLayout::from_ron(include_str!(
            "../../../data/asset-studio/meridian/scene.ron"
        ))
        .unwrap();
        let mut r = BlastRange::with_layout(config.clone(), layout).unwrap();
        for _ in 0..31 {
            r.step();
        }
        let order = |r: &mut BlastRange, throttle, turn| {
            assert!(r.battle_order(
                0,
                Order::Pilot {
                    throttle,
                    turn,
                    aim: [128, 90, 256],
                    fire: false,
                },
                None
            ));
        };
        order(&mut r, 1, 1);
        r.step();
        let u = &r.units[0];
        let angles = u.motion.wheel_angles().map(|a| fx::angle::diff(a, 0));
        assert!(angles[0] > 0 && angles[1] < 0);
        let wheels = &u.seg_frames;
        assert_eq!(wheels[0].x, wheels[1].x);
        assert_eq!(wheels[2].x, wheels[3].x);
        assert_ne!(wheels[0].x, wheels[2].x);
        let mut other =
            BlastRange::restore_with_limits(config, &r.snapshot(), SnapshotLimits::DEFAULT)
                .unwrap();
        assert_eq!(wheels, &other.units[0].seg_frames);
        for i in 0..90 {
            if i == 30 {
                order(&mut r, -1, -1);
                order(&mut other, -1, -1);
            }
            r.step();
            other.step();
            assert_eq!(r.units[0].seg_frames, other.units[0].seg_frames);
        }
        assert_eq!(r.state_hash(), other.state_hash());
    }

    #[test]
    fn bearing_uses_the_supported_pad_even_if_an_outer_knuckle_is_wider() {
        let mut body = UnitBody::new_scaled(32, 24, 32, 1, 200);
        let mut link = vec![[4, 10, 4], [4, 10, 5]];
        body.set(4, 11, 4, Part::Armour);
        body.set(4, 11, 5, Part::Armour);
        for x in 20..26 {
            link.push([x, 10, 5]);
        }
        assert_eq!(bearing(&body, &link, 10, 11).unwrap(), [5, 10, 5]);
        // Two touching pads with empty space between them. The averaged
        // centre alone would float outside both mounting surfaces.
        body.set(25, 11, 5, Part::Armour);
        assert_eq!(bearing(&body, &link, 10, 11).unwrap(), [5, 10, 5]);
        assert_eq!(bearing(&body, &link, 10, 9), middle(&link, 10));
    }

    #[test]
    fn aiming_while_steering_cannot_turn_a_rigid_studio_hull_over_its_wheels() {
        use crate::blast::RangeUnit;
        let map = modding::range::RangeLayout::from_ron(include_str!(
            "../../../data/asset-studio/meridian/scene.ron"
        ))
        .unwrap();
        let def = &map.units[0];
        let body = RangeUnit::authored_body(def.kind, &map.unit_bodies[&0]).unwrap();
        let mut u = RangeUnit::with_body(def.kind, def.at, body);
        assert_eq!(u.body.turret_y, 0);
        assert_eq!(u.body.segments.len(), 4);
        for heading in [0, 6603, 16384, 49152] {
            if heading == 6603 {
                u.authored_template = Some(std::sync::Arc::new(u.body.clone()));
            }
            u.motion.drive.head = heading;
            u.update_pose(heading);
            let wheels = u.seg_frames.clone();
            let hull = u.pose;
            let sample = |unit: &RangeUnit| {
                let checks = [[22, 10, 0], [6, 7, 13], [14, 11, 5], [19, 20, 6]];
                checks.map(|p| {
                    let v = hull.world(p.map(|a| fx::Fx::from_ratio(2 * a + 1, 2)));
                    let at = [v.x, v.y, v.z].map(|n| n.to_int_trunc());
                    let hit = unit.hit(at);
                    assert_eq!(hit, unit.hit_with_turret(at, &hull, &wheels, 8192, -320));
                    hit
                })
            };
            let before = sample(&u);
            assert!(before[0].is_none());
            assert!(before[1].is_some());
            for delta in [-6603, 8192, 16384] {
                u.turret_pitch = 320;
                u.update_pose(heading + delta);
                assert_eq!(u.turret_pitch, 320);
                u.turret_pitch = -320;
                assert_eq!(u.root_frame(0), hull);
                assert_eq!(u.seg_frames, wheels);
                assert_eq!(sample(&u), before);
            }
        }
        let frame = u.seg_frames[1];
        let v = frame.world([7, 12, 1].map(|i| fx::Fx::from_ratio(2 * i + 1, 2)));
        let at = [v.x, v.y, v.z].map(|a| a.to_int_trunc());
        assert_eq!(u.hit(at), Some((2, [7, 12, 1])));
        u.seg_gone[1] = true;
        assert_eq!(u.hit(at), None);
        assert_eq!(
            u.hit_with_turret(at, &u.pose, &u.seg_frames, -6603, 320),
            None
        );
        u.body.segments.clear();
        u.body.wheel_radius = 0;
        assert_eq!(u.aimed_frame(&u.pose, 8192, 320), u.pose);
    }

    #[test]
    fn wheel_lane_excludes_disjoint_panels_and_retains_paint() {
        let mut b = UnitBody::new(24, 24, 24, 1);
        for x in 0..24 {
            for z in 0..24 {
                for y in 8..16 {
                    b.set(x, y, z, Part::Armour)
                }
            }
        }
        for x in [3, 16] {
            for z in [0, 20] {
                for a in x..x + 5 {
                    for c in z..z + 4 {
                        for y in 0..8 {
                            b.set(a, y, c, Part::Armour)
                        }
                    }
                }
                b.set_finish(x, 0, z, 9);
            }
        }
        b.set(10, 7, 0, Part::Armour);
        b.set(10, 6, 0, Part::Armour);
        let all = b.solid_count();
        split(&mut b, StudioDrive::Wheels).unwrap();
        assert_eq!(b.wheel_radius, 4);
        assert!(b.vol.get(10, 6, 0));
        assert_eq!(b.segments.len(), 4);
        for s in &b.segments {
            assert_eq!(s.body.finish_at(0, 0, 0), 9);
            assert_eq!(s.body.solid_count(), 5 * 8 * 4);
        }
        assert_eq!(
            all,
            b.solid_count() + b.segments.iter().map(|s| s.body.solid_count()).sum::<u32>()
        );
    }

    #[test]
    fn hinge_transfers_exactly_the_rear_and_requires_four_contacts() {
        let mut b = UnitBody::new(32, 16, 20, 1);
        for x in 2..30 {
            for z in 8..12 {
                b.set(x, 6, z, Part::Armour);
            }
            if !(13..19).contains(&x) {
                for z in 1..19 {
                    b.set(x, 6, z, Part::Armour);
                    if !(5..15).contains(&z) {
                        for y in 0..6 {
                            b.set(x, y, z, Part::Armour);
                        }
                    }
                }
            }
        }
        let mut bad = b.clone();
        bad.set(16, 0, 10, Part::Armour);
        assert!(split(&mut bad, StudioDrive::Joint).is_err());
        let count = b.solid_count();
        split(&mut b, StudioDrive::Joint).unwrap();
        assert!(b.rear_trailer);
        assert_eq!(b.segments.len(), 1);
        let trailer = &b.segments[0];
        assert_eq!(trailer.attach.at, (16, 6, 10));
        assert_eq!(b.solid_count() + trailer.body.solid_count(), count);
        assert!(!b.vol.get(7, 0, 2));
        assert!(b.vol.get(24, 0, 2));
    }

    #[test]
    fn fenders_touching_tires_stay_fixed() {
        let mut b = UnitBody::new(32, 32, 24, 1);
        for x in [3, 21] {
            for z in [0, 20] {
                for a in x..x + 8 {
                    for c in z..z + 4 {
                        for y in 0..12 {
                            if y != 0 || (x + 1..x + 7).contains(&a) {
                                b.set(a, y, c, Part::Armour);
                            }
                        }
                    }
                }
            }
        }
        for x in 0..32 {
            for z in 4..20 {
                b.set(x, 9, z, Part::Armour);
            }
        }
        split(&mut b, StudioDrive::Wheels).unwrap();
        assert_eq!(b.wheel_radius, 4);
        for s in &b.segments {
            assert_eq!(s.body.solid_count(), (8 * 8 - 4) * 4);
        }
        assert!(b.vol.get(3, 7, 0));
        assert!(b.vol.get(5, 9, 0));
        assert!(!b.vol.get(5, 7, 0));
    }

    #[test]
    fn split_preserves_shaped_cells_at_local_offset() {
        let mut b = UnitBody::new(24, 24, 24, 1);
        b.set(7, 4, 6, Part::Armour);
        b.set_finish(7, 4, 6, 11);
        b.set_cut(7, 4, 6, 2);
        take(&mut b, &[[7, 4, 6]], [6, 4, 6], None).unwrap();
        let seg = &b.segments[0].body;
        assert!(!b.vol.get(7, 4, 6));
        assert!(seg.vol.get(1, 0, 0));
        assert_eq!((seg.finish_at(1, 0, 0), seg.cut_at(1, 0, 0)), (11, 2));
    }
}
