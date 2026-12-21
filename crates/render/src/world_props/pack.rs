use bevy::{asset::RenderAssetUsages, prelude::*, render::render_resource::PrimitiveTopology};
use std::collections::BTreeMap;

pub const SHAPES: &[u8] = include_bytes!("../../../../data/asset-studio/world/mesh.bin");
pub const MAPS: [&[u8]; 3] = [
    include_bytes!("../../../../data/asset-studio/world/alpine.bin"),
    include_bytes!("../../../../data/asset-studio/world/quarries.bin"),
    include_bytes!("../../../../data/asset-studio/world/kamenets.bin"),
];

#[derive(serde::Deserialize)]
pub struct Kit {
    pub schema: String,
    pub ground: i32,
    pub blocks: Vec<[i32; 7]>,
    pub kinds: Vec<String>,
}

pub type Library = BTreeMap<String, (Mesh, StandardMaterial)>;

pub fn decode(bytes: &[u8]) -> Option<Library> {
    let mut src = bytes.strip_prefix(b"WKM1")?;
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
                .all(|v| (0.0..=1.0).contains(v))
        {
            return None;
        }
        let mut positions = Vec::with_capacity(count);
        let mut normals = Vec::with_capacity(count);
        let mut colors = Vec::with_capacity(count);
        for v in src.get(32..32 + count * 28)?.chunks_exact(28) {
            let vec3 = |i| [i, i + 4, i + 8].map(|j| number(&v[j..j + 4]));
            let (p, n) = (vec3(0), vec3(12));
            if !p.iter().all(|x| x.abs() <= 2.0)
                || !(0.999..=1.001).contains(&Vec3::from(n).length_squared())
            {
                return None;
            }
            positions.push(p);
            normals.push(n);
            colors.push(LinearRgba::from(Color::srgb_u8(v[26], v[25], v[24])).to_f32_array());
        }
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
        let material = StandardMaterial {
            perceptual_roughness: rough,
            metallic: metal,
            diffuse_transmission: transmission,
            double_sided: transmission > 0.0,
            cull_mode: if transmission > 0.0 {
                None
            } else {
                Some(bevy::render::render_resource::Face::Back)
            },
            ..default()
        };
        library.insert(name.to_owned(), (mesh, material));
        src = &src[32 + count * 28..];
    }
    (!library.is_empty()).then_some(library)
}

#[test]
fn world_props_readback_rejects_truncation_and_invalid_owners() {
    let lib = decode(SHAPES).unwrap();
    assert_eq!(lib.len(), 15);
    assert!(decode(&SHAPES[..SHAPES.len() - 1]).is_none());
    for bytes in MAPS {
        let kit: Kit = serde_json::from_slice(bytes).unwrap();
        assert_eq!(kit.schema, "world-kit/1");
        assert_eq!(kit.blocks.len(), kit.kinds.len());
        for (b, k) in kit.blocks.iter().zip(kit.kinds) {
            assert!(k.is_empty() || (b[6] != 0 && lib.contains_key(&k)));
        }
    }
}
