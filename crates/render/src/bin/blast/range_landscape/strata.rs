//! Optional trial for the exposed seams of the two shared cliff scans.
//! No changes to collision, the terrain height samples or closed boulders.
use super::{Mesh, Transform, Vec2, Vec3, pack, roll};
use bevy::mesh::VertexAttributeValues;
use std::sync::OnceLock;

#[derive(Clone, Copy, Default)]
pub(super) struct Trial {
    pub tint: bool,
    pub joints: bool,
}

pub(super) fn trial() -> Trial {
    static TRIAL: OnceLock<Trial> = OnceLock::new();
    *TRIAL.get_or_init(|| match std::env::var("RTS_RIM_STRATA").as_deref() {
        Ok("1") => Trial { tint: true, joints: true },
        Ok("tint") => Trial { tint: true, joints: false },
        Ok("joints") => Trial { tint: false, joints: true },
        _ => Trial::default(),
    })
}

// The upper two pixels of the 2x2 diffuse mip are the footprints of
// the two open scans. The last 1x1 mip also contains two loose stones.
// Preserve the textured microcontrast. Remove part of the common ochre
// wash and match both to a light, still warm rock before biome tint.
fn gains(atlas: &[u8], kind: usize) -> [f32; 3] {
    let linear = |v: u8| {
        let c = f32::from(v) / 255.;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    let start = atlas.len() - 20 + 4 * kind;
    std::array::from_fn(|i| {
        let target = linear([174, 169, 164][i]);
        (target / linear(atlas[start + i]).max(0.04)).clamp(0.86, 1.85)
    })
}

pub(super) fn tint(lib: &mut pack::Library, atlas: &[u8]) {
    for kind in 0..2 {
        let gain = gains(atlas, kind);
        for lod in 0..2 {
            let name = format!("outcrop_{kind}_{lod}");
            let mesh = &mut lib.get_mut(&name).expect("open rock scan").mesh;
            let Some(VertexAttributeValues::Float32x4(colors)) =
                mesh.attribute_mut(Mesh::ATTRIBUTE_COLOR)
            else {
                panic!("rock scan without linear vertex colors");
            };
            for color in colors {
                for i in 0..3 {
                    // The common scree bake already darkens the toe in sRGB.
                    // Keep some patina. Occlusion, albedo texture, biome and
                    // dynamic sunlight still multiply this linear coefficient.
                    color[i] = (0.39 + 0.61 * color[i]) * gain[i];
                }
            }
        }
    }
}

// A low slope shows a thin seam. A steep face can carry the full scan.
// The same dimensions participate in seating, exposure, road clearance,
// both LODs and support removal. Never stretch an already seated mesh.
pub(super) fn dip(kind: usize, steep: f32, seed: u32) -> f32 {
    let wall = ((steep - 0.48) / 0.84).clamp(0., 1.);
    let cut = roll(seed, 172);
    if kind == 0 {
        0.48 + 0.22 * wall + 0.19 * cut
    } else {
        0.36 + 0.09 * wall + 0.07 * cut
    }
}

// Reserve the resistant core of an open scan. Its recessed shoulders can
// intersect the next seam. The neighbour still pays its full keep-out.
// Cover stores a circle around the original anchor, not the shifted mesh.
pub(super) fn reserve(width: f32) -> f32 {
    0.82 * width
}

pub(super) fn neighbour(parent: Transform, child: f32, side: f32) -> Vec2 {
    let x = parent.rotation * Vec3::X;
    let strike = Vec2::new(x.x, x.z).normalize();
    let sign = if side < 0.5 { 1. } else { -1. };
    // Round to the nearest cell. At most sqrt(2)/2 dm are lost.
    let radius = super::weathered::CORE * (reserve(parent.scale.x) + child);
    (strike * (sign * (radius + 0.85))).round()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strata_joints_use_the_landed_strike_and_keep_cores_clear() {
        use super::super::weathered::Cover;
        use bevy::prelude::Quat;
        for width in [31., 44., 57., 84., 114.] {
            let mut cover = Cover::default();
            cover.mark(256, 256, reserve(width));
            for i in 0..32 {
                let pose = Transform {
                    scale: Vec3::splat(width),
                    rotation: Quat::from_rotation_y(i as f32 * 0.2),
                    ..Default::default()
                };
                for child in [31., 45., 68.] {
                    let step = neighbour(pose, child, 0.25);
                    assert_eq!(-step, neighbour(pose, child, 0.75));
                    let distance = step.length();
                    assert!(distance < 0.40 * (width + child));
                    assert!(cover.clear(256 + step.x as i32, 256 + step.y as i32, child));
                }
            }
        }
    }

    #[test]
    fn strata_dip_preserves_the_steep_wall_envelope() {
        for (kind, limit) in [(0, 0.89), (1, 0.52)] {
            for seed in 0..128 {
                let low = dip(kind, 0.55, seed);
                let high = dip(kind, 1.8, seed);
                assert!(low >= 0.36 && low < high && high <= limit);
            }
        }
    }

    #[test]
    fn strata_tint_only_changes_rgb_of_open_scans_in_both_lods() {
        use super::super::{DIFFUSE, STONE};
        let mut lib = pack::decode(STONE).unwrap();
        let colors = |mesh: &Mesh| match mesh.attribute(Mesh::ATTRIBUTE_COLOR).unwrap() {
            VertexAttributeValues::Float32x4(v) => v.clone(),
            _ => panic!("unexpected vertex format"),
        };
        let before: Vec<_> = lib.iter().map(|(k, v)| (k.clone(), colors(&v.mesh))).collect();
        tint(&mut lib, DIFFUSE);
        for (key, old) in before {
            let now = colors(&lib[&key].mesh);
            if key.starts_with("outcrop_0_") || key.starts_with("outcrop_1_") {
                assert_eq!(old.len(), now.len());
                for (a, b) in old.iter().zip(now) {
                    assert_eq!(a[3], b[3]);
                    assert!((0..3).all(|i| b[i] > a[i] && b[i] <= 1.85));
                }
            } else {
                assert_eq!(old, now);
            }
        }
    }
}
