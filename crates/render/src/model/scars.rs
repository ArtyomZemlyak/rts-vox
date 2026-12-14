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

impl Damage<'_> {
    pub fn was_solid(&self, at: [i32; 3]) -> bool {
        let v = &self.original.vol;
        let [x, y, z] = at.map(|a| a as usize);
        x < v.nx as usize && y < v.ny as usize && z < v.nz as usize && v.get(x, y, z)
    }
}

/// All triangles and finishes sharing a point get one displacement.
/// Equal work on a plate sinks it evenly. At edges, the face normals
/// vote for one inward direction instead of opening a crack.
pub(super) fn deform(outs: &mut [MeshBuf; FINISHES], starts: [usize; FINISHES], scale: f32) {
    let mut shared = BTreeMap::new();
    for (buf, start) in outs.iter().zip(starts) {
        for (span, depth) in &buf.scars {
            if *depth == 0. || span.start < start {
                continue;
            }
            for i in span.clone() {
                let key = buf.pos[i].map(f32::to_bits);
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
            if let Some((n, strength)) = shared.get(&p.map(f32::to_bits)) {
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
    for (span, depth) in &buf.scars {
        let c = match (dead, *depth > 0.) {
            (true, true) => 0.030 - depth * 0.02,
            (true, false) => 0.134,
            (false, true) => 0.135 - depth * 0.107,
            (false, false) => 0.103,
        };
        for col in &mut buf.col[span.clone()] {
            *col = if dead {
                [c, c * 0.91, c * 0.78, 1.]
            } else {
                [c * 0.87, c * 0.95, c, 1.]
            };
        }
    }
}
