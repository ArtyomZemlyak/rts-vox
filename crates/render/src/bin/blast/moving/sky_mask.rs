//! Coarse solid-angle blockers for the separate terrain lighting pass.
//! Read the actual articulated poses *after* animation, never the next sim tick.
use super::*;
use render::gas::ground_detail::{classify_chassis, ChassisClass};
use render::gas::sky_mask::{Blocker, Builder, Sole};

// Derive contact from the occupied underside of fixed hulls. The reference
// switch is process-wide so a cached footprint stays valid between views.
fn contact_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("RTS_GROUNDING").as_deref() != Ok("0"))
}

#[derive(Clone, Copy, Debug)]
struct Shape {
    centre: Vec3,
    half: Vec2,
    height: f32,
}

impl Shape {
    fn blocker(self, pos: Vec3, rot: Quat, strength: f32) -> Option<Blocker> {
        Blocker::new(
            pos + rot * self.centre,
            rot,
            self.half,
            self.height,
            strength,
        )
    }

    fn place(self, b: &mut Builder, pos: Vec3, rot: Quat, strength: f32) {
        b.push(self.blocker(pos, rot, strength));
    }
}

// Use the lower occupied fifth of the shell. Barrels and antennas should not
// extend ground contact. Empty margins below the hull matter on walkers.
fn shell(body: &voxel::unit::UnitBody) -> Option<Shape> {
    let v = &body.vol;
    let scale = body.mm as f32 / voxel::unit::WORLD_MM as f32;
    let (nx, ny, nz) = (v.nx as usize, v.ny as usize, v.nz as usize);
    let mut lo = [nx, ny, nz];
    let mut hi = [0, 0, 0];
    for y in 0..ny {
        if y >= lo[1] + ny.div_ceil(5) {
            break;
        }
        for z in 0..nz {
            for (word, &bits) in v.col(y, z).iter().enumerate() {
                if bits == 0 {
                    continue;
                }
                let start = word * 64 + bits.trailing_zeros() as usize;
                let end = word * 64 + 64 - bits.leading_zeros() as usize;
                lo[0] = lo[0].min(start);
                hi[0] = hi[0].max(end.min(nx));
                lo[1] = lo[1].min(y);
                lo[2] = lo[2].min(z);
                hi[2] = hi[2].max(z + 1);
            }
        }
    }
    if lo[1] >= ny {
        return None;
    }
    let centre = Vec3::new(
        (lo[0] + hi[0]) as f32 - nx as f32,
        2. * lo[1] as f32,
        (lo[2] + hi[2]) as f32 - nz as f32,
    ) * (0.5 * scale);
    Some(Shape {
        centre,
        half: Vec2::new((hi[0] - lo[0]) as f32, (hi[2] - lo[2]) as f32) * (0.5 * scale),
        height: (ny - lo[1]) as f32 * scale * 0.78,
    })
}

#[derive(Default, Clone)]
struct Form {
    hull: Option<Shape>,
    pads: Vec<Shape>,
}

impl Form {
    fn new(u: &RangeUnit) -> Self {
        let body = &u.body;
        let mut hull = shell(body);
        let mut pads = vec![];
        if let Some(h) = hull
            .as_mut()
            .filter(|_| matches!(classify_chassis(u), ChassisClass::Tracked))
        {
            let v = &body.vol;
            let scale = body.mm as f32 / voxel::unit::WORLD_MM as f32;
            let (nx, ny, nz) = (v.nx as usize, v.ny as usize, v.nz as usize);
            // The tread turns up around the sprockets. The projected extent
            // of the flared shell must not make a black corner in that gap.
            let belly = (0..ny).find(|&y| v.get(nx / 2, y, nz / 2)).unwrap_or(ny);
            let low = ((belly as f32 * scale) - h.centre.y).clamp(0., h.height * 0.36);
            h.centre.y += low;
            h.height -= low;
            let mut rows: Vec<[usize; 4]> = Vec::new();
            for z in 0..nz {
                let mut x = 0;
                while x < nx {
                    if !v.get(x, 0, z) {
                        x += 1;
                        continue;
                    }
                    let first = x;
                    while x < nx && v.get(x, 0, z) {
                        x += 1;
                    }
                    if let Some(strip) = rows
                        .iter_mut()
                        .rev()
                        .find(|r| r[3] == z && r[0] == first && r[1] == x)
                    {
                        strip[3] = z + 1;
                    } else {
                        rows.push([first, x, z, z + 1]);
                    }
                }
            }
            // One or two pairs of tracks. Additional split pads can lose
            // some contact darkness after damage but never bridge a void.
            rows.sort_by_key(|r| std::cmp::Reverse((r[1] - r[0]) * (r[3] - r[2])));
            for [x0, x1, z0, z1] in rows.into_iter().take(4) {
                if (x1 - x0) * (z1 - z0) < 4 {
                    break;
                }
                let centre = Vec3::new(
                    (x0 + x1) as f32 - nx as f32,
                    0.,
                    (z0 + z1) as f32 - nz as f32,
                ) * (0.5 * scale);
                let half = Vec2::new((x1 - x0) as f32, (z1 - z0) as f32) * (0.5 * scale);
                let height = (half.y * 2.15).min(ny as f32 * scale * 0.48);
                pads.push(Shape {
                    centre,
                    half,
                    height,
                });
            }
        }
        Self { hull, pads }
    }
}

fn underside(body: &voxel::unit::UnitBody, shape: Shape) -> Option<Sole> {
    let pitch = body.mm as f32 / voxel::unit::WORLD_MM as f32;
    let v = &body.vol;
    let cells = [v.nx as usize, v.nz as usize];
    let y = (shape.centre.y / pitch).round() as usize;
    if y >= v.ny as usize {
        return None;
    }
    let origin = Vec2::new(v.nx as f32, v.nz as f32) * (-0.5 * pitch)
        - Vec2::new(shape.centre.x, shape.centre.z);
    Sole::new(shape.half, origin, pitch, cells, |x, z| v.get(x, y, z))
}

struct Entry {
    key: (u64, RangeUnitKind, u64, bool),
    form: Form,
    sole: Option<Sole>,
}

#[derive(Default)]
pub(crate) struct Occluders {
    builder: Builder,
    shells: Vec<Option<Entry>>,
}

pub(crate) fn publish(
    scene: Res<Scene>,
    visual: Res<Visual>,
    mut gas: ResMut<GasInput>,
    mut local: Local<Occluders>,
) {
    let Occluders { builder, shells } = &mut *local;
    if gas.ground_survey.is_none() || gas.params.world_quality.z <= 1.5 || gas.params.look.y >= 1. {
        gas.sky_mask = builder.finish();
        return;
    }
    shells.resize_with(scene.sim.units.len(), || None);
    for (id, (((u, frame), pose), cached)) in scene
        .sim
        .units
        .iter()
        .zip(&visual.frame_poses)
        .zip(&visual.pose_caches)
        .zip(shells)
        .enumerate()
    {
        if !u.status.alive {
            continue;
        }
        let fixed = scene.sim.is_immobile(id);
        let detailed = fixed && contact_enabled();
        let key = (scene.generation, u.kind, u.body.edit_rev(), detailed);
        if cached.as_ref().is_none_or(|e| e.key != key) {
            let form = Form::new(u);
            let sole = form.hull.filter(|_| detailed).and_then(|s| underside(&u.body, s));
            *cached = Some(Entry { key, form, sole });
        }
        let entry = cached.as_ref().unwrap();
        let form = &entry.form;
        for pad in &form.pads {
            pad.place(builder, frame.pos, frame.hull, 0.86);
        }
        let walking = !u.motion.feet.is_empty();
        if let Some(shape) = form.hull {
            let weight = match classify_chassis(u) {
                ChassisClass::Hover => 0.67,
                ChassisClass::Tracked => 0.73,
                ChassisClass::None if walking => 0.60,
                _ => 0.90,
            };
            // A turret travels with its flatcar. It must not stamp the
            // ground even if the car is stopped or the deck runs very low.
            let hull = shape.blocker(frame.pos, frame.hull, weight);
            if fixed {
                builder.push_grounded(hull, entry.sole.as_ref());
            } else {
                builder.push(hull);
            }
        }
        if !walking {
            continue;
        }
        let rigs = if pose.seg_studio {
            &pose.seg_rigs
        } else if let Some(r) = visual.rigs.get(frame.kind) {
            r
        } else {
            continue;
        };
        for (i, rig) in rigs.iter().enumerate() {
            let Some(seg) = rig.foot else {
                continue;
            };
            if u.seg_gone.get(seg).copied().unwrap_or(false) {
                continue;
            }
            let (pos, rot) = if let Some(leg) = frame.legs.get(i) {
                (
                    frame.pos + frame.hull * leg.foot.pos,
                    frame.hull * leg.foot.rot,
                )
            } else if let Some(tr) = frame.walker_segments.get(seg) {
                (tr.translation, tr.rotation)
            } else {
                continue;
            };
            let (lo, hi) = rig.sole.support_bounds();
            let half = Vec2::new(hi.x - lo.x, hi.z - lo.z) * 0.5 + Vec2::splat(0.5);
            let foot = Shape {
                centre: Vec3::new(0.5 * (hi.x + lo.x), lo.y, 0.5 * (hi.z + lo.z)),
                half,
                height: (half.max_element() * 1.25).clamp(2., 40.),
            };
            foot.place(builder, pos, rot, 0.88);
        }
    }
    gas.sky_mask = builder.finish();
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel::unit::{Part, UnitBody};

    #[test]
    fn tapered_tread_ends_do_not_project_as_ground_contact() {
        let tank = RangeUnit::of_kind(RangeUnitKind::Tank, [900, 250, 1010]);
        let form = Form::new(&tank);
        assert!(form.hull.unwrap().centre.y > 0.);
        assert_eq!(form.pads.len(), 2);
        for (i, pad) in form.pads.iter().enumerate() {
            assert_eq!(pad.centre, Vec3::new(-3., 0., [-12., 12.][i]));
            assert_eq!(pad.half, Vec2::new(25., 4.));
        }
    }

    #[test]
    fn grounding_first_occupied_slice_excludes_the_overhang_and_follows_yaw() {
        let mut body = UnitBody::new_scaled(48, 16, 16, 1, 200);
        // The ledge spans the full building width. Only the offset shoe
        // touches down, 40 cm above the lower bound of the body's grid.
        for z in 0..16 {
            for x in 0..48 {
                body.set(x, 3, z, Part::Armour);
                if (6..16).contains(&x) {
                    body.set(x, 2, z, Part::Armour);
                }
            }
        }
        let shape = shell(&body).unwrap();
        let sole = underside(&body, shape).unwrap();
        let rot = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        let pos = Vec3::splat(130.);
        let mut builder = Builder::default();
        builder.push_grounded(shape.blocker(pos, rot, 0.9), Some(&sole));
        let field = builder.finish();
        let pressure = field.groundings().tile(Vec2::ZERO, Vec2::splat(260.));
        assert!(pressure(pos + rot * Vec3::new(-26., 4., 0.)) > 0.99);
        assert_eq!(pressure(pos + rot * Vec3::new(26., 4., 0.)), 0.);
        assert_eq!(pressure(pos + Vec3::new(-26., 4., 0.)), 0.);
    }

    #[test]
    fn bottom_span_crosses_words_excludes_barrel_and_retains_air_gap() {
        let mut b = UnitBody::new_scaled(132, 12, 16, 1, 50);
        assert!(shell(&b).is_none());
        b.set(12, 3, 2, Part::Armour);
        b.set(66, 4, 12, Part::Armour);
        b.set(76, 5, 8, Part::Armour);
        b.set(131, 8, 8, Part::Armour);
        let s = shell(&b).unwrap();
        assert_eq!(s.centre, Vec3::new(-10.75, 1.5, -0.25));
        assert_eq!(s.half, Vec2::new(16.25, 2.75));
        assert!((s.height - 3.51).abs() < 0.0001);
    }
}
