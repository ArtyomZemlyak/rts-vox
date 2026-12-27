//! Short-lived flakes of torn metal. Large parts still use the simulation's
//! fragment meshes. Split the six faces between the lit and emissive passes.
use super::*;

pub(super) fn append(buf: &mut MeshBuf, p: &Particle, at: Vec3, t: f32, now: f32, hot: bool) {
    let n = |i: u32| noise(p.seed.wrapping_add(i));
    let age = (now - p.born).max(0.);
    let spin = Quat::from_rotation_y(std::f32::consts::TAU * n(41) + age * (5. + 11. * n(3)))
        * Quat::from_rotation_x(std::f32::consts::TAU * n(72) + age * (8. + 10. * n(19)))
        * Quat::from_rotation_z(std::f32::consts::PI * n(50) + age * 2.7);
    let half = 0.055 + 0.052 * n(21);
    let width = 0.21 + 0.23 * n(82);
    let mut pts = [Vec3::ZERO; 8];
    let footprint = [
        (-0.58 - 0.22 * n(37), -width),
        (0.62 + 0.25 * n(79), -width * (0.58 + 0.24 * n(54))),
        (0.24 + 0.24 * n(73), width * (0.68 + 0.37 * n(104))),
        (-0.55 - 0.12 * n(109), width * 0.77),
    ];
    for (i, (x, y)) in footprint.into_iter().enumerate() {
        for (k, z) in [(i, -half), (i + 4, half)] {
            pts[k] = at + spin * (Vec3::new(x, y, z) * p.edge);
        }
    }

    let fade = 1. - smooth01((t - 0.75) / 0.25);
    let mut face = |idx: [usize; 4], rgb: Vec3| {
        let q = idx.map(|i| pts[i]);
        let normal = (q[1] - q[0]).cross(q[2] - q[0]).normalize_or(Vec3::Y);
        let start = buf.pos.len() as u32;
        buf.pos.extend(q.map(|v| v.to_array()));
        buf.nrm.extend([normal.to_array(); 4]);
        buf.col.extend([rgb.extend(fade).to_array(); 4]);
        buf.idx
            .extend([start, start + 1, start + 2, start, start + 2, start + 3]);
    };
    if hot {
        // Only the fresh fracture glows. It cools faster than the exhaust.
        let rim = Vec4::from_array(contact_colour(ContactKind::Chip, t)).truncate();
        face([0, 1, 5, 4], rim);
    } else {
        let metal = Vec3::new(0.127, 0.151, 0.172) * (0.66 + 0.67 * n(93));
        face([4, 5, 6, 7], metal);
        face([3, 2, 1, 0], metal * 0.61);
        face([1, 2, 6, 5], metal * 1.65);
        face([2, 3, 7, 6], metal * 0.92);
        face([3, 0, 4, 7], metal * 0.54);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tumbling_plate_has_six_outward_faces_and_one_luminous_cut() {
        let centre = Vec3::new(5400., 314., 3920.);
        let mut fx = Effects::default();
        fx.add(centre, Vec3::Y, 0., 1., 1., false);
        for id in (0..256_u32).chain([u32::MAX]) {
            let mut p = fx.particles[0];
            p.seed = id;
            p.edge = 0.35 + noise(id) * 3.2;
            let mut mesh = MeshBuf::default();
            append(&mut mesh, &p, centre, 0.3, 0.3, true);
            assert_eq!(mesh.pos.len(), 4);
            append(&mut mesh, &p, centre, 0.3, 0.3, false);
            assert_eq!((mesh.pos.len(), mesh.idx.len()), (24, 36));
            assert_eq!((mesh.col.len(), mesh.nrm.len()), (24, 24));
            for tri in mesh.idx.chunks_exact(3) {
                let [a, b, c] = [0, 1, 2].map(|i| Vec3::from(mesh.pos[tri[i] as usize]));
                let n = Vec3::from(mesh.nrm[tri[0] as usize]);
                assert!(n.is_normalized());
                assert!(n.dot((b - a).cross(c - a)) > 0.);
                assert!(n.dot(a - centre) > 0., "inverted face {id}");
            }
            let mut unique = mesh
                .pos
                .iter()
                .map(|p| p.map(f32::to_bits))
                .collect::<Vec<_>>();
            unique.sort_unstable();
            unique.dedup();
            assert_eq!(unique.len(), 8);
        }
    }
}
