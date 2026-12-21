use super::surface;
use bevy::{
    asset::RenderAssetUsages,
    mesh::VertexAttributeValues,
    prelude::*,
    render::render_resource::{Face, PrimitiveTopology},
};
use std::collections::BTreeMap;

pub const SHAPES: &[u8] = include_bytes!("../../../../data/asset-studio/world/mesh.bin");
pub const MAPS: [&[u8]; 8] = [
    include_bytes!("../../../../data/asset-studio/world/alpine.bin"),
    include_bytes!("../../../../data/asset-studio/world/quarries.bin"),
    include_bytes!("../../../../data/asset-studio/world/kamenets.bin"),
    include_bytes!("../../../../data/asset-studio/world/km.bin"),
    include_bytes!("../../../../data/asset-studio/world/ore-junction.bin"),
    include_bytes!("../../../../data/asset-studio/world/wind-ridge.bin"),
    include_bytes!("../../../../data/asset-studio/world/basalt-rift.bin"),
    include_bytes!("../../../../data/asset-studio/world/caldera.bin"),
];

#[derive(serde::Deserialize)]
pub struct Kit {
    pub schema: String,
    pub ground: i32,
    pub blocks: Vec<[i32; 7]>,
    pub kinds: Vec<String>,
}

pub type Library = BTreeMap<String, (Mesh, StandardMaterial)>;

fn fallback_uv(p: [f32; 3], n: [f32; 3]) -> [f32; 2] {
    let [ax, ay, az] = n.map(f32::abs);
    if ay >= ax && ay >= az {
        [p[0] * 2.0, p[2] * 2.0]
    } else if ax >= az {
        [p[2] * 2.0, p[1] * 2.0]
    } else {
        [p[0] * 2.0, p[1] * 2.0]
    }
}

fn compute_tangents(positions: &[[f32; 3]], normals: &[[f32; 3]], uvs: &[[f32; 2]]) -> Vec<[f32; 4]> {
    let count = positions.len();
    let mut tan1 = vec![Vec3::ZERO; count];
    let mut tan2 = vec![Vec3::ZERO; count];
    for i in (0..count).step_by(3) {
        let (p0, p1, p2) = (
            Vec3::from(positions[i]),
            Vec3::from(positions[i + 1]),
            Vec3::from(positions[i + 2]),
        );
        let (uv0, uv1, uv2) = (
            Vec2::from(uvs[i]),
            Vec2::from(uvs[i + 1]),
            Vec2::from(uvs[i + 2]),
        );
        let dp1 = p1 - p0;
        let dp2 = p2 - p0;
        let du1 = uv1.x - uv0.x;
        let dv1 = uv1.y - uv0.y;
        let du2 = uv2.x - uv0.x;
        let dv2 = uv2.y - uv0.y;
        let det = du1 * dv2 - du2 * dv1;
        if det.abs() > 1e-8 {
            let inv = 1.0 / det;
            let sdir = (dp1 * dv2 - dp2 * dv1) * inv;
            let tdir = (dp2 * du1 - dp1 * du2) * inv;
            for k in 0..3 {
                tan1[i + k] += sdir;
                tan2[i + k] += tdir;
            }
        }
    }
    (0..count)
        .map(|i| {
            let n = Vec3::from(normals[i]).normalize_or_zero();
            let t_raw = tan1[i] - n * n.dot(tan1[i]);
            if t_raw.length_squared() > 1e-8 {
                let t = t_raw.normalize();
                let sign = if n.cross(t).dot(tan2[i]) < 0.0 {
                    -1.0
                } else {
                    1.0
                };
                [t.x, t.y, t.z, sign]
            } else {
                let up = if n.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
                let t = up.cross(n).normalize_or_zero();
                [t.x, t.y, t.z, 1.0]
            }
        })
        .collect()
}

pub fn decode(bytes: &[u8]) -> Option<Library> {
    let (mut src, stride) = if let Some(rest) = bytes.strip_prefix(b"WKM2") {
        (rest, 36usize)
    } else if let Some(rest) = bytes.strip_prefix(b"WKM1") {
        (rest, 28usize)
    } else {
        return None;
    };
    let mut library = Library::default();
    let number = |bytes: &[u8]| f32::from_le_bytes(bytes.try_into().unwrap());
    while !src.is_empty() {
        let header = src.get(..32)?;
        let name = std::str::from_utf8(&header[..16])
            .ok()?
            .trim_end_matches('\0');
        let [rough, metal, transmission] = [16, 20, 24].map(|i| number(&header[i..i + 4]));
        let count = u32::from_le_bytes(header[28..].try_into().ok()?) as usize;
        if count == 0
            || count > 100_000
            || !count.is_multiple_of(3)
            || name.is_empty()
            || library.contains_key(name)
            || ![rough, metal, transmission]
                .iter()
                .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
        {
            return None;
        }
        let payload_end = 32usize.checked_add(count.checked_mul(stride)?)?;
        let mut positions = Vec::with_capacity(count);
        let mut normals = Vec::with_capacity(count);
        let mut uvs = Vec::with_capacity(count);
        let mut colors = Vec::with_capacity(count);
        for v in src.get(32..payload_end)?.chunks_exact(stride) {
            let vec3 = |i| [i, i + 4, i + 8].map(|j| number(&v[j..j + 4]));
            let (p, n) = (vec3(0), vec3(12));
            if !p.iter().all(|x| x.is_finite() && x.abs() <= 2.0)
                || !n.iter().all(|x| x.is_finite())
                || !(0.998..=1.002).contains(&Vec3::from(n).length_squared())
            {
                return None;
            }
            let (uv, rgb_off) = if stride == 36 {
                let uv = [number(&v[24..28]), number(&v[28..32])];
                if !uv.iter().all(|x| x.is_finite() && x.abs() <= 32.0) {
                    return None;
                }
                (uv, 32)
            } else {
                (fallback_uv(p, n), 24)
            };
            positions.push(p);
            normals.push(n);
            uvs.push(uv);
            colors.push(
                LinearRgba::from(Color::srgb_u8(v[rgb_off + 2], v[rgb_off + 1], v[rgb_off]))
                    .to_f32_array(),
            );
        }
        let tangents = compute_tangents(&positions, &normals, &uvs);
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
        mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, tangents);
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
        // Only open grass blades are two-sided; closed pine/shrub volumes keep backface culling.
        let two_sided = name == "grass";
        let material = StandardMaterial {
            perceptual_roughness: rough,
            metallic: metal,
            diffuse_transmission: transmission,
            double_sided: two_sided,
            cull_mode: (!two_sided).then_some(Face::Back),
            ..default()
        };
        library.insert(name.to_owned(), (mesh, material));
        src = &src[payload_end..];
    }
    (!library.is_empty()).then_some(library)
}

/// Bind shared procedural PBR detail textures (albedo, normal, ORM) across all decoded materials.
pub fn attach_surfaces(library: &mut Library, images: &mut Assets<Image>) {
    let mut bank = BTreeMap::new();
    for kind in surface::SurfaceKind::ALL {
        let set = surface::build_surface(kind);
        let albedo = images.add(set.albedo);
        let normal = images.add(set.normal);
        let orm = images.add(set.orm);
        bank.insert(kind, (albedo, normal, orm));
    }
    for (name, (_, mat)) in library.iter_mut() {
        let (albedo, normal, orm) = bank[&surface::kind_for_mesh(name)].clone();
        mat.base_color_texture = Some(albedo);
        mat.normal_map_texture = Some(normal);
        mat.metallic_roughness_texture = Some(orm.clone());
        mat.occlusion_texture = Some(orm);
    }
}

pub fn mesh_triangles(mesh: &Mesh) -> usize {
    match mesh.attribute(Mesh::ATTRIBUTE_POSITION) {
        Some(VertexAttributeValues::Float32x3(v)) => v.len() / 3,
        _ => 0,
    }
}

pub fn pine_lod_triangles(library: &Library) -> [usize; 3] {
    ["pine", "pine_mid", "pine_far"].map(|name| {
        library
            .get(name)
            .map_or(1, |(mesh, _)| mesh_triangles(mesh).max(1))
    })
}

#[test]
fn world_props_readback_rejects_truncation_and_invalid_owners() {
    let lib = decode(SHAPES).unwrap();
    assert_eq!(lib.len(), 32);
    assert!(decode(&SHAPES[..SHAPES.len() - 1]).is_none());
    for (name, (mesh, mat)) in &lib {
        assert!(mesh.attribute(Mesh::ATTRIBUTE_UV_0).is_some(), "{name} missing UV_0");
        assert!(mesh.attribute(Mesh::ATTRIBUTE_TANGENT).is_some(), "{name} missing TANGENT");
        assert_eq!(mat.cull_mode.is_none(), name == "grass");
    }
    let tri_weights = pine_lod_triangles(&lib);
    assert!(tri_weights[0] > tri_weights[1] && tri_weights[1] > tri_weights[2]);
    for bytes in MAPS {
        let kit: Kit = serde_json::from_slice(bytes).unwrap();
        assert_eq!(kit.schema, "world-kit/1");
        assert_eq!(kit.blocks.len(), kit.kinds.len());
        for (b, k) in kit.blocks.iter().zip(kit.kinds) {
            assert!(k.is_empty() || (b[6] != 0 && lib.contains_key(&k)));
        }
    }
}

#[test]
fn world_props_legacy_wkm1_fallback_still_decodes_with_generated_uv_and_tangent() {
    let mut legacy = Vec::from(&b"WKM1"[..]);
    let mut name = [0u8; 16];
    name[..4].copy_from_slice(b"wall");
    legacy.extend_from_slice(&name);
    for f in [0.85f32, 0.0, 0.0] {
        legacy.extend_from_slice(&f.to_le_bytes());
    }
    legacy.extend_from_slice(&3u32.to_le_bytes());
    for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
        for c in p {
            legacy.extend_from_slice(&c.to_le_bytes());
        }
        for n in [0.0f32, 0.0, 1.0] {
            legacy.extend_from_slice(&n.to_le_bytes());
        }
        legacy.extend_from_slice(&0x00ce_b79au32.to_le_bytes());
    }
    let lib = decode(&legacy).unwrap();
    let (mesh, mat) = &lib["wall"];
    assert_eq!(mesh_triangles(mesh), 1);
    assert!(mesh.attribute(Mesh::ATTRIBUTE_UV_0).is_some());
    assert!(mesh.attribute(Mesh::ATTRIBUTE_TANGENT).is_some());
    assert_eq!(mat.cull_mode, Some(Face::Back));
}
