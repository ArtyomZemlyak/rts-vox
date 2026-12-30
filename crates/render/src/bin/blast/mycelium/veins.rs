//! Ground mesh batches. Topological edges always come from the published
//! graph, including alternate paths and detached, still-live islands.
use super::*;
use std::hash::{DefaultHasher, Hash, Hasher};

pub(super) const PATCH: usize = 96;

pub(super) fn pos([x, y, z]: Cell) -> Vec3 {
    Vec3::new(x as f32 + 0.5, y as f32, z as f32 + 0.5)
}

fn phase(i: usize) -> f32 {
    let x = (i as u32).wrapping_mul(0x9e37_79b9).rotate_left(11);
    (x & 1023) as f32 * (std::f32::consts::TAU / 1024.)
}

fn tier(strength: u16) -> u16 {
    // Sublinear growth keeps the mouths of well-fed routes distinct even
    // when the underlying strength saturates. No mesh churn within a tier.
    let n = strength.max(1);
    let power = n.ilog2();
    let half = if power > 0 { (n >> (power - 1)) & 1 } else { 0 };
    ((power as u16)*2 + half).saturating_sub(11).min(15)
}

fn radius(strength: u16, linked: bool, scout: bool) -> f32 {
    if !linked { return 0.17; }
    // Decimetres. The broad adhesive tissue under the ridge is part of the
    // same strand. A mere connection (including a found but unpaid source)
    // never gains the diameter of a working transport channel.
    if scout { 0.52 } else { 0.54 + 0.085*tier(strength) as f32 }
}

fn breadth(view: &ColonyView, i: usize) -> f32 {
    let n = &view.nodes[i];
    let [x, _, z] = n.at;
    let swell = (x as f32*0.191 + z as f32*0.126).sin()
        * (x as f32*0.054 - z as f32*0.183).cos();
    radius(n.strength, n.connected, n.scout)*(1.+0.09*swell)
}

fn pigment(view: &ColonyView, i: usize) -> Vec3 {
    let n = &view.nodes[i];
    if !n.connected { return BARK; }
    if n.scout {
        let [x, _, z] = n.at;
        let edge = (x as f32*0.213 - z as f32*0.105).cos();
        Vec3::new(0.98, 0.71, 0.09).lerp(LIGHT, 0.24 + 0.19*edge)
    } else {
        GOLD.lerp(HONEY, 0.042*tier(n.strength) as f32)
    }
}

pub(super) fn center(view: &ColonyView, i: usize) -> Vec3 {
    let n = &view.nodes[i];
    let (s, c) = phase(i).sin_cos();
    let r = breadth(view, i);
    let mut p = pos(n.at);
    // Round a staircase only within its supporting cell. Branches, breaks
    // and exposed ore anchors remain pinned to their physical nodes.
    if let &[a, b] = n.neighbours() {
        if let (Some(u), Some(v)) = (view.nodes.get(a as usize), view.nodes.get(b as usize)) {
            if u.live && v.live && !n.source && i != 0 {
                let offset = ((pos(u.at)+pos(v.at))*0.5-p).with_y(0.);
                p += (offset*0.42).clamp_length_max(0.26);
            }
        }
    }
    p + Vec3::new(0.059*c, 0.084 + 0.42*r, 0.059*s)
}

pub(super) fn crown(view: &ColonyView, i: usize) -> Vec3 {
    center(view, i)+Vec3::Y*(0.73*breadth(view, i))
}

fn range(view: &ColonyView, page: usize) -> std::ops::Range<usize> {
    page*PATCH..((page+1)*PATCH).min(view.nodes.len())
}

pub(super) fn signature(view: &ColonyView, page: usize) -> u64 {
    let mut h = DefaultHasher::new();
    for i in range(view, page) {
        let n = &view.nodes[i];
        if !n.live { continue; }
        (i, n.at, tier(n.strength), n.scout, n.source, n.connected, n.parent, n.neighbours().len()).hash(&mut h);
        for &next in n.neighbours() {
            let j = next as usize;
            if let Some(t) = view.nodes.get(j) {
                (j, t.at, t.live, tier(t.strength), t.scout, t.source, t.connected, t.parent, t.neighbours().len()).hash(&mut h);
                if t.neighbours().len() == 2 {
                    for &id in t.neighbours() {
                        if let Some(adj) = view.nodes.get(id as usize) {
                            (id, adj.at, adj.parent, adj.live, adj.connected, adj.scout, tier(adj.strength)).hash(&mut h);
                        }
                    }
                }
            }
        }
    }
    h.finish()
}

pub(super) fn midpoint(a: Vec3, b: Vec3, i: usize) -> Vec3 {
    let side = (b-a).cross(Vec3::Y).normalize_or_zero();
    let lift = if (a.y-b.y).abs() > 0.45 { 0.22 } else { 0.028 };
    (a+b)*0.5 + side*(0.09*phase(i).sin()) + Vec3::Y*lift
}

fn joint(view: &ColonyView, i: usize, toward: usize) -> Option<Vec3> {
    let n = &view.nodes[i];
    let &[a, b] = n.neighbours() else { return None };
    let other = if a as usize == toward { b } else { a };
    let t = view.nodes.get(other as usize)?;
    if !t.live || (t.parent != Some(i as u32) && n.parent != Some(other)) {
        return None;
    }
    let p = center(view, i);
    // Keep the shared orientation local. Changes one more hop away may
    // smooth that segment but can never invalidate the other page’s ring.
    let incoming = (p-pos(t.at).with_y(t.at[1] as f32+0.084+0.42*breadth(view, other as usize))).try_normalize()?;
    let next = &view.nodes[toward];
    let outgoing = (pos(next.at).with_y(next.at[1] as f32+0.084+0.42*breadth(view, toward))-p).try_normalize()?;
    if incoming.dot(outgoing) < -0.32 { return None; }
    (incoming+outgoing).try_normalize()
}

pub(super) fn patch(view: &ColonyView, page: usize) -> Skin {
    let mut skin = Skin::default();
    for i in range(view, page) {
        let node = &view.nodes[i];
        if !node.live { continue; }
        let p = center(view, i);
        let r = breadth(view, i);
        let color = pigment(view, i);
        let degree = node.neighbours().len();
        if degree != 2 {
            let w = if degree > 2 { 1.04*r } else { r.min(0.54) };
            skin.bud(p, Vec3::Y*w*0.74, w, color, 6);
        }
        for &id in node.neighbours() {
            let j = id as usize;
            // Exactly one mantle per real parent edge. Alternate paths stay
            // filamentous, even between two fully reinforced main veins.
            if j <= i { continue; }
            let Some(next) = view.nodes.get(j).filter(|n| n.live) else { continue };
            let q = center(view, j);
            let r2 = breadth(view, j);
            let main = node.parent == Some(id) || next.parent == Some(i as u32);
            if !main {
                let tint = if node.connected { HONEY.lerp(IVORY, 0.28) } else { UMBER };
                let w = r.min(r2).min(0.82)*0.34;
                skin.strand(&[(p, w), (q, w*0.9)], 4, tint, tint*0.81);
                continue;
            }
            let dir = (q-p).normalize_or_zero();
            let left = joint(view, i, j);
            let right = joint(view, j, i).map(|axis| -axis);
            let u = if left.is_some() { p } else { p-dir*0.073 };
            let v = if right.is_some() { q } else { q+dir*0.073 };
            let b = pigment(view, j);
            skin.mantle([(u, r, color), (v, r2, b)], [left, right]);
            // A raised pale cord appears only on strands that have carried
            // a packet. Its position is stable when page IDs are recycled.
            if node.connected && !node.scout && !next.scout {
                let seam = |x: Vec3, w: f32| {
                    let drift = (x.x*0.23-x.z*0.32).sin();
                    x+Vec3::new(drift*0.19, 0.67, drift*0.14)*w
                };
                let m = (p+q)*0.5;
                let w = (r+r2)*0.5;
                skin.strand(&[
                    (seam(p, r), r*0.23),
                    (seam(m, w), w*0.21),
                    (seam(q, r2), r2*0.23),
                ], 5, LIGHT, GOLD);
            }
        }
    }
    skin
}

fn contact(view: &ColonyView, at: Cell) -> Option<(Cell, u16)> {
    view.sources.iter().copied().find(|(p, _)| {
        (p[0]-at[0]).abs() + (p[2]-at[2]).abs() == 1 && (0..=2).contains(&(at[1]-p[1]))
    })
}

pub(super) fn active_signature(view: &ColonyView) -> u64 {
    let mut h = DefaultHasher::new();
    for (i, n) in view.nodes.iter().enumerate() {
        if n.live && n.connected && (n.front || n.source || n.flow) {
            (i, n.at, tier(n.strength), n.front, n.scout, n.source, n.flow, n.parent, center(view, i).to_array().map(f32::to_bits)).hash(&mut h);
            if let Some(j) = n.parent.map(|j| j as usize).filter(|&j| j < view.nodes.len()) {
                let p = &view.nodes[j];
                (p.at, p.live, p.connected, p.scout, tier(p.strength), center(view, j).to_array().map(f32::to_bits)).hash(&mut h);
            }
            if n.source { contact(view, n.at).hash(&mut h); }
        }
    }
    h.finish()
}

fn feeding(skin: &mut Skin, p: Vec3, cell: Cell, material: u16) {
    let face = pos(cell)+Vec3::Y;
    let color = match material {
        17 | 18 => Vec3::new(0.97, 0.32, 0.10),
        19 => Vec3::new(0.96, 0.78, 0.31),
        _ => GOLD,
    };
    let hub = face.lerp(p, 0.36)+Vec3::Y*0.27;
    skin.strand(&[(p, 0.24), (hub, 0.39), (face, 0.16)], 8, IVORY, color);
    let rise = (face-p).with_y(0.).normalize_or_zero()*0.19+Vec3::Y*0.57;
    skin.bud(hub+rise*0.72, rise, 0.30, color, 8);
    for j in 0..5 {
        let (s, c) = (j as f32*2.4).sin_cos();
        let q = face+Vec3::new(0.43*c, 0.08, 0.43*s);
        let knot = q.lerp(hub, 0.21)+Vec3::Y*(0.27+0.072*s);
        skin.strand(&[(hub, 0.14), (knot, 0.11), (q, 0.044)], 5, HONEY, LIGHT);
        if j%2 == 0 {
            skin.bud(knot, Vec3::Y*(0.31+0.12*c), 0.165, color, 6);
        }
    }
}

/// Short, lobed leading margins are attached solely to active tips. They
/// never join two graph nodes or appear on a dead or idle endpoint.
fn fan(skin: &mut Skin, p: Vec3, q: Vec3, id: usize) {
    let Some(v) = (p-q).with_y(0.).try_normalize() else { return };
    let side = v.cross(Vec3::Y);
    let (slant, span) = phase(id).sin_cos();
    let foot = p - v*0.18;
    let lip = p + v*(0.41+0.07*span)+side*(0.17*slant);
    skin.strand(&[(foot, 0.35), (p+Vec3::Y*0.12, 0.43), (lip, 0.29)], 7, HONEY, GOLD);
    for k in 0..5 {
        let a = (k as f32-2.)*0.53 + 0.14*slant;
        let (s, c) = a.sin_cos();
        let dir = v*c + side*s;
        let (bob, len) = phase(id.wrapping_mul(7)+k).sin_cos();
        let toe = lip + dir*(0.83+0.17*len) + Vec3::Y*(0.08*bob - 0.105);
        let joint = lip.lerp(toe, 0.55)+side*(bob*0.087)+Vec3::Y*0.105;
        skin.strand(&[(p, 0.21), (joint, 0.155), (toe, 0.047)], 5, GOLD, LIGHT);
        if k%2 == 0 {
            let nail = toe - dir*0.145;
            let end = nail + side*(0.19*len) + v*0.12;
            skin.strand(&[(joint, 0.085), (end, 0.041)], 4, GOLD, IVORY);
            skin.bud(toe, dir*0.15, 0.087, LIGHT, 5);
        }
    }
}

pub(super) fn active(view: &ColonyView) -> (Skin, Skin) {
    let mut wet = Skin::default();
    let mut light = Skin::default();
    for (i, n) in view.nodes.iter().enumerate() {
        if !n.live || !n.connected || !(n.front || n.source || n.flow) { continue; }
        let p = center(view, i);
        if n.source {
            if let Some((at, mat)) = contact(view, n.at) {
                feeding(&mut wet, p, at, mat);
            }
        }
        let Some(j) = n.parent.map(|v| v as usize) else { continue };
        if !view.nodes.get(j).is_some_and(|parent| parent.live && parent.connected) { continue; }
        let q = center(view, j);
        if n.front { fan(&mut wet, p, q, i); }
        if n.flow {
            let a = breadth(view, i);
            let b = breadth(view, j);
            let mid = if i < j { midpoint(p, q, i^j) } else { midpoint(q, p, i^j) };
            light.strand(&[(p+Vec3::Y*a*0.82, a*0.29),
                           (mid+Vec3::Y*(a+b)*0.43, (a+b)*0.154),
                           (q+Vec3::Y*b*0.82, b*0.29)], 5, GOLD, LIGHT);
        }
    }
    (wet, light)
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mycelium_strength_widens_a_live_path_and_dries_detached_links() {
        let mut previous = radius(1, true, false);
        let mut steps = 0;
        for n in 2..=u16::MAX {
            let r = radius(n, true, false);
            assert!(r >= previous && r < 1.82);
            if r > previous { steps += 1; }
            previous = r;
        }
        assert!(steps <= 15);
        assert!(radius(96, true, false)*2.0 < previous);
        let scout = radius(1, true, true);
        assert!(scout*3.0 < previous);
        assert_eq!(radius(u16::MAX, true, true), scout);
        assert!(radius(u16::MAX, false, false) < radius(1, true, false));
    }

    #[test]
    fn mycelium_front_fills_a_lobed_margin_and_keeps_its_local_support() {
        let mut skin = Skin::default();
        let q = Vec3::new(18.5, 3.34, 9.5);
        let p = q+Vec3::X;
        fan(&mut skin, p, q, 177);
        let xs: Vec<Vec3> = skin.xyz.iter().copied().map(Vec3::from).collect();
        assert!(xs.iter().any(|v| v.z > p.z+0.5));
        assert!(xs.iter().any(|v| v.z < p.z-0.5));
        assert!(xs.iter().any(|v| v.x > p.x+0.9));
        assert!(xs.len() <= 260);
        assert!(xs.iter().all(|v| v.is_finite() && v.distance(p) < 2.2));
        let prior = skin.xyz.len();
        fan(&mut skin, p, p, 101);
        assert_eq!(skin.xyz.len(), prior);
    }

    #[test]
    fn mycelium_contacts_follow_exposed_cardinal_faces_only() {
        let view = ColonyView {
            root: [0; 3], nodes: Vec::new(), cargo: Vec::new(), delivered: 0, mined: 0, tick: 0,
            attacks: Vec::new(), sources: vec![([11, 8, 10], 17), ([20, 10, 9], 19)],
        };
        assert_eq!(contact(&view, [10, 10, 10]), Some(([11, 8, 10], 17)));
        assert_eq!(contact(&view, [20, 10, 10]), Some(([20, 10, 9], 19)));
        assert_eq!(contact(&view, [10, 10, 9]), None);
        assert_eq!(contact(&view, [10, 11, 10]), None);
        assert!(patch(&view, 0).xyz.is_empty());
        let (wet, lit) = active(&view);
        assert!(wet.xyz.is_empty() && lit.xyz.is_empty());
    }
}
