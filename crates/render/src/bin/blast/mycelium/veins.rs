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

pub(super) fn tier(strength: u16) -> u16 {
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
    if scout { 0.59 } else { 0.60 + 0.081*tier(strength) as f32 }
}

fn breadth(view: &ColonyView, i: usize) -> f32 {
    let n = &view.nodes[i];
    let [x, _, z] = n.at;
    let swell = (x as f32*0.191 + z as f32*0.126).sin()
        * (x as f32*0.054 - z as f32*0.183).cos();
    let wave = (x as f32*0.41-z as f32*0.29).cos();
    radius(n.strength, n.connected, n.scout)*(1.+0.16*swell+0.047*wave)
}

fn pigment(view: &ColonyView, i: usize) -> Vec3 {
    let n = &view.nodes[i];
    if !n.connected { return BARK; }
    if n.scout {
        let [x, _, z] = n.at;
        let edge = (x as f32*0.213 - z as f32*0.105).cos();
        // A pale lemon back picks up the scene's light across the film.
        // Keep the amber keel and sap of working channels distinct.
        Vec3::new(1., 0.83, 0.065).lerp(Vec3::new(1., 0.99, 0.31), 0.51+0.37*edge)
    } else {
        Vec3::new(1., 0.73, 0.062).lerp(Vec3::new(0.97, 0.44, 0.023), tier(n.strength) as f32/15.)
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
    let wobble = 0.044/(1.+r*r);
    p + Vec3::new(wobble*c, 0.084 + 0.42*r, wobble*s)
}

pub(super) fn crown(view: &ColonyView, i: usize) -> Vec3 {
    let p = center(view, i);
    let r = breadth(view, i);
    let node = &view.nodes[i];
    if !node.connected { return p + Vec3::Y*(0.73*r); }
    // The visible packet must ride partly above a fully reinforced ridge.
    // Its XZ, material, route, timing and ownership still come from transport.
    let axis = flow_joint(view, i).map(|x| x.0).or_else(|| {
        let other = if node.flow {
            live_parent(view, i)
        } else {
            node.neighbours().iter().map(|&k| k as usize).find(|&k| {
                view.nodes.get(k).is_some_and(|n| n.flow) && live_parent(view, k) == Some(i)
            })
        }?;
        (center(view, other)-p).try_normalize()
    }).unwrap_or(Vec3::X);
    p + Vec3::Y*(form::sap_level(p, r, axis)+0.045*r)
}

#[cfg(test)]
fn range(view: &ColonyView, page: usize) -> std::ops::Range<usize> {
    page*PATCH..((page+1)*PATCH).min(view.nodes.len())
}

#[cfg(test)]
pub(super) fn signature(view: &ColonyView, page: usize) -> u64 {
    let mut h = DefaultHasher::new();
    for i in range(view, page) {
        let n = &view.nodes[i];
        if !n.live { continue; }
        (i, n.at, tier(n.strength), n.scout, n.source, n.connected, n.parent, n.neighbours().len()).hash(&mut h);
        if n.neighbours().len() > 2 { sheet_knot(view, i).hash(&mut h); }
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
    // The wet crest already follows the grade. A second step-sized lift
    // would separate a small pulse from the surface halfway up the ramp.
    let lift = 0.028;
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

#[cfg(test)]
pub(super) fn patch(view: &ColonyView, page: usize, plan: Option<&mut ray_proxy::Plan>) -> Skin {
    let mut skin = Skin::default();
    emit(view, range(view, page), &mut skin, plan);
    skin
}

// A folded junction needs both real triangles of a filled square.
// Only look up direct neighbours of the owner: a cut, recycled slot
// or newly paid route is already covered by canopy's one-hop dirty set.
fn filled_corner<'a>(i: u32, scout: impl Fn(u32) -> Option<(Cell, &'a [u32])>) -> bool {
    let Some(([x, y, z], links)) = scout(i) else { return false };
    if links.len() < 3 { return false; }
    for &d in links {
        let Some(([u, h, v], across)) = scout(d) else { continue };
        if h != y || u.abs_diff(x) != 1 || v.abs_diff(z) != 1 || !across.contains(&i) { continue; }
        let mut arms = 0;
        for &k in links {
            let Some((p, back)) = scout(k) else { continue };
            let arm = if p == [x, y, v] { 1 } else if p == [u, y, z] { 2 } else { continue };
            if back.contains(&i) && back.contains(&d) && across.contains(&k) {
                arms |= arm;
                if arms == 3 { return true; }
            }
        }
    }
    false
}

fn sheet_knot(view: &ColonyView, i: usize) -> bool {
    filled_corner(i as u32, |id| {
        let n = view.nodes.get(id as usize)?;
        (id != 0 && n.live && n.connected && n.scout && !n.source)
            .then(|| (n.at, n.neighbours()))
    })
}

// A slot owns its own bud and only edges whose other ID is greater.
// Each primitive closes over its own vertex range and local indices.
pub(super) fn emit(
    view: &ColonyView,
    slots: std::ops::Range<usize>,
    skin: &mut Skin,
    mut plan: Option<&mut ray_proxy::Plan>,
) {
    use ray_proxy::Piece;
    for i in slots {
        let node = &view.nodes[i];
        if !node.live { continue; }
        let p = center(view, i);
        let r = breadth(view, i);
        let color = pigment(view, i);
        let degree = node.neighbours().len();
        if degree != 2 {
            let w = if degree > 2 { 1.04*r } else { r.min(0.54) };
            let base = skin.xyz.len();
            if degree > 2 && sheet_knot(view, i) {
                skin.sheet_knot(p, w, color);
            } else {
                skin.bud(p, Vec3::Y*w*0.74, w, color, 6);
            }
            if let Some(plan) = plan.as_deref_mut() {
                plan.record(Piece::Bud, skin.xyz.len() - base);
            }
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
                // A transverse capillary has a thin sunlit back even when
                // the adjacent route is full. It follows one reciprocal
                // link, including over steps, without inventing a shortcut.
                let linked = node.connected && next.connected;
                let tint = if linked { Vec3::new(1., 0.79, 0.12) } else { UMBER };
                let w = if linked { r.min(r2).min(0.76)*0.53 } else { 0.062 };
                let base = skin.xyz.len();
                skin.strand(&[(p, w), (q, w*0.94)], 4, tint, tint*0.93);
                if let Some(plan) = plan.as_deref_mut() {
                    plan.record(Piece::Cross, skin.xyz.len() - base);
                }
                continue;
            }
            let dir = (q-p).normalize_or_zero();
            let left = joint(view, i, j);
            let right = joint(view, j, i).map(|axis| -axis);
            let u = if left.is_some() { p } else { p-dir*0.073 };
            let v = if right.is_some() { q } else { q+dir*0.073 };
            let b = pigment(view, j);
            let base = skin.xyz.len();
            skin.mantle_profile(
                [(u, r, color), (v, r2, b)],
                [left, right],
                [node.connected && node.scout, next.connected && next.scout],
            );
            if let Some(plan) = plan.as_deref_mut() {
                plan.record(Piece::mantle(left.is_none(), right.is_none()), skin.xyz.len() - base);
            }
        }
    }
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
            // A stale parent can keep its coordinates while the reciprocal
            // link disappears. That also opens a seam at the next ring.
            if n.flow { live_parent(view, i).hash(&mut h); }
            if n.source { contact(view, n.at).hash(&mut h); }
            // The wet margin samples the current ground and breathes only
            // with simulation time. Never invalidate the paged veins for it.
            if n.front { view.tick.hash(&mut h); }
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

const STEM: usize = 6;

// A parent pointer is a route hint. A physical link is also required,
// including on interpolated and regenerated views after a cut.
fn live_parent(view: &ColonyView, i: usize) -> Option<usize> {
    let n = view.nodes.get(i)?;
    let j = n.parent? as usize;
    let other = view.nodes.get(j)?;
    (n.live && n.connected && other.live && other.connected
        && n.neighbours().contains(&(j as u32))
        && other.neighbours().contains(&(i as u32))).then_some(j)
}

// Convex footprint of the current tip on its own level. A missing
// neighbour constrains just the side facing it. Separating planes keep
// the intervening triangles off a hole too, including diagonal corners.
struct Room {
    planes: [Vec3; 9],
    confined: bool,
    height: f32,
}

fn room(at: Cell, p: Vec3, available: impl Fn(Cell) -> bool) -> Room {
    let [x, y, z] = at;
    let mut limits = [f32::INFINITY; 9];
    for k in [1, 3, 5, 7] {
        limits[k] = 2.5; // outer edge of the same 5 by 5 support window
    }
    let mut confined = true;
    let mut blocked = [[false; 5]; 5];
    for dx in -2_i32..=2 {
        for dz in -2_i32..=2 {
            if dx == 0 && dz == 0 { continue; }
            if available([x+dx, y, z+dz]) {
                if dx.abs().max(dz.abs()) == 1 { confined = false; }
                continue;
            }
            if dx != 0 && dz != 0 {
                blocked[(dx+2) as usize][(dz+2) as usize] = true;
                continue;
            }
            let k = (4 + 3*dx.signum() + dz.signum()) as usize;
            limits[k] = limits[k].min((dx.abs()+dz.abs()) as f32-0.5);
        }
    }
    // The axial walls already exclude cells behind them. A second,
    // diagonal constraint there would suppress growth along a straight bank.
    for dx in [-2_i32, -1, 1, 2] {
        for dz in [-2_i32, -1, 1, 2] {
            if !blocked[(dx+2) as usize][(dz+2) as usize] { continue; }
            let (u, v) = (3*dx.signum(), dz.signum());
            let ax = dx.abs() as f32-0.5;
            let az = dz.abs() as f32-0.5;
            if ax >= limits[(4+u) as usize] || az >= limits[(4+v) as usize] { continue; }
            let k = (4+u+v) as usize;
            limits[k] = limits[k].min(ax+az);
        }
    }
    // The stalk may be curved within its voxel. Clip relative to the
    // actual crest, with a small inset even at large world coordinates.
    let offset = p-pos(at);
    let planes = std::array::from_fn(|k| {
        if !limits[k].is_finite() { return Vec3::ZERO; }
        let n = Vec3::new((k/3) as f32-1., 0., (k%3) as f32-1.);
        n/(limits[k]-0.05-n.dot(offset))
    });
    Room { planes, confined, height: offset.y }
}

impl Room {
    // Compress the outer fifth smoothly so a broad lobe retains relief
    // along a wall instead of flattening against a square clipping edge.
    fn scale(&self, ray: Vec3, rim: f32, width: f32) -> f32 {
        let extent = if self.confined { width.min(0.42/rim) } else { width };
        let fraction = self.planes.iter().map(|n| n.dot(ray)).fold(0., f32::max) * rim * extent;
        if fraction <= 0.8 { return extent; }
        let t = fraction-0.8;
        extent*(0.8+0.2*t/(0.2+t))/fraction
    }
}

fn fan(skin: &mut Skin, p: Vec3, q: Vec3, tick: u32, spread: f32, open: &Room, search: bool) {
    let Some(v) = (p-q).with_y(0.).try_normalize() else { return };
    // Stable fields in world space avoid re-rolling the lobes whenever
    // the advancing tip changes its simulation slot.
    let angle = p.x*0.127-p.z*0.113;
    let cycle = 2*sim_core::TICKS_PER_SECOND as u32;
    let wave = std::f32::consts::TAU*(tick%cycle) as f32/cycle as f32+angle;
    // Expand sideways on the same tip. No extension of the simulated
    // path, and no new collector, fork or link between nearby fronds.
    let side = v.cross(Vec3::Y);
    skin.margin(p, v, |ray, rim| {
        let lateral = ray.dot(side);
        let width = if search { spread*(1.+0.40*lateral*lateral) } else { spread };
        let scale = open.scale(ray, rim, width);
        // The broad unsupported lip of a searching lobe settles onto
        // this same floor. Leave the rolled underside just above it.
        let skirt = if search { (open.height-0.19).clamp(0., 0.22) } else { 0. };
        (scale, skirt*((rim*scale-0.72)/0.64).clamp(0., 1.))
    }, angle, wave);
}

fn fringe(skin: &mut Skin, view: &ColonyView, i: usize, free: impl Fn(Cell, &[usize]) -> bool) {
    let mut ids = [i; STEM];
    let mut len = 1;
    while len < STEM {
        let Some(j) = live_parent(view, ids[len-1]) else { break };
        ids[len] = j;
        len += 1;
        let node = &view.nodes[j];
        if !node.scout || node.neighbours().len() != 2 || node.front || node.source { break; }
    }
    if len < 2 { return; }
    let chain = &ids[..len];
    let mut stem = [(Vec3::ZERO, 0.); STEM];
    for (k, &id) in chain.iter().enumerate() {
        let t = 1.-k as f32/(len-1) as f32;
        let r = breadth(view, id);
        stem[k] = (center(view, id) + Vec3::Y*(0.57*r), r*(0.14+0.59*t*t));
    }
    skin.strand(&stem[..len], 6, LIGHT, GOLD);
    let p = center(view, i);
    let q = center(view, chain[1]);
    // Blend heading only. Every vertex of the trailing ridge above was
    // sampled on its own link, even on a staircase.
    let back = center(view, chain[(len-1).min(3)]);
    let heading = q.lerp(back, 0.38);
    let at = view.nodes[i].at;
    let open = room(at, p, |cell| free(cell, chain));
    let pulse = (p.x*0.115+p.z*0.16).sin();
    let node = &view.nodes[i];
    let search = node.scout && !node.flow && !node.source;
    let spread = if search { 1.06 + 0.10*pulse } else { 0.68 + 0.28*pulse };
    fan(skin, p, heading, view.tick, spread + 0.04*(len as f32/STEM as f32), &open, search);
}

// A pressure ridge passes through a node only if one live packet trail
// enters and another leaves it. Lateral links without flow do not cap it.
// A confluence or a fold is closed locally, never bridged across the turn.
fn flow_joint(view: &ColonyView, i: usize) -> Option<(Vec3, f32)> {
    let n = &view.nodes[i];
    if !n.flow { return None; }
    let parent = live_parent(view, i)?;
    let mut children = n.neighbours().iter().filter_map(|&id| {
        let k = id as usize;
        let other = view.nodes.get(k)?;
        (other.flow && other.parent == Some(i as u32) && live_parent(view, k) == Some(i)).then_some(k)
    });
    let child = children.next()?;
    if children.next().is_some() { return None; }
    let p = center(view, i);
    let a = p - center(view, child);
    let b = center(view, parent) - p;
    let axis = (a.try_normalize()? + b.try_normalize()?).try_normalize()?;
    let flat = axis.with_y(0.).try_normalize()?;
    let mut width = 0.62*breadth(view, i);
    for edge in [a.with_y(0.), b.with_y(0.)] {
        let length = edge.length();
        let cosine = flat.dot(edge.try_normalize()?);
        if cosine < 0.64 { return None; }
        // Keep the inside shoulder on its own half of the shorter link.
        let sine = (1.-cosine*cosine).max(0.).sqrt();
        if width*sine > 0.43*length {
            width = 0.43*length/sine;
        }
    }
    Some((axis, width))
}

pub(super) fn active(view: &ColonyView, supported: impl Fn(Cell) -> bool) -> (Skin, Skin) {
    let mut wet = Skin::default();
    let mut light = Skin::default();
    // Build at most once, only if there is a front. Membership queries
    // avoid a full colony scan for each tip. No iteration over the set.
    let mut occupied = None;
    for (i, n) in view.nodes.iter().enumerate() {
        if !n.live || !n.connected || !(n.front || n.source || n.flow) { continue; }
        let p = center(view, i);
        if n.source {
            if let Some((at, mat)) = contact(view, n.at) {
                feeding(&mut wet, p, at, mat);
            }
        }
        let Some(j) = live_parent(view, i) else { continue };
        let q = center(view, j);
        if n.front && supported(n.at) {
            let cells = occupied.get_or_insert_with(|| {
                // Recyclable slots retain their old coordinates. A severed
                // living island still occupies space; a dead slot does not.
                view.nodes.iter().filter(|n| n.live).map(|n| n.at)
                    .collect::<std::collections::HashSet<_>>()
            });
            fringe(&mut wet, view, i, |cell, chain| {
                (!cells.contains(&cell) || chain.iter().any(|&j| view.nodes[j].at == cell))
                    && supported(cell)
            });
        }
        if n.flow {
            let a = breadth(view, i);
            let b = breadth(view, j);
            light.sap([(p, a), (q, b)], [flow_joint(view, i), flow_joint(view, j)]);
        }
    }
    (wet, light)
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mycelium_sheet_knot_needs_both_live_triangles_on_one_level() {
        let cells = [[8,4,5], [7,4,5], [8,4,6], [7,4,6]];
        let links: [&[u32]; 4] = [&[3,1,2], &[0,3], &[3,0], &[2,0,1]];
        let check = |p: &[Cell], edges: &[&[u32]], skip| {
            filled_corner(0, |i| (i != skip).then(|| (p[i as usize], edges[i as usize])))
        };
        assert!(check(&cells, &links, u32::MAX));
        for i in 0..4 {
            // Unavailable includes a live anchor or a non-scout.
            assert!(!check(&cells, &links, i));
            let mut step = cells;
            step[i as usize][1] += 1;
            assert!(!check(&step, &links, u32::MAX));
            for &j in links[i as usize] {
                let mut broken = links;
                let keep: Vec<_> = links[i as usize].iter().copied().filter(|&k| k != j).collect();
                broken[i as usize] = &keep;
                assert!(!check(&cells, &broken, u32::MAX));
            }
        }
    }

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
        let open = room([19,3,9], p, |_| true);
        fan(&mut skin, p, q, 177, 1., &open, false);
        let xs: Vec<Vec3> = skin.xyz.iter().copied().map(Vec3::from).collect();
        assert!(xs.iter().any(|v| v.z > p.z+0.5));
        assert!(xs.iter().any(|v| v.z < p.z-0.5));
        assert!(xs.iter().any(|v| v.x > p.x+0.9));
        assert!(xs.len() <= 260);
        assert!(xs.iter().all(|v| v.is_finite() && v.distance(p) < 2.2));
        let prior = skin.xyz.len();
        fan(&mut skin, p, p, 101, 1., &open, false);
        assert_eq!(skin.xyz.len(), prior);
    }


    #[test]
    fn mycelium_search_margin_clips_only_the_blocked_half_and_keeps_its_budget() {
        for x in [4, 16_000] {
            let at = [x, 41, 8];
            let p = pos(at) + Vec3::new(0.24, 0.34, -0.11);
            let open = room(at, p, |[i,_,k]| i <= x && (i != x-1 || k != 9));
            let mut skin = Skin::default();
            // The previous link is one step up. The fan is horizontal
            // on this support, never a ramp across the missing column.
            fan(&mut skin, p, p+Vec3::X+Vec3::Y, 9, 1.12, &open, true);
            assert_eq!(skin.xyz.len(), 152);
            assert_eq!(skin.indices.len(), 3*300);
            let vertices = skin.xyz.iter().copied().map(Vec3::from);
            assert!(vertices.clone().any(|v| v.x < p.x-1.25));
            for v in vertices {
                let d = v-pos(at);
                assert!(v.is_finite() && d.y > 0.);
                assert!(d.x < 0.5 && d.x > -2.5 && d.z.abs() < 2.5);
                // Whole triangles, including the space between samples,
                // remain on the safe side of this diagonal hole.
                assert!(d.z-d.x < 1.);
            }
            assert!(skin.normals.iter().all(|v| Vec3::from(*v).is_normalized()));
        }
    }

    #[test]
    fn mycelium_search_margin_widens_across_a_dry_edge_not_along_the_path() {
        let at = [3, 4, 6];
        let p = pos(at)+Vec3::Y*0.34;
        let supported = room(at, p, |[x,_,_]| x >= 3);
        let mut skin = Skin::default();
        fan(&mut skin, p, p-Vec3::X, 15, 1.08, &supported, true);
        let positions = skin.xyz.iter().map(|&v| Vec3::from(v)-p);
        assert!(positions.clone().all(|v| v.x > -0.5 && v.x <= 2.23));
        assert!(positions.clone().any(|v| v.z > 1.7));
        assert!(positions.clone().any(|v| v.z < -1.7));
        assert!(positions.clone().any(|v| v.x > 1.25));
    }

    #[test]
    fn mycelium_margin_stays_off_holes_and_stops_at_missing_edges() {
        use sim_core::blast::mycelium::{Config, Network};
        struct Field;
        impl voxel::Generator for Field {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                match (x,y,z) {
                    (28,3,12) => 17,
                    (_,0..=3,_) => 2,
                    _ => 0,
                }
            }
        }
        let site = voxel::World::new(32, 32, 32, 128, Box::new(Field));
        let root = [12,4,12];
        let mut net = Network::new(root, Config {
            max_nodes: 64, search_budget: 240, growth_budget: 9, hops_per_tick: 1,
            packet_limit: 4, reinforcement: 96, decay: 1,
        }).unwrap();
        for _ in 0..8 {
            net.grow(&site, &[[28,3,12]]);
            if net.nodes().len() > STEM { break; }
        }
        assert!(net.nodes().len() > STEM);
        let mut view = ColonyView {
            root, nodes: net.nodes().to_vec(), cargo: vec![], delivered: 0,
            mined: 0, tick: 17, attacks: vec![], sources: vec![],
        };
        for n in &mut view.nodes {
            n.front = false;
            n.scout = true;
            n.strength = 1;
        }
        let i = view.nodes.len()-1;
        view.nodes[i].front = true;
        let p = center(&view, i);
        let [x,y,z] = view.nodes[i].at;
        let extent = |k| {
            let open = room([x,y,z], p, |c| c != [x+k,y,z]);
            1.9*open.scale(Vec3::X, 1.9, 1.)
        };
        assert_eq!(extent(3), 1.9);
        assert!(extent(2) < 1.55 && extent(2) > extent(1));
        assert!(extent(1) < 0.55);
        let key = signature(&view, 0);
        let wet_key = active_signature(&view);
        let (wet, lit) = active(&view, |_| true);
        assert!(lit.xyz.is_empty());
        assert_eq!(wet.xyz.len(), 152+6*STEM+2);
        assert_eq!(wet.xyz, active(&view, |_| true).0.xyz);
        assert!(active(&view, |_| false).0.xyz.is_empty());
        // A recycled coordinate on an open floor cannot fold the fan.
        // A neighbouring live island or a hole still clips it.
        let mut old = view.nodes[i].clone();
        old.at = [x+1, y, z];
        old.front = false;
        old.source = false;
        old.flow = false;
        old.parent = None;
        old.live = false;
        old.connected = false;
        view.nodes.push(old);
        assert_eq!(active(&view, |_| true).0.xyz, wet.xyz);
        let hole = active(&view, |c| c != [x+1,y,z]).0;
        assert_ne!(hole.xyz, wet.xyz);
        view.nodes.last_mut().unwrap().live = true;
        assert_eq!(active(&view, |_| true).0.xyz, hole.xyz);
        view.nodes.pop();
        let narrow = active(&view, |cell| cell == [x,y,z]).0;
        assert_eq!(narrow.xyz.len(), wet.xyz.len());
        assert!(narrow.xyz.iter().rev().take(152).all(|&v| {
            (Vec3::from(v)-p).with_y(0.).length() < 0.45
        }));
        view.tick += 1;
        assert_eq!(signature(&view, 0), key);
        assert_ne!(active_signature(&view), wet_key);
        let moving = active(&view, |_| true).0;
        assert_ne!(moving.xyz, wet.xyz);
        assert!(moving.xyz.iter().zip(wet.xyz).all(|(&a,b)| {
            Vec3::from(a).distance(Vec3::from(b)) < 0.06
        }));
        // A stale or rerouted parent without a physical edge is never a
        // licence to smear the glowing back across a missing stretch.
        view.nodes[i].parent = Some(0);
        view.nodes[i].flow = true;
        let (wet, lit) = active(&view, |_| true);
        assert!(wet.xyz.is_empty() && lit.xyz.is_empty());
    }

    #[test]
    fn mycelium_sap_only_follows_current_reciprocal_packet_hops() {
        use sim_core::blast::mycelium::{Config, Network};
        struct Floor;
        impl voxel::Generator for Floor {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                if [x,y,z] == [28,3,12] { 17 } else if y < 4 { 2 } else { 0 }
            }
        }
        let world = voxel::World::new(32, 32, 32, 128, Box::new(Floor));
        let root = [12,4,12];
        let mut net = Network::new(root, Config {
            max_nodes: 64, search_budget: 240, growth_budget: 9, hops_per_tick: 2,
            packet_limit: 4, reinforcement: 96, decay: 1,
        }).unwrap();
        for _ in 0..8 {
            net.grow(&world, &[[28,3,12]]);
            if net.nodes().len() > STEM { break; }
        }
        let mut view = ColonyView {
            root, nodes: net.nodes().to_vec(), cargo: vec![], sources: vec![],
            delivered: 0, mined: 0, tick: 8, attacks: vec![],
        };
        for n in &mut view.nodes {
            n.flow = false;
            n.front = false;
            n.source = false;
            n.scout = false;
            n.strength = u16::MAX;
        }
        let a = view.nodes.len()-1;
        let b = live_parent(&view, a).unwrap();
        let c = live_parent(&view, b).unwrap();
        // Strength alone records the past, never an active pulse.
        assert!(active(&view, |_| true).1.xyz.is_empty());
        view.nodes[a].flow = true;
        view.nodes[b].flow = true;
        let key = active_signature(&view);
        let lit = active(&view, |_| true).1;
        assert_eq!(lit.xyz.len(), 30);
        let level = crown(&view, b);
        let crest = lit.xyz.iter().filter(|p| {
            p[0] == level.x && p[2] == level.z
        }).map(|p| p[1]).fold(f32::NEG_INFINITY, f32::max);
        // The 0.11 dm droplet bias and its small phase variation come
        // from transport::Pulse. Its centre stays near the surface.
        assert!((level.y+0.11-crest).abs() < 0.17);
        assert_eq!(active(&view, |_| false).1.xyz, lit.xyz);
        view.tick += 1;
        assert_eq!(active_signature(&view), key);
        view.nodes[c].connected = false;
        assert_ne!(active_signature(&view), key);
        assert_eq!(active(&view, |_| true).1.xyz.len(), 16);
        view.nodes[b].connected = false;
        assert!(active(&view, |_| true).1.xyz.is_empty());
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
        assert!(patch(&view, 0, None).xyz.is_empty());
        let (wet, lit) = active(&view, |_| true);
        assert!(wet.xyz.is_empty() && lit.xyz.is_empty());
    }
}
