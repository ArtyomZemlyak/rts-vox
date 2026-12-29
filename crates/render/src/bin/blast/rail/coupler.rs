//! Drawgear joins adjacent car frames. Only the sliding shaft stretches.
//! Cast shoes and hinge pins keep their size through curves and changes of gap.
use super::*;
use voxel::unit::UnitBody;

#[derive(Clone, Copy)]
struct Socket {
    pivot: Vec3,
    rotation: Quat,
    twin: bool,
}

impl Socket {
    // All lengths here are dm. Sample the live drawgear pocket, not the
    // pristine template. A lost mounting must not move to a surviving plate.
    fn mount(
        kind: RangeUnitKind,
        body: &UnitBody,
        front: bool,
        pos: Vec3,
        hull: Quat,
    ) -> Option<Self> {
        use RangeUnitKind::*;
        let s = match body.mm {
            100 => 1.,
            200 => 2.,
            _ => return None,
        };
        let v = &body.vol;
        let length = f32::from(v.nx) * s;
        let width = f32::from(v.nz) * s;
        // The borer's rear drawbox is set back. On the other end use
        // the lower central spoke. The pilot on a motor slopes down.
        let (inset, y) = match (kind, front) {
            (RailBorer, false) => (4., 11.),
            (RailBorer, true) => (5., 11.),
            (RailLoco, true) => (s, 9.),
            (RailLoco, false) => (0., 11.),
            (RailDeck | RailWagon, _) => (0., 10.5),
            _ => return None,
        };
        let twin = ((width as u16 + 4) / 40) % 2 == 0;
        let z = if twin { 20. } else { 0. };
        let sign = if front { 1. } else { -1. };
        let x = sign * (length * 0.5 - inset);
        let cell = |p: f32| (p / s).floor() as usize;
        let supported = |offset| {
            v.try_get(
                cell(length * 0.5 + x - 0.5 * sign),
                cell(y),
                cell(width * 0.5 + offset),
            )
        };
        // On even-width banks there is no centre lane. A transverse
        // equalizer spans the two real pockets either side of the gap.
        (supported(z) && (!twin || supported(-z))).then_some(Self {
            pivot: pos + hull * Vec3::new(x, y, 0.),
            rotation: if front {
                hull
            } else {
                hull * Quat::from_rotation_y(std::f32::consts::PI)
            },
            twin,
        })
    }

    fn from_car(scene: &Scene, models: &moving::Visual, id: usize, front: bool) -> Option<Self> {
        let u = scene.sim.units.get(id)?;
        if !u.status.alive {
            return None;
        }
        let (pos, hull) = models.displayed_hull(id, u.kind, scene.generation)?;
        Self::mount(u.kind, &u.body, front, pos, hull)
    }
}

fn drawbar(a: Socket, b: Socket, limit: f32) -> Option<Transform> {
    let span = b.pivot - a.pivot;
    let length = span.length();
    // Reject a teleport, a folded train or a clamped, zero-length joint.
    if !(0.1..=limit).contains(&length)
        || span.dot((a.rotation * Vec3::X) - (b.rotation * Vec3::X)) < -0.5
    {
        return None;
    }
    let along = span / length;
    let up = (a.rotation * Vec3::Y) + (b.rotation * Vec3::Y);
    let side = along.cross(up).try_normalize()?;
    Some(Transform {
        translation: (a.pivot + b.pivot) * 0.5,
        rotation: Quat::from_mat3(&Mat3::from_cols(along, side.cross(along), side)),
        scale: Vec3::new(length, 1., 1.),
    })
}

fn neighbours(
    state: TrainState,
    mut cars: impl Iterator<Item = usize>,
    mut visit: impl FnMut(usize, usize),
) {
    if matches!(state, TrainState::Derailing | TrainState::DerailSettled) {
        return;
    }
    let Some(mut lead) = cars.next() else { return };
    for next in cars {
        // Pair before any liveness check. Never bridge over a dead middle car.
        if lead != next {
            visit(lead, next);
        }
        lead = next;
    }
}

#[derive(Default)]
struct Batch {
    mesh: Option<Handle<Mesh>>,
    allocated: usize,
    poses: Vec<Transform>,
}

// Three independent shared meshes, indexed by shaft, single and double shoe.
// Reserve the high-water mark and move existing instances in place.
#[derive(Default)]
pub(super) struct Pool {
    batches: [Batch; 3],
    material: Option<Handle<StandardMaterial>>,
}

#[derive(Component)]
pub(super) struct Fitting(usize, usize);

impl Pool {
    fn gather(&mut self, scene: &Scene, models: &moving::Visual) {
        let sim = &scene.sim;
        let tuning = match (&sim.published_rail, &sim.rails) {
            (Some(p), _) => &p.tuning,
            (None, Some(r)) => &r.tuning,
            (None, None) => return,
        };
        let mut connect = |lead, next| {
            let Some(a) = Socket::from_car(scene, models, lead, false) else {
                return;
            };
            let Some(b) = Socket::from_car(scene, models, next, true) else {
                return;
            };
            // Allow one lane change across a turnout and any surplus
            // longitudinal reservation on custom-length flatbeds.
            let mut limit = (tuning.coupler_gap_cells + tuning.lane_pitch_cells + 16) as f32;
            for id in [lead, next] {
                let u = &sim.units[id];
                if u.kind == RangeUnitKind::RailDeck {
                    let slots = u16::from(u.body.vol.nx) * (u.body.mm / 100) / 60;
                    limit +=
                        f32::from(slots) * (tuning.deck_slot_len_cells - 60).max(0) as f32 * 0.5;
                }
            }
            if let Some(shaft) = drawbar(a, b, limit) {
                self.batches[0].poses.push(shaft);
                for end in [a, b] {
                    self.batches[1 + usize::from(end.twin)]
                        .poses
                        .push(Transform::from_translation(end.pivot).with_rotation(end.rotation));
                }
            }
        };
        if let Some(pr) = &sim.published_rail {
            for t in &pr.trains {
                if t.car_units.len() >= 2
                    && t.lead_unit == t.car_units.first().copied()
                    && pr
                        .sections
                        .iter()
                        .any(|s| s.edge == t.edge && s.samples.len() >= 2)
                {
                    neighbours(t.state, t.car_units.iter().copied(), &mut connect);
                }
            }
        } else if let Some(rails) = &sim.rails {
            for t in rails.trains.iter().flatten() {
                let Some(Some(edge)) = rails.edges.get(usize::from(t.edge)) else {
                    continue;
                };
                if edge
                    .sections
                    .iter()
                    .any(|&s| rails.sections.get(s as usize).is_some_and(Option::is_some))
                {
                    neighbours(t.state, t.cars.iter().map(|c| c.unit_id), &mut connect);
                }
            }
        }
    }
}

pub(super) fn sync(
    mut commands: Commands,
    scene: Res<Scene>,
    menu: Option<Res<frontend::Menu>>,
    models: Option<Res<moving::Visual>>,
    mode: Res<PolygonModels>,
    mut pool: Local<Pool>,
    mut instances: Query<(&Fitting, &mut Transform, &mut Visibility)>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    // Check transitions even on a paused tick. No models, no track, no
    // source, or F3 all leave an empty pose list, hiding every old instance.
    for batch in &mut pool.batches {
        batch.poses.clear();
    }
    if mode.0 && frontend::in_session(menu) {
        if let Some(models) = models.as_deref() {
            pool.gather(&scene, models);
        }
    }
    for (Fitting(k, i), mut transform, mut visible) in &mut instances {
        if let Some(&pose) = pool.batches[*k].poses.get(*i) {
            transform.set_if_neq(pose);
            visible.set_if_neq(Visibility::Visible);
        } else {
            visible.set_if_neq(Visibility::Hidden);
        }
    }
    let Pool { batches, material } = &mut *pool;
    for (k, batch) in batches.iter_mut().enumerate() {
        if batch.allocated >= batch.poses.len() {
            continue;
        }
        let mesh = batch
            .mesh
            .get_or_insert_with(|| meshes.add(geometry(k).into_mesh()));
        let finish = material.get_or_insert_with(|| {
            materials.add(StandardMaterial {
                metallic: 0.64,
                perceptual_roughness: 0.38,
                ..default()
            })
        });
        for i in batch.allocated..batch.poses.len() {
            commands.spawn((
                Fitting(k, i),
                reflectors::Structure,
                Mesh3d(mesh.clone()),
                MeshMaterial3d(finish.clone()),
                batch.poses[i],
            ));
        }
        batch.allocated = batch.poses.len();
    }
}

type Metal = [f32; 4];
const GUN: Metal = [0.063, 0.077, 0.096, 1.];
const CAST: Metal = [0.155, 0.191, 0.23, 1.];
const STEEL: Metal = [0.49, 0.54, 0.6, 1.];
const LOCK: Metal = [0.79, 0.205, 0.046, 1.];

/// Machined octagonal stock with solid end caps. Cross-sections are in YZ.
/// Rotate the pin's section into XZ so it stands vertically through the fork.
fn octagon(buf: &mut RawTriBuf, axis: Quat, start: f32, end: f32, h: f32, w: f32, color: Metal) {
    let rim = |x| {
        let c = 0.56;
        [
            (1., c),
            (c, 1.),
            (-c, 1.),
            (-1., c),
            (-1., -c),
            (-c, -1.),
            (c, -1.),
            (1., -c),
        ]
        .map(|(y, z)| axis * Vec3::new(x, y * h, z * w))
    };
    let a = rim(start);
    let b = rim(end);
    let normal = axis * Vec3::X;
    for i in 0..8 {
        let j = (i + 1) % 8;
        buf.push_quad([a[i], a[j], b[j], b[i]], (a[j] - a[i]).cross(normal), color);
    }
    for i in [1, 3, 5] {
        buf.push_quad([a[0], a[i + 2], a[i + 1], a[i]], -normal, color);
        buf.push_quad([b[0], b[i], b[i + 1], b[i + 2]], normal, color);
    }
}

fn geometry(k: usize) -> RawTriBuf {
    let mut buf = RawTriBuf::default();
    let x = Quat::IDENTITY;
    if k == 0 {
        // Sliding drawbar. Keep each shoulder asymmetric to make the
        // chrome piston, wiper, orange retainer and black sleeve legible.
        octagon(&mut buf, x, -0.5, 0.5, 1.24, 1.5, STEEL);
        octagon(&mut buf, x, -0.49, 0.01, 1.82, 2.26, CAST);
        octagon(&mut buf, x, -0.18, -0.095, 1.98, 2.44, LOCK);
        octagon(&mut buf, x, -0.025, 0.07, 2.02, 2.5, GUN);
        octagon(&mut buf, x, 0.27, 0.49, 1.62, 2., GUN);
        octagon(&mut buf, x, 0.26, 0.325, 1.78, 2.12, STEEL);
    } else {
        // Faceplate, clevis cheeks and independent kingpin.
        if k == 2 {
            buf.push_box(Vec3::new(0.35, 0., 0.), Vec3::new(0.96, 1.78, 20.), CAST);
            for z in [-20., 20.] {
                buf.push_box(Vec3::new(0.25, 0., z), Vec3::new(1.47, 2.1, 2.15), GUN);
                buf.push_box(Vec3::new(1.8, 0., z), Vec3::new(0.19, 1.36, 1.65), LOCK);
            }
        }
        octagon(&mut buf, x, -1.35, 0.56, 2.59, 3.8, GUN);
        octagon(&mut buf, x, 0.49, 1.11, 2.28, 3.48, STEEL);
        for side in [-1., 1.] {
            buf.push_box(
                Vec3::new(0.82, 0., side * 2.83),
                Vec3::new(1.23, 1.72, 0.53),
                CAST,
            );
            buf.push_box(
                Vec3::new(1.28, 0., side * 3.43),
                Vec3::new(0.48, 1.04, 0.14),
                LOCK,
            );
        }
        let pin = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        octagon(&mut buf, pin, -2.83, 2.83, 1.17, 1.17, STEEL);
        octagon(&mut buf, pin, 2.78, 3.18, 1.48, 1.48, LOCK);
        octagon(&mut buf, pin, 3.17, 3.35, 0.82, 0.82, GUN);
    }
    buf
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel::unit::{rail_borer, rail_deck, rail_loco_bank, rail_wagon};
    use RangeUnitKind::*;

    #[test]
    fn coupler_meshes_have_closed_outward_faces() {
        for k in 0..3 {
            super::super::tests::assert_strictly_outward_winding(&geometry(k), "drawgear");
        }
    }

    #[test]
    fn coupler_mounts_fit_both_scales_and_require_the_actual_pockets() {
        for (kind, body, twin) in [
            (RailWagon, rail_wagon(), false),
            (RailBorer, rail_borer(), false),
            (RailLoco, rail_loco_bank(1), false),
            (RailLoco, rail_loco_bank(8), true),
            (RailDeck, rail_deck(2, 1), true),
            (RailDeck, rail_deck(7, 4), false),
        ] {
            for front in [true, false] {
                let end = Socket::mount(kind, &body, front, Vec3::ZERO, Quat::IDENTITY).unwrap();
                assert_eq!(end.twin, twin);
                assert_eq!(end.pivot.x > 0., front);
            }
        }
        let missing = UnitBody::new(1, 1, 1, 1);
        assert!(Socket::mount(RailLoco, &missing, false, Vec3::ZERO, Quat::IDENTITY).is_none());
        let mut deck = rail_deck(2, 1);
        deck.vol.set(0, 10, 18, false);
        assert!(Socket::mount(RailDeck, &deck, false, Vec3::ZERO, Quat::IDENTITY).is_none());
    }

    #[test]
    fn coupler_stays_pinned_on_a_banked_curve_and_rejects_bad_spans() {
        let a = Socket::mount(
            RailLoco,
            &rail_loco_bank(1),
            false,
            Vec3::ZERO,
            Quat::IDENTITY,
        )
        .unwrap();
        let rot = Quat::from_rotation_y(0.43) * Quat::from_rotation_z(-0.09);
        let b = Socket::mount(
            RailDeck,
            &rail_deck(3, 3),
            true,
            Vec3::new(-164.5, 0., 36.5),
            rot,
        )
        .unwrap();
        let t = drawbar(a, b, 66.).unwrap();
        assert!(t.transform_point(Vec3::X * -0.5).distance(a.pivot) < 1e-4);
        assert!(t.transform_point(Vec3::X * 0.5).distance(b.pivot) < 1e-4);
        assert!(drawbar(a, b, 1.).is_none());
        assert!(drawbar(a, a, 66.).is_none());
    }

    #[test]
    fn coupler_never_skips_a_dead_car_or_crosses_a_split() {
        let mut links = Vec::new();
        let mut keep = |a, b| {
            if a != 7 && b != 7 {
                links.push((a, b));
            }
        };
        neighbours(TrainState::Moving, [4, 7, 9, 10].into_iter(), &mut keep);
        neighbours(TrainState::Idle, [11, 12].into_iter(), &mut keep);
        neighbours(TrainState::Derailing, [4, 5].into_iter(), &mut keep);
        neighbours(TrainState::DerailSettled, [6, 8].into_iter(), &mut keep);
        assert_eq!(links, [(9, 10), (11, 12)]);
    }
}
