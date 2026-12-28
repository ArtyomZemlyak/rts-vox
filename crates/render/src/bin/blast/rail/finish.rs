//! Tiled aggregate on the fixed track mesh. The camera, train, power state
//! and damage units must never shift a slab's grain or change the rail height.
use super::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use render::model::polygon::bc;

const TILE: f32 = 36.;
const BASE: &[u8] = include_bytes!("../../../../../../data/asset-studio/track/albedo.ktx2");
const NORMAL: &[u8] = include_bytes!("../../../../../../data/asset-studio/track/normal.ktx2");
const ORM: &[u8] = include_bytes!("../../../../../../data/asset-studio/track/orm.ktx2");

pub(super) fn materials(
    images: &mut Assets<Image>,
    compressed: bool,
) -> (StandardMaterial, StandardMaterial) {
    let mut map = |data: &[u8], srgb| {
        let mut tile = bc::decode(data, srgb).expect("invalid track surface material");
        if !compressed {
            bc::expand(&mut tile);
        }
        images.add(tile)
    };
    let albedo = map(BASE, true);
    let normal = map(NORMAL, false);
    let orm = map(ORM, false);
    // Two texels let the rail head retain rolling contact polish while
    // oxidised webs stay matte, using one opaque draw and one material.
    let mut polish = Image::new(
        Extent3d {
            width: 2,
            height: 1,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        vec![255, 75, 234, 255, 255, 169, 118, 255],
        TextureFormat::Rgba8Unorm,
        RenderAssetUsages::RENDER_WORLD,
    );
    polish.sampler = bevy::image::ImageSampler::nearest();
    (
        StandardMaterial {
            base_color: Color::WHITE,
            base_color_texture: Some(albedo),
            normal_map_texture: Some(normal),
            metallic_roughness_texture: Some(orm.clone()),
            occlusion_texture: Some(orm),
            perceptual_roughness: 1.,
            metallic: 0.,
            ..default()
        },
        StandardMaterial {
            base_color: Color::WHITE,
            metallic_roughness_texture: Some(images.add(polish)),
            metallic: 1.,
            perceptual_roughness: 1.,
            ..default()
        },
    )
}

#[derive(Clone, Copy, Default)]
pub(super) enum Finish {
    #[default]
    Plain,
    Bed,
    Steel,
}

fn frame(n: Vec3) -> (Vec3, Vec3) {
    // A constant projection on top faces is continuous across joints and
    // across multiple beams at switches. Vertical sides use their run axis.
    let normal = n.normalize_or(Vec3::Y);
    let axis = if normal.y.abs() > 0.7 {
        Vec3::X
    } else {
        Vec3::Y.cross(normal).normalize_or(Vec3::Z)
    };
    let t = (axis - normal * axis.dot(normal)).normalize_or(Vec3::X);
    (t, normal.cross(t))
}

pub(super) fn apply(buf: &RawTriBuf, mesh: &mut Mesh) {
    if buf.is_empty() {
        return;
    }
    match buf.finish {
        Finish::Plain => {}
        Finish::Bed => {
            let mut uv = Vec::with_capacity(buf.positions.len());
            let mut ts = Vec::with_capacity(buf.positions.len());
            for (&p, &normal) in buf.positions.iter().zip(&buf.normals) {
                let p = Vec3::from_array(p);
                let (t, b) = frame(Vec3::from_array(normal));
                uv.push([t.dot(p) / TILE, b.dot(p) / TILE]);
                ts.push(t.extend(1.).to_array());
            }
            mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uv);
            mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, ts);
        }
        Finish::Steel => {
            let mut uv = Vec::with_capacity(buf.positions.len());
            let mut tint = Vec::with_capacity(buf.positions.len());
            for (&n, &c) in buf.normals.iter().zip(&buf.colors) {
                let polished = n[1] > 0.95 && c[0].max(c[1]).max(c[2]) > 0.46;
                let side = n[1] < 0.85;
                uv.push([if polished { 0.25f32 } else { 0.75 }, 0.5]);
                tint.push(if side {
                    [c[0] * 0.34, c[1] * 0.28, c[2] * 0.24, c[3]]
                } else {
                    c
                });
            }
            mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uv);
            mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, tint);
        }
    }
}

fn strip(buf: &mut RawTriBuf, center: Vec3, forward: Vec3, across: Vec3, color: [f32; 4]) {
    let n = across.cross(forward);
    if n.y.abs() < 1e-5 {
        return;
    }
    let r = if n.y < 0. { -across } else { across };
    buf.push_quad(
        [
            center - forward - r,
            center - forward + r,
            center + forward + r,
            center + forward - r,
        ],
        r.cross(forward),
        color,
    );
}

/// A low relief fastening plate on each side of the running head.
/// Two top faces per rail, with no change to the running plane or clearance.
pub(super) fn plates(steel: &mut RawTriBuf, mid: Vec3, fwd: Vec3, right: Vec3) {
    for rail in [-RAIL_GAUGE_HALF, RAIL_GAUGE_HALF] {
        for flange in [-1.48, 1.48] {
            let center = mid + right * (rail + flange) + Vec3::Y * (SLEEPER_H + 0.26);
            strip(
                steel,
                center,
                fwd * 1.07,
                right * 0.59,
                [0.19, 0.155, 0.122, 1.],
            );
        }
    }
}

pub(super) fn joint(bed: &mut RawTriBuf, a: Vec3, b: Vec3, axis: Vec3, width: f32) {
    let d = b - a;
    if d.length_squared() < 16. {
        return;
    }
    let mid = a + d * (0.55 / d.length()) + Vec3::Y * (SLEEPER_H + 0.038);
    strip(
        bed,
        mid,
        d.normalize() * 0.18,
        axis * (width - 0.15),
        [0.056, 0.049, 0.042, 1.],
    );
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rail_planner_deck_has_mipmaps_for_both_hardware_paths() {
        for (src, vk) in [(BASE, 146), (NORMAL, 141), (ORM, 145)] {
            bc::valid(src, vk, 1024).expect("mip chain");
            let mut image = bc::decode(src, vk == 146).expect("block texture");
            assert_eq!(image.texture_descriptor.mip_level_count, 11);
            assert_eq!(image.width(), 1024);
            bc::expand(&mut image);
            assert_eq!(image.texture_descriptor.mip_level_count, 11);
        }
    }
    #[test]
    fn rail_planner_deck_projection_meets_at_a_join_and_steel_keeps_its_running_plane() {
        for n in [
            Vec3::X,
            Vec3::NEG_X,
            Vec3::Y,
            Vec3::NEG_Y,
            Vec3::Z,
            Vec3::NEG_Z,
            Vec3::new(1., 0., 1.).normalize(),
        ] {
            let (t, b) = frame(n);
            assert!(t.cross(b).dot(n) > 0.999);
        }
        let mut raw = RawTriBuf {
            finish: Finish::Bed,
            ..default()
        };
        raw.push_beam(Vec3::ZERO, Vec3::X * 36., Vec3::Z, 16., 1., [0.45; 4]);
        let mut m = raw.into_mesh();
        assert!(m.contains_attribute(Mesh::ATTRIBUTE_UV_0));
        assert!(m.contains_attribute(Mesh::ATTRIBUTE_TANGENT));
        let xyz = raw.positions.clone();
        raw.finish = Finish::Steel;
        apply(&raw, &mut m);
        assert_eq!(raw.positions, xyz);
    }
}
