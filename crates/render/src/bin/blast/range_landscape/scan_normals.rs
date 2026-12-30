//! Reconcile the scan's split shading normals with the triangles left
//! after simplification and wall shaping. Run once on unindexed WKM3,
//! before index_rock_mesh regenerates MikkTSpace for both LODs.
use super::{pack, Mesh, Vec3};
use bevy::mesh::VertexAttributeValues;
use std::collections::BTreeMap;

type Key = [u32; 6];

fn corner(p: [f32; 3], n: [f32; 3]) -> Key {
    // Rejoin UV chart copies only. An authored crease has two normals
    // at one position and must retain two independent fans.
    [p[0], p[1], p[2], n[0], n[1], n[2]].map(f32::to_bits)
}

fn fitted(p: &[[f32; 3]], n: &[[f32; 3]]) -> Vec<[f32; 3]> {
    assert_eq!(p.len(), n.len());
    assert_eq!(p.len() % 3, 0);
    let mut fans = BTreeMap::<Key, (Vec3, f32)>::new();
    for i in (0..p.len()).step_by(3) {
        let [a, b, c] = [i, i + 1, i + 2].map(|j| Vec3::from_array(p[j]));
        let cross = (b - a).cross(c - a);
        // Square-root area suppresses skinny triangles without letting
        // one broad simplified facet erase all of its neighbours.
        let weight = cross.length().sqrt();
        if weight < 1e-6 {
            continue;
        }
        for j in i..i + 3 {
            let (sum, total) = fans.entry(corner(p[j], n[j])).or_default();
            *sum += cross / weight;
            *total += weight;
        }
    }
    p.iter()
        .zip(n)
        .map(|(&point, &old)| {
            let Some(&(sum, total)) = fans.get(&corner(point, old)) else {
                return old;
            };
            // A collapsed fold can have almost opposite incident normals.
            if sum.length() <= 0.25 * total {
                return old;
            }
            let target = sum.normalize();
            let original = Vec3::from_array(old);
            let error = 1. - target.dot(original);
            if error <= 0.005 {
                return old;
            }
            let t = ((error - 0.005) / 0.225).min(1.);
            let blend = 0.94 * t * t * (3. - 2. * t);
            original.lerp(target, blend).normalize().to_array()
        })
        .collect()
}

fn attributes(mesh: &Mesh) -> (&[[f32; 3]], &[[f32; 3]]) {
    let (Some(VertexAttributeValues::Float32x3(p)), Some(VertexAttributeValues::Float32x3(n))) = (
        mesh.attribute(Mesh::ATTRIBUTE_POSITION),
        mesh.attribute(Mesh::ATTRIBUTE_NORMAL),
    ) else {
        panic!("missing rock scan geometry");
    };
    (p, n)
}

pub(super) fn prepare(entries: &mut pack::Library) {
    for entry in entries.values_mut() {
        let mesh = &mut entry.mesh;
        assert!(mesh.indices().is_none(), "expected WKM3 triangle lists");
        let (positions, normals) = attributes(mesh);
        let next = fitted(positions, normals);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, next);
    }
}

#[cfg(test)]
mod tests {
    use super::super::{instancing, strata, wall, DIFFUSE, STONE};
    use super::*;

    fn error(mesh: &Mesh) -> f32 {
        let (p, n) = attributes(mesh);
        let mut error = 0.;
        for i in (0..p.len()).step_by(3) {
            let [a, b, c] = [i, i + 1, i + 2].map(|j| Vec3::from_array(p[j]));
            let [u, v, w] = [i, i + 1, i + 2].map(|j| Vec3::from_array(n[j]));
            let cross = (b - a).cross(c - a);
            error += cross.length() - cross.dot((u + v + w).normalize_or_zero());
        }
        error
    }

    #[test]
    fn scan_normals_follow_all_real_lods_and_keep_geometry_and_tangents() {
        let mut source = pack::decode(STONE).unwrap();
        wall::shape(&mut source);
        strata::tint(&mut source, DIFFUSE);
        let mut output = pack::decode(STONE).unwrap();
        wall::shape(&mut output);
        strata::tint(&mut output, DIFFUSE);
        prepare(&mut output);
        assert_eq!(output.len(), 9);
        for (name, entry) in output {
            let old = &source[&name].mesh;
            let next = entry.mesh;
            let (p, n) = attributes(&next);
            assert_eq!(p, attributes(old).0);
            assert!(n.iter().all(|&v| Vec3::from_array(v).is_normalized()));
            let before = error(old);
            let after = error(&next);
            assert!(after < before * 0.90, "{name} {before} -> {after}");
            let indexed = instancing::index_rock_mesh(next);
            instancing::assert_valid_indexed_tangent_space(&indexed);
        }
    }

    #[test]
    fn scan_normals_share_uv_copies_preserve_splits_and_ignore_opposite_fans() {
        let [o, x, y, z] = [Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z];
        let p = [o, x, y, o, y, z, o, z, x].map(|v| v.to_array());
        let mut n = [z.to_array(); 9];
        n[6] = y.to_array();
        let out = fitted(&p, &n);
        assert_eq!(out[0], out[3]);
        assert!(out[0][0] > 0.5 && out[0][2] > 0.5);
        assert_eq!(out[6], n[6]);

        let folded = [o, x, y, o, y, x, o, o, o].map(|v| v.to_array());
        let flat = [x.to_array(); 9];
        assert_eq!(fitted(&folded, &flat), flat.to_vec());
    }
}
