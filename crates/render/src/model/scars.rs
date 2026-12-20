//! A bevel emits triangles, including small slivers whose vertices can
//! lie across cell boundaries. Capture their owner at emission, before
//! the piston taper, transforms or weathering.
use super::{MeshBuf, UnitBody, Vec3};
use crate::look::FINISHES;
use std::collections::BTreeMap;

pub(super) struct Damage<'a> {
    pub original: &'a UnitBody,
    pub dent: &'a dyn Fn([u8; 3]) -> f32,
}

/// Adjacent cells across the yaw bearing move independently. Exposing
/// the other side while drawing just one layer is never a fracture.
pub(super) fn same_frame(a: u8, b: u8, split: u8) -> bool {
    (a < split) == (b < split)
}

impl Damage<'_> {
    pub fn was_solid(&self, from_y: u8, at: [i32; 3]) -> bool {
        let v = &self.original.vol;
        let [x, y, z] = at.map(|a| a as usize);
        x < v.nx as usize && y < v.ny as usize && z < v.nz as usize
            && same_frame(from_y, y as u8, self.original.turret_y) && v.get(x, y, z)
    }
}

/// All triangles and finishes sharing a point get one displacement.
/// Equal work on a plate sinks it evenly. At edges, the face normals
/// vote for one inward direction instead of opening a crack.
pub(super) fn deform(outs: &mut [MeshBuf; FINISHES], starts: [usize; FINISHES], scale: f32) {
    // Signed zero is the same point on either side of a pivot plane.
    let key_of = |p: [f32; 3]| p.map(|v| if v == 0. { 0 } else { v.to_bits() });
    let mut shared = BTreeMap::new();
    for (buf, start) in outs.iter().zip(starts) {
        for (span, depth) in &buf.scars {
            if *depth == 0. || span.start < start {
                continue;
            }
            for i in span.clone() {
                let key = key_of(buf.pos[i]);
                let (n, strength) = shared.entry(key).or_insert((Vec3::ZERO, 0.0_f32));
                *n += Vec3::from(buf.nrm[i]);
                *strength = strength.max(*depth);
            }
        }
    }
    if shared.is_empty() {
        return;
    }
    for (buf, start) in outs.iter_mut().zip(starts) {
        let mut changed = false;
        for p in &mut buf.pos[start..] {
            if let Some((n, strength)) = shared.get(&key_of(*p)) {
                let delta = n.normalize_or_zero() * (0.055 * scale * strength);
                *p = (Vec3::from(*p) - delta).to_array();
                changed = true;
            }
        }
        if changed {
            super::update_shaped_normals(buf, start);
        }
    }
}

/// Keep exposed metal distinguishable from the soot on a cold wreck.
pub fn finish_damage(buf: &mut MeshBuf, dead: bool) {
    // A cut face may also belong to a dented cell. Colour the cell first
    // and leave its exposed cross-section readable at every depth.
    for cut in [false, true] {
        for (span, depth) in &buf.scars {
            if (*depth == 0.) != cut { continue; }
            let c = match (dead, cut) {
                (true, false) => 0.030 - depth * 0.02,
                (true, true) => 0.134,
                (false, false) => 0.135 - depth * 0.107,
                (false, true) => 0.103,
            };
            // Use the physical UV origin of a cut quad, after soot and paint
            // have been applied. This survives transforms and repeat finishing.
            let c = if cut && span.len() == 4 && buf.uv.len() >= span.end {
                let [u, v] = buf.uv[span.start];
                let grain = ((u * 137. + v * 251.).sin() * 157.).fract();
                c * (1. + 0.14 * grain)
            } else {
                c
            };
            for col in &mut buf.col[span.clone()] {
                if dead {
                    *col = [c, c * 0.91, c * 0.78, 1.];
                } else {
                    let wear = if cut { 1. } else { (depth * 4.).min(1.) };
                    for (dst, target) in col[..3].iter_mut().zip([c * 0.87, c * 0.95, c]) {
                        *dst += (target - *dst) * wear;
                    }
                }
            }
        }
    }
}

#[test]
fn small_dents_keep_paint_and_cuts_win_on_the_same_cell() {
    let mut mesh = MeshBuf::default();
    mesh.col = vec![[0.8, 0.4, 0.1, 1.]; 2];
    mesh.scars = vec![(1..2, 0.), (0..2, 0.001)];
    finish_damage(&mut mesh, false);
    assert!((0.79..0.8).contains(&mesh.col[0][0]));
    assert!((mesh.col[1][2] - 0.103).abs() < 1e-6);
    finish_damage(&mut mesh, true);
    assert_eq!(mesh.col[1][0], 0.134);
}
