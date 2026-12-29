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

fn radius(strength: u16, linked: bool) -> f32 {
    if linked { 0.188 + 0.017*tier(strength) as f32 } else { 0.075 }
}

pub(super) fn center(view: &ColonyView, i: usize) -> Vec3 {
    let n = &view.nodes[i];
    let (s, c) = phase(i).sin_cos();
    let r = radius(n.strength, n.connected);
    pos(n.at) + Vec3::new(0.083*c, 0.075 + 0.56*r, 0.083*s)
}

fn range(view: &ColonyView, page: usize) -> std::ops::Range<usize> {
    page*PATCH..((page+1)*PATCH).min(view.nodes.len())
}

pub(super) fn signature(view: &ColonyView, page: usize) -> u64 {
    let mut h = DefaultHasher::new();
    for i in range(view, page) {
        let n = &view.nodes[i];
        if !n.live { continue; }
        (i, n.at, tier(n.strength), n.connected, n.parent, n.neighbours().len()).hash(&mut h);
        for &next in n.neighbours() {
            let j = next as usize;
            if let Some(t) = view.nodes.get(j) {
                (j, t.at, t.live, tier(t.strength), t.connected, t.parent).hash(&mut h);
                if t.neighbours().len() == 2 {
                    for &id in t.neighbours() {
                        if let Some(adj) = view.nodes.get(id as usize) {
                            (id, adj.at, adj.parent, adj.live, tier(adj.strength)).hash(&mut h);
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
    let incoming = (p-center(view, other as usize)).try_normalize()?;
    let outgoing = (center(view, toward)-p).try_normalize()?;
    if incoming.dot(outgoing) < -0.32 { return None; }
    (incoming+outgoing).try_normalize()
}

pub(super) fn patch(view: &ColonyView, page: usize) -> Skin {
    let mut skin = Skin::default();
    for i in range(view, page) {
        let node = &view.nodes[i];
        if !node.live { continue; }
        let p = center(view, i);
        let r = radius(node.strength, node.connected);
        let tier_i = tier(node.strength);
        let color = if node.connected { IVORY.lerp(HONEY, 0.044*tier_i as f32) } else { BARK };
        let degree = node.neighbours().len();
        if degree != 2 {
            let w = if degree > 2 { 1.22*r } else { r };
            skin.bud(p, Vec3::Y*w*0.94, w, color, 6);
        }
        for &id in node.neighbours() {
            let j = id as usize;
            // One strip per undirected link, no artificial bridge after a cut.
            if j <= i { continue; }
            let Some(next) = view.nodes.get(j).filter(|n| n.live) else { continue };
            let q = center(view, j);
            let r2 = radius(next.strength, next.connected);
            let main = node.parent == Some(id) || next.parent == Some(i as u32);
            let dir = (q-p).normalize_or_zero();
            if !main {
                let tint = if node.connected { HONEY.lerp(IVORY, 0.28) } else { UMBER };
                let w = (r+r2)*0.205;
                skin.strand(&[(p, w), (q, w*0.9)], 4, tint, tint*0.81);
                continue;
            }
            let t = midpoint(p, q, i^j);
            let width = (r+r2)*0.51;
            let b = IVORY.lerp(HONEY, 0.044*tier(next.strength) as f32);
            let left = joint(view, i, j);
            let right = joint(view, j, i).map(|axis| -axis);
            let u = if left.is_some() { p } else { p-dir*r*0.28 };
            let v = if right.is_some() { q } else { q+dir*r2*0.28 };
            skin.sweep(&[(u, r), (t, width), (v, r2)], 6, color, b, [left, right]);
            if tier_i >= 4 || (i+j)%4 == 0 {
                let v = dir.cross(Vec3::Y).normalize_or_zero();
                // A meandering companion fibril hugs the outer cuticle.
                skin.strand(&[
                    (p+Vec3::Y*r*0.87, r*0.18),
                    (t+(v*0.69+Vec3::Y*0.72)*width, width*0.135),
                    (q+Vec3::Y*r2*0.86, r2*0.16),
                ], 4, LIGHT, GOLD);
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
            (i, n.at, tier(n.strength), n.front, n.source, n.flow, n.parent).hash(&mut h);
            if let Some(p) = n.parent.and_then(|j| view.nodes.get(j as usize)) {
                (p.at, p.live, p.connected, tier(p.strength)).hash(&mut h);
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
        if n.front {
            let v = (p-q).with_y(0.).normalize_or_zero();
            let side = v.cross(Vec3::Y);
            for finger in -2..=2 {
                let d = finger as f32;
                let tip = p + v*(0.77-0.19*d.abs()) + side*(0.33*d);
                let fork = p.lerp(tip, 0.58)+Vec3::Y*0.09;
                wet.strand(&[(p, 0.12), (fork, 0.064), (tip, 0.029)], 5, GOLD, IVORY);
                wet.bud(tip, v*0.104, 0.057, IVORY, 5);
            }
        }
        if n.flow {
            let a = radius(n.strength, true);
            let b = radius(view.nodes[j].strength, true);
            let mid = if i < j { midpoint(p, q, i^j) } else { midpoint(q, p, i^j) };
            light.strand(&[(p+Vec3::Y*a*0.88, a*0.23),
                           (mid+Vec3::Y*(a+b)*0.49, (a+b)*0.12),
                           (q+Vec3::Y*b*0.88, b*0.23)], 5, GOLD, LIGHT);
        }
    }
    (wet, light)
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mycelium_strength_widens_a_live_path_and_dries_detached_links() {
        let mut previous = radius(1, true);
        let mut steps = 0;
        for n in 2..=u16::MAX {
            let r = radius(n, true);
            assert!(r >= previous && r < 0.45);
            if r > previous { steps += 1; }
            previous = r;
        }
        assert!(steps <= 15);
        assert!(radius(96, true)*1.6 < previous);
        assert!(radius(u16::MAX, false) < radius(1, true));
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
