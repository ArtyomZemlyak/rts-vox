//! Fit short repeated stair treads to planes. An isolated lip, corner, hole
//! or one-cell sheet has no second parallel riser and stays on the lattice.
use super::{Corner, Vec3, SIDES};

fn axis(side: usize) -> Vec3 {
    Vec3::from_array(SIDES[side].0.map(|x| x as f32))
}

fn contact(faces: u8) -> bool {
    faces & (faces >> 1) & 0b010101 != 0
}

const MAX_RUN: usize = 4;
const MAX_OFFSET: f32 = 0.46;

pub(super) fn fit(nodes: &mut [Corner], links: &[[usize; 6]]) -> Vec<Vec3> {
    let mut offsets = vec![Vec3::ZERO; nodes.len()];
    let mut counts = vec![0u8; nodes.len()];
    for i in 0..nodes.len() {
        let turns = nodes[i].faces & nodes[i].edges;
        if turns.count_ones() < 2 || contact(nodes[i].faces) {
            continue;
        }
        // a points up a riser, b along the tread towards the lower step.
        // Require parallel risers of unit height bounding the same tread.
        for a in 0..6 {
            if turns & (1 << a) == 0 {
                continue;
            }
            for b in 0..6 {
                if a / 2 == b / 2 || turns & (1 << b) == 0 {
                    continue;
                }
                let pair = (1 << a) | (1 << b);
                let turn = |k: usize| {
                    k != usize::MAX && nodes[k].faces & pair == pair && !contact(nodes[k].faces)
                };
                if !turn(links[i][a]) {
                    continue;
                }
                let mut row = [i; MAX_RUN + 1];
                for run in 1..=MAX_RUN {
                    let j = links[row[run - 1]][b];
                    if j == usize::MAX || contact(nodes[j].faces) || nodes[j].faces & (1 << a) == 0
                    {
                        break;
                    }
                    row[run] = j;
                    if nodes[j].faces & (3 << (b & !1)) == 0 {
                        continue;
                    }
                    if turn(j) && turn(links[j][a ^ 1]) {
                        let length = run as f32;
                        let n = (axis(a) * length + axis(b)).normalize();
                        let travel = (0.5 * n.dot(axis(a))).min(MAX_OFFSET);
                        for (t, &k) in row[..=run].iter().enumerate() {
                            offsets[k] += n * (travel * (1.0 - 2.0 * t as f32 / length));
                            nodes[k].normal += n;
                            counts[k] += 1;
                        }
                    }
                    break;
                }
            }
        }
    }
    if counts.iter().any(|&count| count != 0) {
        // Keep the original riser votes immutable. A secondary fit must
        // never seed another fit farther down the row in traversal order.
        for (offset, &count) in offsets.iter_mut().zip(&counts) {
            *offset /= f32::from(count.max(1));
        }
        // Estimate a common cutting plane for compound stairs from the local
        // exposed area. This is a vote over original face directions, never a
        // movement of lattice corners or a blend of output vertex normals.
        let mut next = vec![Vec3::ZERO; nodes.len()];
        for _ in 0..3 {
            for (i, n) in nodes.iter().enumerate() {
                let mut votes = n.area * 2.;
                let mut count = 2.;
                for &j in &links[i] {
                    if j != usize::MAX
                        && !contact(nodes[j].faces)
                        && nodes[j].area.dot(n.area) >= 0.
                    {
                        votes += nodes[j].area;
                        count += 1.;
                    }
                }
                next[i] = votes / count;
            }
            for (n, v) in nodes.iter_mut().zip(&next) {
                n.area = *v;
            }
        }
        // Where stairs meet on three axes, project along the local facet
        // normal, never tangentially. Bound the fit by one shared displacement.
        for i in 0..nodes.len() {
            let n = &nodes[i];
            let normal = n.area.normalize_or_zero();
            if contact(n.faces) || normal.abs().min_element() < 0.20 {
                continue;
            }
            let mut sum = 0.;
            let mut count = 0;
            let mut stairs = counts[i] != 0;
            for (dir, &j) in links[i].iter().enumerate() {
                if j == usize::MAX || contact(nodes[j].faces) {
                    continue;
                }
                if counts[j] > 0 {
                    stairs = true;
                }
                count += 1;
                sum += axis(dir).dot(normal);
            }
            if stairs && count >= 3 {
                nodes[i].normal = normal;
                offsets[i] = normal * (sum * 0.75 / count as f32);
            }
        }
    }
    for (i, node) in nodes.iter_mut().enumerate() {
        let mut delta = offsets[i];
        node.normal = node.normal.normalize_or_zero();
        if node.dent > 0.0 && !contact(node.faces) {
            let mut outward = Vec3::ZERO;
            for k in 0..6 {
                if node.faces & (1 << k) != 0 {
                    outward += axis(k);
                }
            }
            delta -= node.normal.normalize_or(outward.normalize_or_zero()) * (super::DENT_DEPTH * node.dent);
        }
        offsets[i] = node.origin + delta.clamp_length_max(MAX_OFFSET);
    }
    offsets
}

// On long shallow runs the displacement cap leaves a tiny residual riser.
// Shade a complete fitted face with the exact plane, never blend across edges.
pub(super) fn direction(nodes: &[Corner], ids: [usize; 4], flat: Vec3, axis: Vec3) -> Vec3 {
    let n = nodes[ids[0]].normal;
    if n.dot(axis) > 0.20
        && ids
            .iter()
            .all(|&i| nodes[i].dent == 0. && nodes[i].normal.dot(n) > 0.99999)
    {
        n
    } else if ids.iter().any(|&i| nodes[i].normal != Vec3::ZERO) {
        let v = ids.map(|i| nodes[i].area).into_iter().sum::<Vec3>();
        let m = v.abs().max_element().max(0.01);
        let cut = (v * (2.0 / m)).round().normalize_or(flat);
        if cut.dot(axis) > 0.20 && cut.dot(flat) > 0.42 {
            cut
        } else {
            flat
        }
    } else {
        flat
    }
}

pub(super) fn tone(n: &Corner, side: usize) -> f32 {
    if n.normal != Vec3::ZERO || n.faces.count_ones() == 1 {
        return 1.;
    }
    if n.edges & (1 << side) != 0 {
        0.69
    } else if n.edges & (1 << (side ^ 1)) == 0 {
        1.14
    } else if n.faces.count_ones() >= 3 {
        1.18
    } else {
        1.09
    }
}
