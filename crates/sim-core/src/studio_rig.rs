//! Partition imported art in its rest pose. No voxels are synthesized.
//! This preset expects four separate contact patches, one per quadrant.
use crate::damage::Frame;
use modding::range::StudioDrive;
use voxel::unit::{Attach, Leg, Part, UnitBody};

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

pub(super) fn split(b: &mut UnitBody, mode: StudioDrive) -> Result<(), String> {
    let [nx, ny, nz] = [b.vol.nx, b.vol.ny, b.vol.nz].map(usize::from);
    if nx < 12 || nz < 12 || ny < 12 {
        return Err("mobility requires a larger grid".into());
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
    if mode != StudioDrive::Walk {
        if diameter < 6 || tread >= nz / 2 {
            return Err("expected two outboard wheel lanes".into());
        }
        b.wheel_radius = (diameter / 2) as u8;
    }
    for (q, pts) in points.iter().enumerate() {
        let wheel = |p: &&Cell| p[1] < diameter && p[2].min(nz - 1 - p[2]) < tread;
        if mode == StudioDrive::Wheels {
            let drum = rolling_component(pts.iter().filter(wheel).copied().collect())?;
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
        let mut hip = middle(&upper, deck - 1)?;
        hip[1] = deck;
        let knee = middle(&upper, knee_h)?;
        let mut ankle = middle(&foot, if hybrid { ankle_h } else { ankle_h - 1 })?;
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

pub(super) fn roll(body: &UnitBody, phase: i32, frames: &mut [Frame]) {
    let c = fx::angle::cos(phase);
    let s = fx::angle::sin(phase);
    for (i, f) in frames.iter_mut().enumerate() {
        if !body.legs.is_empty() && !body.legs.iter().any(|l| l.foot == Some(i as u8)) {
            continue;
        }
        let (x, y) = (f.x, f.y);
        f.x = x.scale(c).sub(y.scale(s));
        f.y = y.scale(c).add(x.scale(s));
    }
}
#[cfg(test)]
mod tests {
    use super::*;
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
