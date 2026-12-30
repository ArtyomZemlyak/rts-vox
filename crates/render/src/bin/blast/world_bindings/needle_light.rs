//! Project each shared crown's finest boughs into a small local volume.
//! Its sky and porosity survive a change of LOD. No per-tree volume,
//! instance data, frame-time neighbourhood queries or extra draw calls.
use super::{pack, CONIFERS};
use bevy::{
    mesh::{Indices, VertexAttributeValues as Values},
    prelude::{Mesh, Vec3},
};
use std::collections::BTreeMap;

const SIDE: usize = 19;
const ROWS: usize = 23;
const PLANE: usize = SIDE * SIDE;
const CELLS: usize = PLANE * ROWS;

// 12 cells across the nominal diameter, 20 over the height of the tree.
// Leave room for overhanging veteran limbs and exposed edge specimens.
fn stencil(p: Vec3) -> [(usize, f32); 8] {
    let at = (p * Vec3::new(12., 20., 12.) + Vec3::new(9., 1., 9.))
        .clamp(Vec3::ZERO, Vec3::new(17.999, 21.999, 17.999));
    let i = at.floor();
    let base = i.x as usize + i.z as usize * SIDE + i.y as usize * PLANE;
    let f = at - i;
    let g = Vec3::ONE - f;
    std::array::from_fn(|k| {
        let x = k & 1;
        let z = (k >> 1) & 1;
        let y = k >> 2;
        (
            base + x + SIDE * z + PLANE * y,
            [g.x, f.x][x] * [g.z, f.z][z] * [g.y, f.y][y],
        )
    })
}

struct Crown {
    sky: Vec<f32>,
    open: Vec<f32>,
}

impl Crown {
    fn bake(mesh: &Mesh) -> Option<Self> {
        let Values::Float32x3(p) = mesh.attribute(Mesh::ATTRIBUTE_POSITION)? else {
            return None;
        };
        let Values::Float32x2(uv) = mesh.attribute(Mesh::ATTRIBUTE_UV_0)? else {
            return None;
        };
        if mesh.indices().is_some() || p.is_empty() || p.len() != uv.len() {
            return None;
        }
        let coverage = super::tree_preview::needle_coverage();
        let mut density = vec![0.0_f32; CELLS];
        for (tri, chart) in p.chunks_exact(3).zip(uv.chunks_exact(3)) {
            // Fraction above the actual 0.42 cutoff on the 2x2 source
            // atlas, including the sparse deadwood tile at bottom right.
            let [u, v] = chart[0];
            let island = usize::from(u >= 0.5) + 2 * usize::from(v >= 0.5);
            let cover = coverage[island];
            let [a, b, c] = [0, 1, 2].map(|i| Vec3::from_array(tri[i]));
            let scale = Vec3::new(12., 20., 12.);
            let area = ((b - a) * scale).cross((c - a) * scale).length() * 0.5;
            // Three interior quadrature points. Average projected area
            // over a hemisphere is half of a sheet's two-sided area.
            for corner in [a, b, c] {
                let sample = (a + b + c) * (1. / 6.) + corner * 0.5;
                for (index, weight) in stencil(sample) {
                    density[index] += weight * area * (cover / 6.);
                }
            }
        }
        let open: Vec<_> = density.into_iter().map(|d| (-d).exp()).collect();
        let mut sky = vec![1.; CELLS];
        // Downward diffuse sweep. Light can enter through the top or
        // wrap around a local gap. Leave the outer boundary open to sky.
        for y in (0..ROWS - 1).rev() {
            for z in 1..SIDE - 1 {
                for x in 1..SIDE - 1 {
                    let i = x + z * SIDE + y * PLANE;
                    let j = i + PLANE;
                    let ray = |k: usize| sky[k] * open[k];
                    let value = 0.4 * ray(j)
                        + 0.15 * (ray(j - 1) + ray(j + 1) + ray(j - SIDE) + ray(j + SIDE));
                    sky[i] = value;
                }
            }
        }
        Some(Self { sky, open })
    }

    fn sample(&self, p: [f32; 3]) -> [f32; 2] {
        let (mut sky, mut open) = (0., 0.);
        for (i, w) in stencil(Vec3::from_array(p)) {
            sky += w * self.sky[i];
            open += w * self.open[i];
        }
        // Negative second component is reserved for unlightmapped needles.
        [sky.clamp(0., 1.), -1. - open.clamp(0., 1.)]
    }

    fn publish(&self, mesh: &mut Mesh) {
        let Some(Values::Float32x3(p)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION) else {
            return;
        };
        let Some(Values::Float32x3(n)) = mesh.attribute(Mesh::ATTRIBUTE_NORMAL) else {
            return;
        };
        let Some(Values::Float32x4(t)) = mesh.attribute(Mesh::ATTRIBUTE_TANGENT) else {
            return;
        };
        let Some(Values::Float32x2(uv)) = mesh.attribute(Mesh::ATTRIBUTE_UV_0) else {
            return;
        };
        let Some(Values::Float32x4(c)) = mesh.attribute(Mesh::ATTRIBUTE_COLOR) else {
            return;
        };
        if p.len() > u16::MAX as usize
            || mesh.indices().is_some()
            || mesh.attribute(Mesh::ATTRIBUTE_UV_1).is_some()
            || [n.len(), t.len(), uv.len(), c.len()]
                .iter()
                .any(|&len| len != p.len())
        {
            return;
        }
        // WKM3 repeats every corner. Remove only unsampled tangents on
        // normal-map-free cutouts. Keep UV seams, tint, handedness and
        // authored folds. A small normal mismatch at a shared corner is
        // inherent in the per-face spray baker (abs(face_normal.y)).
        let mut first = BTreeMap::new();
        let mut pos = Vec::new();
        let mut norms: Vec<[f32; 3]> = Vec::new();
        let mut tex = Vec::new();
        let mut light = Vec::new();
        let mut color = Vec::new();
        let mut indices = Vec::with_capacity(p.len());
        for i in 0..p.len() {
            let key = (
                p[i].map(f32::to_bits),
                uv[i].map(f32::to_bits),
                c[i].map(f32::to_bits),
                t[i][3].to_bits(),
            );
            let candidate = *first.entry(key).or_insert(pos.len());
            if candidate < pos.len()
                && Vec3::from_array(norms[candidate]).dot(Vec3::from_array(n[i])) >= 0.9995
            {
                indices.push(candidate as u16);
                continue;
            }
            indices.push(pos.len() as u16);
            pos.push(p[i]);
            norms.push(n[i]);
            tex.push(uv[i]);
            light.push(self.sample(p[i]));
            color.push(c[i]);
        }
        mesh.remove_attribute(Mesh::ATTRIBUTE_TANGENT);
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, pos);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, norms);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, tex);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, light);
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, color);
        mesh.insert_indices(Indices::U16(indices));
    }
}

/// Called after counting the original triangle soup for the LOD budget.
/// The stem, solid limbs, debris, shrubs and broadleaf trees remain intact.
pub(super) fn prepare(library: &mut pack::Library) {
    for tree in &CONIFERS {
        let Some(field) = library
            .get(tree.crown[0])
            .and_then(|e| Crown::bake(&e.mesh))
        else {
            continue;
        };
        for name in tree.crown {
            let Some(entry) = library.get_mut(name) else {
                continue;
            };
            if entry.material.normal_map_texture.is_none() {
                field.publish(&mut entry.mesh);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn family() -> pack::Library {
        let bytes =
            include_bytes!("../../../../../../data/asset-studio/world/range-industrial.bin");
        let names = CONIFERS[..6]
            .iter()
            .flat_map(|tree| tree.crown.into_iter().chain([tree.limbs]))
            .collect::<Vec<_>>();
        pack::decode_builtin_subset(bytes, &names).unwrap()
    }

    #[test]
    fn needle_light_keeps_triangles_folds_uv_winding_tint_and_solid_limbs() {
        let mut lib = family();
        let meshes: BTreeMap<_, _> = lib
            .iter()
            .map(|(k, e)| (k.clone(), e.mesh.clone()))
            .collect();
        prepare(&mut lib);
        let mut sizes = [0_usize; 2];
        for tree in &CONIFERS[..6] {
            let solid = &lib[tree.limbs].mesh;
            assert!(solid.indices().is_none());
            assert!(solid.attribute(Mesh::ATTRIBUTE_UV_1).is_none());
            assert!(solid.attribute(Mesh::ATTRIBUTE_TANGENT).is_some());
            let field = Crown::bake(&meshes[tree.crown[0]]).unwrap();
            for name in tree.crown {
                let mesh = &lib[name].mesh;
                let old = &meshes[name];
                let Some(Indices::U16(ix)) = mesh.indices() else {
                    panic!("{name}")
                };
                assert_eq!(ix.len(), old.count_vertices());
                assert!(mesh.attribute(Mesh::ATTRIBUTE_TANGENT).is_none());
                sizes[0] += old.get_vertex_size() as usize * old.count_vertices();
                sizes[1] += mesh.get_vertex_size() as usize * mesh.count_vertices() + 2 * ix.len();
                let Some(Values::Float32x3(p)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION) else {
                    panic!()
                };
                let Some(Values::Float32x3(n)) = mesh.attribute(Mesh::ATTRIBUTE_NORMAL) else {
                    panic!()
                };
                let Some(Values::Float32x2(uv)) = mesh.attribute(Mesh::ATTRIBUTE_UV_0) else {
                    panic!()
                };
                let Some(Values::Float32x4(color)) = mesh.attribute(Mesh::ATTRIBUTE_COLOR) else {
                    panic!()
                };
                let Some(Values::Float32x2(light)) = mesh.attribute(Mesh::ATTRIBUTE_UV_1) else {
                    panic!()
                };
                let Some(Values::Float32x3(op)) = old.attribute(Mesh::ATTRIBUTE_POSITION) else {
                    panic!()
                };
                let Some(Values::Float32x3(on)) = old.attribute(Mesh::ATTRIBUTE_NORMAL) else {
                    panic!()
                };
                let Some(Values::Float32x2(ouv)) = old.attribute(Mesh::ATTRIBUTE_UV_0) else {
                    panic!()
                };
                let Some(Values::Float32x4(oc)) = old.attribute(Mesh::ATTRIBUTE_COLOR) else {
                    panic!()
                };
                let Some(Values::Float32x4(ot)) = old.attribute(Mesh::ATTRIBUTE_TANGENT) else {
                    panic!()
                };
                let mut signs = vec![None; p.len()];
                for (i, &j) in ix.iter().enumerate() {
                    let j = j as usize;
                    assert_eq!(p[j], op[i]);
                    assert_eq!(uv[j], ouv[i]);
                    assert_eq!(color[j], oc[i]);
                    assert_eq!(*signs[j].get_or_insert(ot[i][3]), ot[i][3]);
                    assert!(Vec3::from_array(n[j]).dot(Vec3::from_array(on[i])) >= 0.99949);
                    assert_eq!(field.sample(op[i]), light[j], "different field for {name}");
                }
                assert!(light
                    .iter()
                    .all(|[a, b]| (0.0..=1.).contains(a) && (-2.0..=-1.).contains(b)));
                assert!(
                    light.iter().any(|q| q[0] < 0.80),
                    "no occluded branches on {name}"
                );
                assert!(light.iter().any(|q| q[0] > 0.90), "no open tips on {name}");
            }
        }
        println!(
            "NEEDLE_GEOMETRY source_bytes={} indexed_bytes={}",
            sizes[0], sizes[1]
        );
        assert!(sizes[1] * 10 < sizes[0] * 6);
    }

    #[test]
    fn needle_light_keeps_a_normal_mapped_crown_and_its_tangent_frame() {
        let mut lib = family();
        let entry = lib.get_mut("pine").unwrap();
        entry.material.normal_map_texture = Some(Default::default());
        prepare(&mut lib);
        let mesh = &lib["pine"].mesh;
        assert!(mesh.indices().is_none());
        assert!(mesh.attribute(Mesh::ATTRIBUTE_TANGENT).is_some());
        assert!(mesh.attribute(Mesh::ATTRIBUTE_UV_1).is_none());
    }
}
