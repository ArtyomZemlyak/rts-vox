//! A unit load in the space reserved by the stock hopper. Train movement and
//! the visible amount update instance transforms, never the triangle buffer.
use super::*;

#[derive(Component)]
pub(super) struct Load(usize);

#[derive(Default)]
pub(super) struct Pool {
    mesh: Option<Handle<Mesh>>,
    material: Option<Handle<StandardMaterial>>,
    poses: Vec<Transform>,
    allocated: usize,
}

// Coordinates relative to the physical centre, in decimetres. Both unit
// presentations leave x = ±46, z = ±11 and y = 16..30 clear.
const FLOOR_Y: f32 = 16.;
const DEPTH: f32 = 14.;
const NX: usize = 27;
const NZ: usize = 7;

fn pose(at: Vec3, rotation: Quat, fraction: f32) -> Option<Transform> {
    if !fraction.is_finite() || fraction <= 0. {
        return None;
    }
    // Never display a deep load when only the first packet has arrived.
    let h = (fraction.min(1.) * DEPTH).max(0.12);
    Some(Transform {
        translation: at + rotation * Vec3::Y * FLOOR_Y,
        rotation,
        scale: Vec3::new(1., h, 1.),
    })
}

fn grain(i: usize, j: usize, salt: u32) -> f32 {
    let mut n = (i as u32).wrapping_mul(0x9e3779b9) ^ (j as u32).wrapping_mul(0x85ebca6b) ^ salt;
    n = (n ^ (n >> 16)).wrapping_mul(0x7feb352d);
    n = (n ^ (n >> 15)).wrapping_mul(0x846ca68b);
    ((n ^ (n >> 16)) & 65535) as f32 / 65535.
}

fn sample(i: usize, j: usize) -> Vec3 {
    let edge = i == 0 || j == 0 || i == NX || j == NZ;
    let shift = |salt| {
        if edge {
            0.
        } else {
            (grain(i, j, salt) - 0.5) * 0.54
        }
    };
    let x = ((i as f32 + shift(41)) / NX as f32) * 2. - 1.;
    let z = ((j as f32 + shift(83)) / NZ as f32) * 2. - 1.;
    // A moving feed head leaves overlapping cones. Settle towards the side
    // plates and the two sloping gates at the ends.
    let run = (x.abs() - 0.42).abs();
    let ridge = 1. - (run * 1.26).min(1.);
    let depth = 0.60 + 0.17 * ridge + 0.15 * (1. - z.abs()) + 0.076 * grain(i, j, 113);
    Vec3::new(x * 44., depth, z * 10.2)
}

fn facet(buf: &mut RawTriBuf, v: [Vec3; 3], tone: f32) {
    let n = (v[1] - v[0]).cross(v[2] - v[0]).normalize();
    let first = buf.positions.len() as u32;
    for p in v {
        buf.positions.push(p.to_array());
        buf.normals.push(n.to_array());
        // Darker fines below fresh fracture surfaces.
        let value = tone * (0.68 + 0.32 * p.y);
        buf.colors
            .push([0.225 * value, 0.133 * value, 0.071 * value, 1.]);
    }
    buf.indices.extend([first, first + 1, first + 2]);
}

fn ore() -> RawTriBuf {
    let mut b = RawTriBuf::default();
    for j in 0..NZ {
        for i in 0..NX {
            let a = sample(i, j);
            let c = sample(i + 1, j + 1);
            let u = sample(i, j + 1);
            let v = sample(i + 1, j);
            let pair = if grain(i, j, 269) < 0.5 {
                [[a, u, c], [c, v, a]]
            } else {
                [[v, a, u], [u, c, v]]
            };
            for (k, face) in pair.into_iter().enumerate() {
                let fleck = grain(i, j, 179 + k as u32);
                facet(&mut b, face, 0.54 + fleck * (0.59 + 0.49 * fleck));
            }
        }
    }
    // Close the load even when a plate falls away. The visible triangles
    // and the silhouettes traced from a second light share this topology.
    let mut side = |a: Vec3, b1: Vec3| {
        let base = |p: Vec3| Vec3::new(p.x, 0., p.z);
        facet(&mut b, [b1, a, base(a)], 0.73);
        facet(&mut b, [base(a), base(b1), b1], 0.73);
    };
    for i in 0..NX {
        side(sample(i + 1, 0), sample(i, 0));
        side(sample(i, NZ), sample(i + 1, NZ));
    }
    for j in 0..NZ {
        side(sample(0, j), sample(0, j + 1));
        side(sample(NX, j + 1), sample(NX, j));
    }
    b.push_quad(
        [
            Vec3::new(-44., 0., -10.2),
            Vec3::new(44., 0., -10.2),
            Vec3::new(44., 0., 10.2),
            Vec3::new(-44., 0., 10.2),
        ],
        Vec3::NEG_Y,
        [0.08, 0.05, 0.034, 1.],
    );
    b
}

pub(super) fn sync(
    mut commands: Commands,
    scene: Res<Scene>,
    menu: Option<Res<frontend::Menu>>,
    visual: Option<Res<moving::Visual>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut pool: Local<Pool>,
    mut instances: Query<(&Load, &mut Transform, &mut Visibility)>,
) {
    let pool = &mut *pool;
    pool.poses.clear();
    if frontend::in_session(menu)
        && (scene.sim.rails.is_some() || scene.sim.published_rail.is_some())
    {
        for (id, u) in scene.sim.units.iter().enumerate() {
            if u.kind != RangeUnitKind::RailWagon || !u.status.alive {
                continue;
            }
            let Some((held, cap)) = scene.sim.tank_fill(id) else {
                continue;
            };
            if held == 0 || cap == 0 {
                continue;
            }
            let prev = visual.as_ref().and_then(|v| v.previous.get(id));
            let p = moving::visible(u, prev, &scene);
            let yaw = render::realtime::hull_rotation(p.up, p.yaw);
            if let Some(transform) = pose(p.pos, yaw, held as f32 / cap as f32) {
                pool.poses.push(transform);
            }
        }
    }
    for (Load(i), mut transform, mut vis) in &mut instances {
        if let Some(t) = pool.poses.get(*i) {
            transform.set_if_neq(*t);
            vis.set_if_neq(Visibility::Visible);
        } else {
            vis.set_if_neq(Visibility::Hidden);
        }
    }
    if pool.poses.len() <= pool.allocated {
        return;
    }
    let mesh = pool
        .mesh
        .get_or_insert_with(|| meshes.add(ore().into_mesh()));
    let material = pool.material.get_or_insert_with(|| {
        materials.add(StandardMaterial {
            metallic: 0.14,
            perceptual_roughness: 0.86,
            ..default()
        })
    });
    for i in pool.allocated..pool.poses.len() {
        commands.spawn((
            Load(i),
            reflectors::Structure,
            Mesh3d(mesh.clone()),
            MeshMaterial3d(material.clone()),
            pool.poses[i],
        ));
    }
    pool.allocated = pool.poses.len();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hopper_load_has_consistent_faces_and_stays_inside_both_bodies() {
        let geom = ore();
        let ray_mesh = geom.into_mesh();
        assert!(render::gas::water_rays::Surface::read(&ray_mesh).is_some());
        assert!(pose(Vec3::ZERO, Quat::IDENTITY, 0.).is_none());
        assert!(pose(Vec3::ZERO, Quat::IDENTITY, f32::NAN).is_none());
        let origin = Vec3::new(2400., 70., 900.);
        let rotation = Quat::from_rotation_y(0.8) * Quat::from_rotation_z(0.17);
        for q in [0.0001, 0.4, 1., 1.1] {
            let t = pose(origin, rotation, q).unwrap();
            for tri in geom.indices.chunks_exact(3) {
                let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| {
                    let p = t.transform_point(Vec3::from_array(geom.positions[i as usize]));
                    let v = rotation.inverse() * (p - origin);
                    assert!(v.x.abs() < 46. && v.z.abs() < 11. && (15.999..=30.001).contains(&v.y));
                    v
                });
                let n = (b - a).cross(c - a);
                let expected = Vec3::from_array(geom.normals[tri[0] as usize]) / t.scale;
                assert!(n.normalize().dot(expected.normalize()) > 0.999);
                let centre = (a + b + c) / 3.;
                if expected.y.abs() < 0.001 {
                    assert!(centre.dot(n) > 0.);
                } else if centre.y < 16.001 {
                    assert!(n.y < 0.);
                } else {
                    assert!(n.y > 0.);
                }
            }
        }
    }
}
