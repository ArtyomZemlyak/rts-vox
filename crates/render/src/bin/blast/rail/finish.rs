//! Tiled aggregate on the fixed track mesh. The camera, train, power state
//! and damage units must never shift a slab's grain or change the rail height.
use super::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use render::model::polygon::bc;

const TILE: f32 = 36.;
pub(super) const RUNNING: [f32; 4] = [0.56, 0.59, 0.62, 1.];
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
    // Integrate the contact band into the existing linear ORM lookup. A
    // single broad polish lobe across 160 mm has no along-track repetition.
    // The last two texels retain the original state and hardware responses.
    let mut profile = Vec::with_capacity(16 * 4);
    for i in 0..=12 {
        let x = (i as f32 - 6.) / 6.;
        let edge = x * x;
        profile.extend_from_slice(&[
            255, (82. + 77. * edge) as u8, (234. - 79. * edge) as u8, 255,
        ]);
    }
    profile.extend_from_slice(&[255, 159, 155, 255, 255, 75, 234, 255, 255, 169, 118, 255]);
    let mut polish = Image::new(
        Extent3d {
            width: 16,
            height: 1,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        profile,
        TextureFormat::Rgba8Unorm,
        RenderAssetUsages::RENDER_WORLD,
    );
    polish.sampler = bevy::image::ImageSampler::linear();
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
            for (i, (&n, &c)) in buf.normals.iter().zip(&buf.colors).enumerate() {
                let polished = n[1] > 0.95 && c[0].max(c[1]).max(c[2]) > 0.46;
                let side = n[1] < 0.85;
                // Head and blade top quads share the order L R R L. One
                // complete seat occupies 24 steel vertices (six quads' worth).
                let texel = if polished && c == RUNNING {
                    [0.5f32, 12.5, 12.5, 0.5][i % 4]
                } else if polished {
                    14.5
                } else {
                    15.5
                };
                uv.push([texel / 16., 0.5]);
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

// Outward ring order as in push_beam_tapered. Each end keeps its own
// published lateral so curves close without extending a joint along the line.
fn ring([a, b]: [Vec3; 2], [mut u, mut v]: [Vec3; 2], width: f32, lift: f32) -> [Vec3; 4] {
    let right = (b - a).cross(Vec3::Y);
    if u.dot(right) < 0. { u = -u; }
    if v.dot(right) < 0. { v = -v; }
    let dy = Vec3::Y * lift;
    [a - u * width + dy, a + u * width + dy, b + v * width + dy, b - v * width + dy]
}

fn shade(mut c: [f32; 4], amount: f32) -> [f32; 4] {
    for v in &mut c[..3] {
        *v *= amount;
    }
    c
}

// Profile the flanks of a cast section. Lower vertices are recessed under
// the wear surface. Each flank gets its own tangent frame at the crease.
fn flank(buf: &mut RawTriBuf, p: [Vec3; 4], top: [f32; 4], foot: [f32; 4]) {
    let normal = (p[1] - p[0]).cross(p[3] - p[0]);
    let first = buf.positions.len();
    buf.push_quad(p, normal, top);
    buf.colors[first] = foot;
    buf.colors[first + 1] = foot;
}

pub(super) fn foundation(
    bed: &mut RawTriBuf, path: [Vec3; 2], axes: [Vec3; 2], hw: f32, mineral: [f32; 4],
) -> f32 {
    // The 300 mm margin outside the lanes contains the complete batter.
    // Keep the toe on the actual integer support. Reversing a 35 mm deck
    // lift in f32 puts it below the terrain at 32 dm and near power-of-two seams.
    let width = hw - 1.85;
    if path[0].distance_squared(path[1]) < 1e-6 {
        return width;
    }
    let l = ring(path, axes, hw, 0.);
    let h = ring(path.map(|p| p + Vec3::Y * DECK_LIFT), axes, width, SLEEPER_H);
    bed.push_quad(h, Vec3::Y, mineral);
    bed.push_quad([l[1], l[0], l[3], l[2]], -Vec3::Y, shade(mineral, 0.52));
    let lip = shade(mineral, 0.83);
    let toe = shade(mineral, 0.37);
    flank(bed, [l[3], l[0], h[0], h[3]], lip, toe);
    flank(bed, [l[1], l[2], h[2], h[1]], lip, toe);
    width
}

pub(super) fn head(steel: &mut RawTriBuf, path: [Vec3; 2], axes: [Vec3; 2]) {
    if path[0].distance_squared(path[1]) < 1e-6 {
        return;
    }
    // The foot sits directly in the slab. Reuse its hidden underside
    // budget for the clamp cheeks. Retain the entire flat running width.
    let l = ring(path, axes, RAIL_HEAD_W * 0.5, 0.);
    let h = ring(path, axes, RAIL_HEAD_W * 0.5, RAIL_HEAD_H);
    steel.push_quad(h, Vec3::Y, RUNNING);
    let foot = [0.205, 0.144, 0.114, 1.];
    flank(steel, [l[3], l[0], h[0], h[3]], RUNNING, foot);
    flank(steel, [l[1], l[2], h[2], h[1]], RUNNING, foot);
}

const SEAT_Y: f32 = SLEEPER_H + 0.15;

/// Cast, tapered sleeper. Its top is at the original seat height. The lower
/// 7 mm is keyed into the deck, so a downward face would be buried.
pub(super) fn seat(
    bed: &mut RawTriBuf, steel: &mut RawTriBuf, mid: Vec3, fwd: Vec3, right: Vec3,
) {
    let axis = right.normalize_or(Vec3::Z);
    let along = |d: f32| [mid - fwd * d, mid + fwd * d];
    let l = ring(along(1.4), [axis; 2], SLEEPER_W_PAD, SEAT_Y - 0.32);
    let h = ring(along(1.17), [axis; 2], SLEEPER_W_PAD - 0.26, SEAT_Y);
    let top = [0.218, 0.189, 0.157, 1.];
    let toe = [0.060, 0.052, 0.047, 1.];
    bed.push_quad(h, (h[1] - h[0]).cross(h[3] - h[0]), top);
    for i in 0..4 {
        let j = (i + 1) % 4;
        flank(bed, [l[i], l[j], h[j], h[i]], top, toe);
    }
    for lateral in [-RAIL_GAUGE_HALF, RAIL_GAUGE_HALF] {
        let centre = mid + right * lateral + Vec3::Y * SEAT_Y;
        for side in [-1., 1.] {
            clamp_shoe(steel, centre, fwd, axis * side);
        }
    }
}

// A forged wedge bears against the web. The toe meets the concrete and
// its two triangular cheeks meet the rail, leaving the wheel flange clear.
fn clamp_shoe(steel: &mut RawTriBuf, centre: Vec3, fwd: Vec3, out: Vec3) {
    let run = (if out.cross(fwd).y < 0. { -fwd } else { fwd }) * 1.07;
    let foot = centre + out * (RAIL_HEAD_W * 0.5 - 0.025);
    let inner = foot + Vec3::Y * 0.144;
    let outer = centre + out * 2.07 - Vec3::Y * 0.01;
    let base = steel.positions.len() as u32;
    steel.push_quad(
        [inner - run, outer - run, outer + run, inner + run],
        (outer - inner).cross(run),
        [0.276, 0.206, 0.139, 1.],
    );
    for (d, a, b) in [(-run, 1, 0), (run, 3, 2)] {
        let p = steel.positions.len() as u32;
        steel.positions.push((foot + d).to_array());
        steel.normals.push(d.normalize().to_array());
        steel.colors.push([0.155, 0.132, 0.112, 1.]);
        steel.indices.extend_from_slice(&[p, base + a, base + b]);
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
    fn rail_planner_foundation_keeps_both_integer_ends_exact_on_a_grade() {
        for y in [16., 32., 64., 128., 256., 512., 1024.] {
            let mut bed = RawTriBuf::default();
            let foot = [Vec3::new(0., y, 0.), Vec3::new(16., y + 1., 0.)];
            foundation(&mut bed, foot, [Vec3::Z; 2], 23., [1.; 4]);
            for &[x, contact, _] in &bed.positions[4..8] {
                assert_eq!(contact, if x == 0. { y } else { y + 1. });
            }
        }
    }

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
