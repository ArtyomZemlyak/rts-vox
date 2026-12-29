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

// A/B on the same executable. Read once, never on the camera or train path.
fn weathered() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| !matches!(std::env::var("RTS_RAIL_BED").as_deref(), Ok("original")))
}

const FOOT: [f32; 4] = [0.205, 0.144, 0.114, 1.];
const WEB: [f32; 4] = [0.48, 0.365, 0.29, 1.];

fn steel_profile(worn: bool) -> Vec<u8> {
    // One linear lookup as before. Row 0 runs across the head. Keep the
    // true 160 mm contact width but concentrate polish around wheel centre.
    let mut profile = Vec::with_capacity(16 * 2 * 4);
    for i in 0..=12 {
        let x = (i as f32 - 6.) / 6.;
        let edge = x * x;
        let shoulder = if worn { edge * (2. - edge) } else { edge };
        profile.extend_from_slice(&[
            255,
            (82. + 77. * shoulder) as u8,
            (234. - 79. * shoulder) as u8,
            255,
        ]);
    }
    profile.extend_from_slice(&[255, 159, 155, 255, 255, 75, 234, 255, 255, 169, 118, 255]);
    // Row 1 climbs the 75 mm side. Rough oxide on the web separates the
    // burnished lip of the foot and the brighter edge under the crown.
    for (rough, metal) in [
        (176, 97),
        (144, 148),
        (151, 142),
        (185, 84),
        (194, 68),
        (198, 64),
        (198, 64),
        (196, 65),
        (193, 68),
        (185, 76),
        (155, 130),
        (143, 156),
        (130, 178),
        (130, 178),
        (130, 178),
        (130, 178),
    ] {
        profile.extend_from_slice(&[255, rough, metal, 255]);
    }
    profile
}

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
    let profile = steel_profile(weathered());
    let mut polish = Image::new(
        Extent3d {
            width: 16,
            height: 2,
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
            let worn = weathered();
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
                let side_profile = worn && side && (c == FOOT || c == WEB);
                uv.push(if side_profile {
                    [if c == FOOT { 0.5 / 16. } else { 12.5 / 16. }, 0.75]
                } else {
                    [texel / 16., 0.25]
                });
                tint.push(if worn && polished && c == RUNNING {
                    shade(c, 0.87)
                } else if side {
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
    if u.dot(right) < 0. {
        u = -u;
    }
    if v.dot(right) < 0. {
        v = -v;
    }
    let dy = Vec3::Y * lift;
    [
        a - u * width + dy,
        a + u * width + dy,
        b + v * width + dy,
        b - v * width + dy,
    ]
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

// Broad mineral variation anchored to the actual surface vertex. No
// segment IDs, so adjacent sections and reversed runs agree at the join.
fn exposure(p: Vec3) -> f32 {
    let wave = |x: f32| ((x - x.floor()) * 4. - 2.).abs() - 1.;
    let a = wave((p.x + 0.39 * p.z) / 143.);
    let b = wave((p.z - 0.61 * p.x) / 89.);
    0.985 + 0.067 * a + 0.046 * b
}

pub(super) fn foundation(
    bed: &mut RawTriBuf,
    path: [Vec3; 2],
    axes: [Vec3; 2],
    hw: f32,
    mineral: [f32; 4],
) -> f32 {
    // The 300 mm margin outside the lanes contains the complete batter.
    // Keep the toe on the actual integer support. Reversing a 35 mm deck
    // lift in f32 puts it below the terrain at 32 dm and near power-of-two seams.
    let width = hw - 1.85;
    if path[0].distance_squared(path[1]) < 1e-6 {
        return width;
    }
    let l = ring(path, axes, hw, 0.);
    let h = ring(
        path.map(|p| p + Vec3::Y * DECK_LIFT),
        axes,
        width,
        SLEEPER_H,
    );
    let start = bed.colors.len();
    bed.push_quad(h, Vec3::Y, mineral);
    if weathered() {
        for (color, p) in bed.colors[start..].iter_mut().zip(h) {
            *color = shade(mineral, exposure(p));
        }
    }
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
    let lip = if weathered() { WEB } else { RUNNING };
    flank(steel, [l[3], l[0], h[0], h[3]], lip, FOOT);
    flank(steel, [l[1], l[2], h[2], h[1]], lip, FOOT);
}

const SEAT_Y: f32 = SLEEPER_H + 0.15;

/// Cast, tapered sleeper. Its top is at the original seat height. The lower
/// 7 mm is keyed into the deck, so a downward face would be buried.
pub(super) fn seat(bed: &mut RawTriBuf, steel: &mut RawTriBuf, mid: Vec3, fwd: Vec3, right: Vec3) {
    let axis = right.normalize_or(Vec3::Z);
    let along = |d: f32| [mid - fwd * d, mid + fwd * d];
    let l = ring(along(1.4), [axis; 2], SLEEPER_W_PAD, SEAT_Y - 0.32);
    let h = ring(along(1.17), [axis; 2], SLEEPER_W_PAD - 0.26, SEAT_Y);
    let top = if weathered() {
        // Keep a legible concrete tie in shade, with a slight casting
        // difference between neighbours. Both rails share the same pour.
        let cast =
            (mid.x.round() as i32).wrapping_mul(37) ^ (mid.z.round() as i32).wrapping_mul(53);
        let variation = ((cast as u32).wrapping_mul(0x9e37_79b9) >> 28) as f32;
        shade(
            [0.257, 0.231, 0.204, 1.],
            exposure(mid) + (variation - 7.5) * 0.008,
        )
    } else {
        [0.218, 0.189, 0.157, 1.]
    };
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
    // Narrow the exposed end of the casting. The full-length jaw stays
    // buried in the rail. The same two cheek triangles close the wedge.
    let worn = weathered();
    let nose = if worn { run * 0.67 } else { run };
    let base = steel.positions.len() as u32;
    steel.push_quad(
        [inner - run, outer - nose, outer + nose, inner + run],
        (outer - inner).cross(run),
        [0.276, 0.206, 0.139, 1.],
    );
    if worn {
        let jaw = [0.35, 0.282, 0.214, 1.];
        let toe = [0.128, 0.098, 0.078, 1.];
        steel.colors[base as usize..].copy_from_slice(&[jaw, toe, toe, jaw]);
    }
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
    let start = bed.colors.len();
    let mid = a + d * (0.55 / d.length()) + Vec3::Y * (SLEEPER_H + 0.038);
    strip(
        bed,
        mid,
        d.normalize() * 0.18,
        axis * (width - 0.15),
        [0.056, 0.049, 0.042, 1.],
    );
    // A dusty concrete lip on one edge of the existing expansion cut.
    // Degenerate frames can legitimately cause strip() to emit nothing.
    if weathered() && bed.colors.len() == start + 4 {
        bed.colors[start + 2..].fill([0.20, 0.174, 0.151, 1.]);
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rail_planner_polish_stays_symmetric_and_web_does_not_sample_the_crown() {
        use bevy::mesh::VertexAttributeValues;
        let old = steel_profile(false);
        let new = steel_profile(true);
        assert_eq!(new.len(), 16 * 2 * 4);
        assert_eq!(&new[13 * 4..16 * 4], &old[13 * 4..16 * 4]);
        for i in 0..=6 {
            let a = i * 4;
            let b = (12 - i) * 4;
            assert_eq!(&new[a..a + 4], &new[b..b + 4]);
            assert!(new[a + 1] >= old[a + 1]);
        }
        assert!(new[3 * 4 + 1] > old[3 * 4 + 1]);
        assert!(new[22 * 4 + 1] > new[17 * 4 + 1]);
        assert!(new[22 * 4 + 2] < new[28 * 4 + 2]);

        let mut steel = RawTriBuf {
            finish: Finish::Steel,
            ..default()
        };
        head(&mut steel, [Vec3::ZERO, Vec3::X * 16.], [Vec3::Z; 2]);
        let mesh = steel.into_mesh();
        let Some(VertexAttributeValues::Float32x2(uv)) = mesh.attribute(Mesh::ATTRIBUTE_UV_0)
        else {
            panic!("missing steel UV")
        };
        assert_eq!(uv.len(), 12);
        assert!(uv[..4].iter().all(|p| p[1] == 0.25));
        for face in uv[4..].chunks_exact(4) {
            if weathered() {
                assert_eq!(
                    face,
                    &[
                        [0.5 / 16., 0.75],
                        [0.5 / 16., 0.75],
                        [12.5 / 16., 0.75],
                        [12.5 / 16., 0.75],
                    ]
                );
            } else {
                assert!(face.iter().all(|p| *p == [15.5 / 16., 0.25]));
            }
        }
    }

    #[test]
    fn rail_planner_weathering_meets_on_a_bend_and_clamps_keep_their_budget() {
        let a = Vec3::new(64., 16., 32.);
        let b = Vec3::new(80., 17., 33.);
        let c = Vec3::new(96., 18., 36.);
        let side = Vec3::new(-0.125, 0., 1.).normalize();
        let mut bed = RawTriBuf::default();
        foundation(&mut bed, [a, b], [Vec3::Z, side], 23., [1.; 4]);
        foundation(&mut bed, [c, b], [side, side], 23., [1.; 4]);
        for (i, j) in [(2, 19), (3, 18)] {
            assert_eq!(bed.positions[i], bed.positions[j]);
            assert_eq!(bed.colors[i], bed.colors[j]);
        }
        let mut steel = RawTriBuf::default();
        head(&mut steel, [a, b], [Vec3::Z, side]);
        head(&mut steel, [c, b], [side, side]);
        for (i, j) in [(2, 15), (3, 14)] {
            assert_eq!(steel.positions[i], steel.positions[j]);
            assert_eq!(steel.positions[i][1], b.y + RAIL_HEAD_H);
        }
        let mut ties = RawTriBuf::default();
        let fwd = (b - a).normalize();
        seat(
            &mut ties,
            &mut steel,
            a.lerp(b, 0.5),
            fwd,
            (Vec3::Z + side) * 0.5,
        );
        assert_eq!(steel.positions.len() + ties.positions.len(), 68);
        assert_eq!(steel.indices.len() + ties.indices.len(), 38 * 3);
        super::super::tests::assert_strictly_outward_winding(&steel, "graded rail and clips");
        for shoe in steel.positions[24..].chunks_exact(6) {
            let jaw = Vec3::from_array(shoe[3]) - Vec3::from_array(shoe[0]);
            let nose = Vec3::from_array(shoe[2]) - Vec3::from_array(shoe[1]);
            let ratio = if weathered() { 0.67 } else { 1. };
            assert!((nose.length() / jaw.length() - ratio).abs() < 0.001);
        }
    }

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
