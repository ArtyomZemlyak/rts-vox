//! Contact art for living colony attacks. Coordinates are 100 mm world cells.
//! Only completed surface / bore samples from the simulation may grow a branch.
//! The skin follows the displayed hull between ticks. Nothing writes back to it.
use super::*;
use super::mycelium::tissue::{self, Living};
use super::mycelium::ray_proxy::Plan;
use sim_core::blast::colony::{AttackKind, ContactView};
use std::collections::BTreeMap;
use std::f32::consts::TAU;

type Cell = [i32; 3];
const SKIN: usize = 0;
const WAX: usize = 1;
const SAP: usize = 2;
const LAYERS: usize = 3;
// Assaults::views appends up to 12 recent confirmations to 12 active attacks.
const MAX_CONTACTS: usize = 12 + 12;
const MAX_SURFACE: usize = 128;
const CLOSE: f32 = 205.;

pub fn install(app: &mut App) {
    app.add_systems(Update, sync.after(advance).after(moving::animate));
}

fn finishes(assets: &mut Assets<Living>) -> [Handle<Living>; LAYERS] {
    std::array::from_fn(|index| {
        let (roughness, reflectance, glow) = match index {
            SKIN => (0.68, 0.38, LinearRgba::BLACK),
            WAX => (0.31, 0.48, LinearRgba::rgb(0.09, 0.036, 0.005)),
            _ => (0.25, 0.45, LinearRgba::rgb(1.7, 0.53, 0.055)),
        };
        assets.add(tissue::material(StandardMaterial {
            metallic: 0.,
            perceptual_roughness: roughness,
            reflectance,
            emissive: glow,
            ..default()
        }, [0.24, 0.73, 0.88][index], [0.06, 0.055, 0.02][index]))
    })
}

#[derive(Default)]
struct Pool {
    generation: Option<u64>,
    finishes: Option<[Handle<Living>; LAYERS]>,
    contacts: BTreeMap<usize, Attachment>,
    plan_rays: Option<bool>,
}

#[derive(Default)]
struct Attachment {
    parts: [Option<(Entity, Handle<Mesh>)>; LAYERS],
    stamp: Option<Stamp>,
    pose: Option<Transform>,
    keep: bool,
}

#[derive(PartialEq)]
struct Stamp {
    tick: u32,
    revision: u64,
    close: bool,
    kind: AttackKind,
    captured: bool,
    progress: u16,
    end: Option<Cell>,
    bore: usize,
    anchor: Cell,
}

impl Attachment {
    fn clear(&mut self, commands: &mut Commands) {
        for (entity, _) in self.parts.iter_mut().filter_map(Option::take) {
            commands.entity(entity).despawn();
        }
    }

    fn publish(
        &mut self,
        commands: &mut Commands,
        meshes: &mut Assets<Mesh>,
        materials: &[Handle<Living>; LAYERS],
        layers: [Skin; LAYERS],
        pose: Transform,
    ) {
        for (i, mut skin) in layers.into_iter().enumerate() {
            let slot = &mut self.parts[i];
            if skin.indices.is_empty() {
                if let Some((entity, _)) = slot.take() {
                    commands.entity(entity).despawn();
                }
                continue;
            }
            let plan = skin.plan.take();
            let mesh = skin.mesh();
            if let Some((entity, handle)) = slot.as_ref() {
                if let Some(mut live) = meshes.get_mut(handle) {
                    *live = mesh;
                    if let Some(plan) = plan {
                        commands.entity(*entity).insert(plan);
                    }
                    continue;
                }
            }
            if let Some((entity, _)) = slot.take() {
                commands.entity(entity).despawn();
            }
            let handle = meshes.add(mesh);
            let id = commands
                .spawn((Mesh3d(handle.clone()), MeshMaterial3d(materials[i].clone()), pose))
                .id();
            if i != SAP { commands.entity(id).insert(super::reflectors::Secondary::Contact); }
            if let Some(plan) = plan { commands.entity(id).insert(plan); }
            *slot = Some((id, handle));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn sync(
    mut commands: Commands,
    scene: Res<Scene>,
    visual: Res<moving::Visual>,
    cameras: Query<&Transform, With<GasCamera>>,
    menu: Option<Res<frontend::Menu>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<Living>>,
    mut pool: Local<Pool>,
) {
    let view = scene
        .sim
        .colony_view()
        .filter(|v| !v.attacks.is_empty() && frontend::in_session(menu));
    if view.is_none() && pool.contacts.is_empty() {
        return;
    }
    let pool = &mut *pool;
    if pool.generation != Some(scene.generation) {
        for entry in pool.contacts.values_mut() {
            entry.clear(&mut commands);
        }
        pool.contacts.clear();
        pool.generation = Some(scene.generation);
    }
    for entry in pool.contacts.values_mut() {
        entry.keep = false;
    }
    if let Some(view) = view {
        let camera = cameras.iter().next().map(|t| t.translation);
        let plan_rays = *pool.plan_rays.get_or_insert_with(render::gas::water_rays::requested);
        let palette = pool.finishes.get_or_insert_with(|| finishes(&mut materials));
        for attack in view.attacks.iter().take(MAX_CONTACTS) {
            let id = attack.unit;
            let Some(unit) = scene.sim.units.get(id).filter(|u| u.status.alive) else {
                continue;
            };
            let Some(first) = attack.surface.first().copied() else {
                continue;
            };
            let entry = pool.contacts.entry(id).or_default();
            entry.keep = true;
            let distance = camera.map_or(0., |p| p.distance_squared(centre(first)));
            let limit = if entry.stamp.as_ref().is_some_and(|s| s.close) {
                CLOSE + 28.
            } else {
                CLOSE
            };
            let close = distance <= limit * limit;
            let physical = moving::pose(unit);
            let raw = render::realtime::hull_rotation(physical.up, physical.yaw);
            let (translation, displayed) = visual
                .displayed_hull(id, unit.kind, scene.generation)
                .unwrap_or((physical.pos, raw));
            let pose = Transform {
                translation,
                rotation: displayed * raw.inverse(),
                ..default()
            };
            let stamp = Stamp {
                tick: view.tick,
                close,
                revision: unit.revision,
                kind: attack.kind,
                captured: attack.captured,
                progress: attack.progress,
                end: attack.surface.last().copied(),
                bore: attack.bore.len(),
                anchor: attack.anchor,
            };
            if entry.stamp.as_ref() != Some(&stamp) {
                let allied = scene.sim.battle_mode().then(|| scene.sim.allied(id));
                let paint = Vec3::from(witness::body_tint(allied, id));
                let art = assemble(
                    attack,
                    view.tick,
                    close,
                    paint,
                    physical.pos,
                    unit.body.mm as f32 / 100.,
                    plan_rays,
                    |p| unit.solid(p),
                );
                entry.publish(&mut commands, &mut meshes, palette, art, pose);
                entry.stamp = Some(stamp);
            }
            if entry.pose != Some(pose) {
                for (entity, _) in entry.parts.iter().flatten() {
                    commands.entity(*entity).insert(pose);
                }
                entry.pose = Some(pose);
            }
        }
    }
    pool.contacts.retain(|_, entry| {
        if !entry.keep {
            entry.clear(&mut commands);
        }
        entry.keep
    });
}

fn centre(p: Cell) -> Vec3 {
    Vec3::from(p.map(|n| n as f32 + 0.5))
}

fn pigment(rgb: u32) -> Vec3 {
    let c = LinearRgba::from(Color::srgb_u8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8));
    Vec3::new(c.red, c.green, c.blue)
}

#[derive(Default)]
struct Skin {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    colors: Vec<[f32; 4]>,
    indices: Vec<u32>,
    plan: Option<Plan>,
}

impl Skin {
    fn mesh(self) -> Mesh {
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
        );
        // Fuse the grain to the plate even when the hull rotates.
        let xy: Vec<_> = self.positions.iter().map(|p| [p[0], p[1]]).collect();
        let z: Vec<_> = self.positions.iter().map(|p| [p[2], 0.]).collect();
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, xy);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, z);
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.positions);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals);
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, self.colors);
        mesh.insert_indices(Indices::U32(self.indices));
        mesh
    }

    fn vertex(&mut self, p: Vec3, n: Vec3, color: Vec3) -> u32 {
        let index = self.positions.len() as u32;
        self.positions.push(p.to_array());
        self.normals.push(n.to_array());
        self.colors.push(color.extend(1.).to_array());
        index
    }

    fn face(&mut self, a: u32, b: u32, c: u32) {
        let p = |i: u32| Vec3::from(self.positions[i as usize]);
        let n = |i: u32| Vec3::from(self.normals[i as usize]);
        let cross = (p(b) - p(a)).cross(p(c) - p(a));
        if cross.length_squared() <= 1e-14 {
            return;
        }
        // On a folded plate the inner side of a strand can turn back on itself.
        let indices = if cross.dot(n(a) + n(b) + n(c)) >= 0. {
            [a, b, c]
        } else {
            [a, c, b]
        };
        self.indices.extend(indices);
    }
}

#[derive(Clone, Copy)]
struct Joint {
    p: Vec3,
    up: Vec3,
    radius: f32,
    tint: Vec3,
}

fn perpendicular(tangent: Vec3, up: Vec3) -> Vec3 {
    (up - tangent * up.dot(tangent))
        .try_normalize()
        .unwrap_or_else(|| {
            let axis = if tangent.y.abs() < 0.85 { Vec3::Y } else { Vec3::X };
            tangent.cross(axis).normalize()
        })
}

impl Skin {
    /// Sweep a ribbed, lenticular section in a transported contact frame.
    /// The crest is wet and pale, the margins recede against the plate.
    fn grow(&mut self, path: &[Joint], sides: u32, height: f32, phase: f32) {
        if path.len() < 2 {
            return;
        }
        if let Some(plan) = &mut self.plan {
            plan.contact(path.len(), sides);
        }
        let mut prior = None;
        let mut axis = Vec3::X;
        let mut last = 0;
        let mut distance = 0.;
        for (i, joint) in path.iter().enumerate() {
            let a = path[i.saturating_sub(1)];
            let b = path[(i + 1).min(path.len() - 1)];
            let length = joint.p.distance(a.p);
            distance += length;
            axis = (b.p - a.p).normalize_or(axis);
            let mut up = perpendicular(axis, joint.up);
            if let Some(old) = prior {
                let transported = perpendicular(axis, old);
                if up.dot(transported) < 0. {
                    up = -up;
                }
                up = transported.lerp(up, 0.42).normalize_or(up);
            }
            prior = Some(up);
            let side = axis.cross(up).normalize_or(Vec3::Z);
            let slope = (b.radius - a.radius) / (length + b.p.distance(joint.p)).max(0.001);
            let start = self.positions.len() as u32;
            for j in 0..sides {
                let angle = TAU * j as f32 / sides as f32;
                let (s, c) = angle.sin_cos();
                let groove = angle * 3. + phase + distance * 0.55;
                let (wave, ridge) = groove.sin_cos();
                let radius = joint.radius * (1. + 0.092 * ridge);
                let offset = (height * c * up + s * side) * radius;
                let normal = (up * ((c - 0.25 * wave * s) / height) + side * (s + 0.25 * wave * c)
                    - axis * slope)
                    .normalize_or(up);
                let color = joint.tint * (0.70 + 0.15 * ridge + 0.14 * c);
                self.vertex(joint.p + offset, normal, color);
            }
            if i == 0 {
                let root = self.vertex(joint.p, -axis, joint.tint * 0.53);
                for j in 0..sides {
                    self.face(root, start + (j + 1) % sides, start + j);
                }
            } else {
                for j in 0..sides {
                    let k = (j + 1) % sides;
                    self.face(last + j, last + k, start + k);
                    self.face(last + j, start + k, start + j);
                }
            }
            last = start;
        }
        let tip = path[path.len() - 1];
        let end = self.vertex(tip.p + axis * tip.radius * 0.35, axis, tip.tint);
        for j in 0..sides {
            self.face(end, last + j, last + (j + 1) % sides);
        }
    }

    /// Offset shoulders and a recessed basal neck distinguish these from spheres.
    fn kernel(&mut self, base: Joint, along: Vec3, phase: f32, close: bool) {
        let r = base.radius;
        let side = base.up.cross(along);
        let path = [
            (-1.12, 0.19),
            (-0.68, 0.63),
            (-0.26, 0.89),
            (0.19, 0.98),
            (0.68, 0.67),
            (1.01, 0.14),
        ]
        .map(|(x, scale)| Joint {
            p: base.p
                + along * (x * r * 1.28)
                + base.up * (scale * r * 0.26)
                + side * (x * x * r * 0.21 * phase.cos()),
            radius: r * scale,
            tint: base.tint * (0.74 + 0.24 * scale),
            ..base
        });
        self.grow(&path, if close { 10 } else { 6 }, 0.78, phase);
    }

    fn finger(&mut self, base: Joint, span: Vec3, bend: Vec3, tip: Vec3, phase: f32) {
        let line = [0., 0.18, 0.39, 0.68, 0.88, 1.].map(|t| Joint {
            p: base.p + span * t + bend * (4. * t * (1. - t)),
            radius: base.radius * (1. - 0.94 * t),
            tint: base.tint.lerp(tip, t),
            ..base
        });
        self.grow(&line, 6, 0.75, phase);
    }
}

/// A published sample is on the exterior, with rounding at 100 mm.
/// Estimate the local free side from this unit's actual occupancy. A missing
/// plate must split the run instead of leaving a suspended cable across it.
fn surface(cell: Cell, solid: &impl Fn(Cell) -> bool) -> Option<(Vec3, Vec3)> {
    let point = centre(cell);
    let inside = solid(cell);
    let mut normal = Vec3::ZERO;
    let mut first = None;
    for axis in [IVec3::X, IVec3::Y, IVec3::Z] {
        for d in [axis, -axis] {
            if solid((IVec3::from(cell) + d).to_array()) != inside {
                let n = d.as_vec3() * if inside { 1. } else { -1. };
                normal += n;
                first.get_or_insert(n);
            }
        }
    }
    let normal = normal.normalize_or(first?);
    let offset = if inside { 0.54 } else { -0.37 };
    Some((point + normal * offset, normal))
}

fn colour_wave(distance: f32, phase: f32) -> f32 {
    (0.5 + 0.5 * (distance * 0.78 - phase).cos()).powi(5)
}

/// Round a single *connected* series of confirmed contacts. A quadratic
/// stays in the convex hull of the two adjacent edges and moves its samples
/// by less than half a cell. The endpoints at cuts and bores stay fixed.
/// Share the close-up ring allowance across every split of this attachment.
fn round_contact(path: &[Joint], spare: &mut usize) -> Vec<Joint> {
    let mut out = Vec::with_capacity(path.len() + path.len().min(*spare));
    for (i, &sample) in path.iter().enumerate() {
        if i == 0 || i + 1 == path.len() {
            out.push(sample);
            continue;
        }
        let a = path[i-1];
        let b = path[i+1];
        let incoming = a.p - sample.p;
        let outgoing = b.p - sample.p;
        let bend = incoming.normalize_or_zero().dot(outgoing.normalize_or_zero());
        // Stay on the known plate at a reversal or across opposite faces.
        if bend > 0.85 || a.up.dot(b.up) < -0.4 {
            out.push(sample);
            continue;
        }
        let u = (incoming * 0.47).clamp_length_max(0.71);
        let v = (outgoing * 0.47).clamp_length_max(0.71);
        let at = |t: f32| {
            let left = (1.-t)*(1.-t);
            let right = t*t;
            let up = sample.up + (a.up-sample.up)*(left*0.47)
                + (b.up-sample.up)*(right*0.47);
            Joint {
                p: sample.p + u*left + v*right,
                up: up.normalize_or(sample.up),
                ..sample
            }
        };
        if *spare != 0 && bend > -0.93 {
            out.push(at(0.2));
            out.push(at(0.8));
            *spare -= 1;
        } else {
            out.push(at(0.5));
        }
    }
    out
}

struct Brush {
    close: bool,
    step: f32,
    phase: f32,
    strength: f32,
    captured: bool,
    kind: AttackKind,
    shadow: Vec3,
    chitin: Vec3,
    ivory: Vec3,
    honey: Vec3,
    light: Vec3,
}

impl Brush {
    fn for_contact(attack: &ContactView, close: bool, tick: u32, paint: Vec3, pitch: f32) -> Self {
        let phase = TAU * ((tick % 46) as f32 / 46. + (attack.unit % 13) as f32 / 13.);
        Self {
            close,
            kind: attack.kind,
            captured: attack.captured,
            step: pitch.clamp(1., 5.),
            phase,
            strength: attack.progress as f32 / u16::MAX as f32,
            shadow: pigment(0x533427).lerp(paint, 0.13),
            chitin: pigment(0x83523B),
            ivory: pigment(0xF5DFAD),
            honey: pigment(0xDA872E),
            light: pigment(0xFFC75B).lerp(pigment(0xFFF2B3), if attack.captured { 0.64 } else { 0.17 }),
        }
    }

    fn width(&self) -> f32 {
        let mode = match self.kind {
            AttackKind::Bind => 0.39,
            AttackKind::Bore => 0.33,
            AttackKind::Seize => 0.48,
        };
        (mode + 0.18 * self.strength + if self.captured { 0.11 } else { 0. }) * self.step.sqrt().min(1.55)
    }

    fn draw_run(&self, dst: &mut [Skin; LAYERS], path: &[Joint], buds: &mut usize, spare: &mut usize) {
        if path.len() < 2 {
            return;
        }
        let path = round_contact(path, spare);
        let mut crest = Vec::with_capacity(path.len());
        let mut cord = Vec::with_capacity(path.len());
        let mut dist = 0.;
        let mut next_bud = 3.5;
        for (i, &sample) in path.iter().enumerate() {
            let a = path[i.saturating_sub(1)];
            let b = path[(i + 1).min(path.len() - 1)];
            dist += sample.p.distance(a.p);
            let wave = colour_wave(dist, self.phase);
            let tangent = perpendicular(sample.up, b.p - a.p);
            let side = sample.up.cross(tangent);
            let weave = (dist * 0.87).sin();
            let radius = sample.radius * (1. + 0.17 * wave + 0.095 * (dist * 1.42).cos());
            let p = sample.p;
            let up = (sample.up * 2. + a.up + b.up).normalize_or(sample.up);
            let root = Joint {
                p: p + up * (0.26 * radius),
                up,
                radius,
                tint: self.chitin.lerp(self.ivory, 0.19 + 0.28 * wave),
            };
            cord.push(root);
            let highlight = root.p + side * (weave * radius * 0.47) + up * (radius * 0.456);
            crest.push(Joint {
                p: highlight,
                up,
                radius: radius * (0.37 + 0.095 * wave),
                tint: self.ivory.lerp(self.honey, 0.25 + 0.59 * wave),
            });
            if dist >= next_bud && i + 1 < path.len() && *buds < 9 {
                let sign = if *buds % 2 == 0 { 1. } else { -1. };
                let wing = side * sign;
                let knot = Joint {
                    p: highlight + wing * (radius * 0.57),
                    up,
                    radius: radius * 0.78,
                    tint: self.honey.lerp(self.ivory, wave),
                };
                dst[WAX].kernel(knot, tangent, self.phase, self.close);
                if self.close {
                    let fork = Joint {
                        radius: radius * 0.32,
                        tint: self.ivory,
                        ..knot
                    };
                    dst[SKIN].finger(
                        fork,
                        (wing * 2.6 - tangent * 1.13 - up * 0.7) * radius,
                        (tangent * 0.73 + up * 0.35) * radius,
                        self.chitin,
                        0.7,
                    );
                    dst[WAX].finger(
                        Joint {
                            radius: radius * 0.14,
                            ..fork
                        },
                        (wing * 2. - tangent * 2.16 - up * 0.64) * radius,
                        (-tangent * 0.6 + up * 0.36) * radius,
                        self.honey,
                        0.4,
                    );
                }
                next_bud = dist + if self.close { 5.8 } else { 14. };
                *buds += 1;
            }
        }
        dst[SKIN].grow(&cord, if self.close { 11 } else { 6 }, 0.59, 0.72);
        dst[WAX].grow(&crest, if self.close { 7 } else { 5 }, 0.82, 1.22);
    }

    fn focus(&self, dst: &mut [Skin; LAYERS], tip: Joint, forward: Vec3, open: bool) {
        let up = tip.up;
        let along = perpendicular(up, forward);
        let side = up.cross(along);
        let size = match self.kind {
            AttackKind::Bind => 1.38,
            AttackKind::Bore => 1.78,
            AttackKind::Seize => 2.06,
        };
        let r = tip.radius * size;
        let pulse = 1. + 0.041 * self.phase.sin();
        let seat = Joint {
            p: tip.p + up * (r * 0.15),
            up,
            radius: r * pulse,
            tint: self.shadow.lerp(self.chitin, 0.68),
        };
        if open {
            // Leave the deleted armour visible between the jaws. Each half
            // carries its own root on the lip of the physical opening.
            for sign in [-1., 1.] {
                let heel = Joint {
                    p: seat.p + side * (r * 0.84 * sign),
                    radius: 0.59 * r,
                    ..seat
                };
                dst[SKIN].kernel(heel, along, 0.5, self.close);
            }
        } else {
            dst[SKIN].kernel(seat, along, 0.5, self.close);
        }
        // Irregular paired folds grow along the feeding direction. The central
        // split closes over intact armour, and opens only at a verified cut.
        for sign in [-1., 1.] {
            let span = side * sign;
            let shell = Joint {
                p: seat.p
                    + span * r * (if open { 0.78 } else { 0.46 })
                    + up * r * 0.52
                    + along * (r * 0.21 * sign),
                radius: r * (0.63 + sign * 0.05),
                tint: self.ivory.lerp(self.honey, 0.17 + sign * 0.08),
                ..seat
            };
            let direction = (along + span * 0.29).normalize();
            dst[WAX].kernel(shell, direction, 0.85 * sign, self.close);
            if self.close {
                let seam = Joint {
                    p: shell.p + up * (0.53 * r),
                    radius: r * 0.116,
                    tint: self.chitin,
                    ..shell
                };
                dst[SKIN].finger(
                    seam,
                    (-along * 1.33 + span * 0.52 - up * 0.95) * r,
                    (up * 0.18 - span * 0.32) * r,
                    self.honey,
                    1.,
                );
                // Split tarsi curl down onto the contact plate.
                for i in 0..3 {
                    let f = i as f32;
                    let claw = Joint {
                        p: shell.p + along * ((0.48 - 0.44 * f) * r),
                        radius: r * (0.23 - 0.035 * f),
                        tint: self.ivory,
                        ..shell
                    };
                    dst[SKIN].finger(
                        claw,
                        (span * (1.15 + f * 0.16) + along * (0.89 - 0.88 * f) - up * 0.66) * r,
                        (span * 0.24 + up * (0.48 - 0.08 * f) - along * 0.17) * r,
                        self.shadow,
                        sign,
                    );
                }
            }
        }
        let pearl = Joint {
            p: seat.p + up * (r * 0.98) - along * r * 0.31 + side * r * (if open { 0.76 } else { 0. }),
            radius: r
                * (if self.captured {
                    0.71
                } else {
                    0.32 + 0.16 * self.strength
                }),
            tint: self.light,
            ..seat
        };
        dst[SAP].kernel(pearl, along, self.phase, self.close);
        if self.captured {
            // A folded fan is reserved for a confirmed takeover. High progress
            // alone must never display a captured silhouette.
            for j in -2..=2 {
                let offset = j as f32;
                let axis = (up + side * (offset * 0.42) - along * 0.47).normalize();
                let height = (1.94 - 0.24 * offset.abs()) * r;
                let pod = Joint {
                    p: seat.p + axis * height,
                    up: along,
                    radius: r * (0.42 - 0.053 * offset.abs()),
                    tint: self.ivory.lerp(self.honey, 0.28 + 0.13 * offset),
                };
                dst[WAX].kernel(pod, axis, offset, self.close);
                dst[SKIN].finger(
                    Joint {
                        radius: r * 0.27,
                        ..seat
                    },
                    axis * height,
                    (-along + side * (offset * 0.48)) * r * 0.41,
                    self.ivory,
                    0.25,
                );
            }
        }
    }

    /// Stop at the first remaining solid or hidden sample. A deep path cannot
    /// leak through the far side of the hull or paint a black hole over a plate.
    fn exposed_bore(
        &self,
        dst: &mut [Skin; LAYERS],
        tip: Joint,
        cells: &[Cell],
        origin: Vec3,
        solid: &impl Fn(Cell) -> bool,
    ) -> bool {
        if self.kind == AttackKind::Bind {
            return false;
        }
        let mut line = Vec::with_capacity(4);
        line.push(Joint {
            p: tip.p + tip.up * (tip.radius * 0.61),
            radius: tip.radius * 0.71,
            tint: self.honey,
            ..tip
        });
        for &cell in cells.iter().take(3) {
            if solid(cell) {
                break;
            }
            let p = centre(cell) - origin;
            let span = p - tip.p;
            if span.length() > self.step * 2.4 + 0.75 || span.dot(tip.up) > 0.85 {
                break;
            }
            let start = line.last().unwrap().p;
            if start.distance_squared(p) <= 0.01 {
                continue;
            }
            // The depth test still runs normally. Reject a coarse sample that
            // would skip a thin intervening plate before creating its geometry.
            let samples = (start.distance(p) * 2.).ceil() as usize;
            if (1..samples).any(|i| {
                let q = start.lerp(p, i as f32 / samples as f32) + origin;
                solid(q.floor().as_ivec3().to_array())
            }) {
                break;
            }
            line.push(Joint {
                p,
                radius: tip.radius * 0.43,
                tint: self.shadow,
                ..tip
            });
        }
        if line.len() == 1 {
            return false;
        }
        dst[WAX].grow(&line, if self.close { 9 } else { 5 }, 0.85, self.phase);
        true
    }
}

#[allow(clippy::too_many_arguments)]
fn assemble(
    attack: &ContactView,
    tick: u32,
    close: bool,
    paint: Vec3,
    origin: Vec3,
    pitch: f32,
    plan_rays: bool,
    solid: impl Fn(Cell) -> bool,
) -> [Skin; LAYERS] {
    let mut dst = std::array::from_fn(|i| Skin {
        plan: (plan_rays && i != SAP).then(Plan::default),
        ..Skin::default()
    });
    let brush = Brush::for_contact(attack, close, tick, paint, pitch);
    let mut run: Vec<Joint> = Vec::with_capacity(attack.surface.len().min(MAX_SURFACE));
    let mut last_pair = None;
    let mut root = None;
    let mut buds = 0;
    let mut spare = if close { 16 + MAX_SURFACE.saturating_sub(attack.surface.len()) } else { 0 };
    let radius = brush.width();
    for (index, &cell) in attack.surface.iter().take(MAX_SURFACE).enumerate() {
        let point = surface(cell, &solid).map(|(p, up)| Joint {
            p: p - origin,
            up,
            radius,
            tint: brush.chitin,
        });
        if run.last().is_some_and(|prev| {
            point.is_none_or(|next| {
                next.p.distance(prev.p) > brush.step * 1.9 + 1. || prev.up.dot(next.up) < -0.49
            })
        }) {
            brush.draw_run(&mut dst, &run, &mut buds, &mut spare);
            run.clear();
        }
        let Some(sample) = point else { continue };
        if run.last().is_some_and(|a| a.p.distance_squared(sample.p) < 0.04) {
            continue;
        }
        if index == 0 {
            root = Some(sample);
        }
        let forward = run
            .last()
            .map_or_else(|| perpendicular(sample.up, Vec3::X), |prev| sample.p - prev.p);
        last_pair = Some((sample, forward));
        run.push(sample);
    }
    brush.draw_run(&mut dst, &run, &mut buds, &mut spare);
    if let Some(start) = root {
        let span = centre(attack.anchor) - origin - start.p;
        if (0.4..=5.5).contains(&span.length()) && span.dot(start.up) > -0.75 {
            let curve = start.up * (span.length() * 0.22) + Vec3::NEG_Y * (span.length() * 0.09);
            dst[SKIN].finger(start, span, curve, brush.ivory, 0.58);
        }
    }
    if let Some((tip, forward)) = last_pair {
        let open = brush.exposed_bore(&mut dst, tip, &attack.bore, origin, &solid);
        brush.focus(&mut dst, tip, forward, open);
    }
    dst
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attack(kind: AttackKind, length: usize) -> ContactView {
        ContactView {
            unit: 2,
            anchor: [0, 2, 0],
            kind,
            progress: u16::MAX,
            captured: false,
            surface: (0..length).map(|i| [i as i32, 1, 0]).collect(),
            bore: vec![],
        }
    }

    fn plane(q: Cell) -> bool {
        q[1] <= 0
    }

    fn render(a: &ContactView, close: bool) -> [Skin; LAYERS] {
        assemble(a, 7, close, Vec3::splat(0.22), Vec3::ZERO, 2., false, plane)
    }

    fn count(layers: &[Skin; LAYERS]) -> usize {
        layers.iter().map(|s| s.positions.len()).sum()
    }

    fn check(layers: &[Skin; LAYERS]) {
        for s in layers {
            assert!(!s.indices.is_empty());
            assert_eq!(s.indices.len() % 3, 0);
            assert_eq!(s.positions.len(), s.normals.len());
            assert_eq!(s.positions.len(), s.colors.len());
            for i in 0..s.positions.len() {
                assert!(Vec3::from(s.positions[i]).is_finite());
                assert!((Vec3::from(s.normals[i]).length() - 1.).abs() < 0.001);
                assert!(s.colors[i].iter().all(|v| v.is_finite() && *v >= 0.));
                assert_eq!(s.colors[i][3], 1.);
            }
            for triangle in s.indices.chunks_exact(3) {
                let [a, b, c] = [triangle[0], triangle[1], triangle[2]].map(|i| i as usize);
                let p = |i: usize| Vec3::from(s.positions[i]);
                let n = |i: usize| Vec3::from(s.normals[i]);
                let cross = (p(b) - p(a)).cross(p(c) - p(a));
                assert!(cross.length_squared() > 1e-14);
                assert!(cross.dot(n(a) + n(b) + n(c)) >= 0.);
            }
        }
    }

    #[test]
    fn mycelium_contact_bends_within_support_and_keeps_material_anchored() {
        let make = |p| Joint { p, up: Vec3::Y, radius: 0.43, tint: Vec3::ONE };
        let path = [make(Vec3::ZERO), make(2.*Vec3::X), make(2.*Vec3::X+2.*Vec3::Z)];
        let mut spare = 1;
        let curved = round_contact(&path, &mut spare);
        assert_eq!(curved.len(), 4);
        assert_eq!(spare, 0);
        assert_eq!(curved[0].p, path[0].p);
        assert_eq!(curved[3].p, path[2].p);
        assert!(curved[1].p.x < curved[2].p.x && curved[1].p.z < curved[2].p.z);
        assert!(curved[1..=2].iter().all(|j| j.p.distance(path[1].p) < 0.5));
        assert_eq!(round_contact(&path, &mut spare).len(), 3);
        let mut skin = Skin::default();
        skin.grow(&curved, 8, 0.72, 0.1);
        let points = skin.positions.clone();
        let mesh = skin.mesh();
        use bevy::mesh::VertexAttributeValues::Float32x2;
        let Some(Float32x2(xy)) = mesh.attribute(Mesh::ATTRIBUTE_UV_0) else { panic!("local xy") };
        let Some(Float32x2(z)) = mesh.attribute(Mesh::ATTRIBUTE_UV_1) else { panic!("local z") };
        for (i, p) in points.iter().enumerate() {
            assert_eq!([xy[i][0], xy[i][1], z[i][0]], *p);
        }
    }

    #[test]
    fn exposed_faces_follow_plate_normals_and_do_not_rebuild_missing_material() {
        assert_eq!(surface([3, 1, 0], &plane).unwrap().1, Vec3::Y);
        assert_eq!(surface([3, 0, 0], &plane).unwrap().1, Vec3::Y);
        assert_eq!(surface([0, 0, 0], &|p| p[2] >= 0).unwrap().1, Vec3::NEG_Z);
        assert_eq!(surface([0, 0, 0], &|_| false), None);
        let a = attack(AttackKind::Bind, 18);
        let lost = assemble(&a, 1, true, Vec3::ONE, Vec3::ZERO, 1., false, |_| false);
        assert_eq!(count(&lost), 0);
        let cut = assemble(&a, 1, true, Vec3::ONE, Vec3::ZERO, 1., false, |p| {
            plane(p) && !(4..=12).contains(&p[0])
        });
        check(&cut);
        for skin in cut {
            assert!(skin.positions.iter().all(|p| !(6.0..11.0).contains(&p[0])));
        }
    }

    #[test]
    fn bore_requires_completed_open_cells_and_stops_at_an_intact_plate() {
        let mut a = attack(AttackKind::Bore, 9);
        let closed = render(&a, true);
        a.bore = vec![[8, 0, 0], [8, -1, 0], [8, -2, 0]];
        let blocked = render(&a, true);
        assert_eq!(closed[WAX].positions, blocked[WAX].positions);
        let brush = Brush::for_contact(&a, true, 7, Vec3::ZERO, 2.);
        let tip = Joint {
            p: Vec3::new(8.5, 1.13, 0.5),
            up: Vec3::Y,
            radius: 0.5,
            tint: Vec3::ONE,
        };
        let mut one = std::array::from_fn(|_| Skin::default());
        assert!(brush.exposed_bore(&mut one, tip, &a.bore, Vec3::ZERO, &|p| p[1] < 0));
        assert!(one[WAX].positions.iter().all(|p| p[1] > 0.));
        let mut missing = std::array::from_fn(|_| Skin::default());
        assert!(!brush.exposed_bore(&mut missing, tip, &[], Vec3::ZERO, &plane));
        assert!(missing[WAX].indices.is_empty());
    }

    #[test]
    fn progress_cannot_forge_a_takeover_or_a_stretched_ground_link() {
        let mut a = attack(AttackKind::Seize, 12);
        a.anchor = [3000, -2000, 1000];
        let before = render(&a, true);
        check(&before);
        assert!(before[SKIN]
            .positions
            .iter()
            .all(|p| Vec3::from(*p).length() < 25.));
        a.captured = true;
        let after = render(&a, true);
        check(&after);
        assert!(count(&after) > count(&before));
        let same = render(&a, true);
        for i in 0..LAYERS {
            assert_eq!(after[i].positions, same[i].positions);
            assert_eq!(after[i].indices, same[i].indices);
        }
    }

    #[test]
    fn mycelium_thirteenth_contact_follows_moving_armour_after_capture() {
        // The simulation can publish 12 active attacks followed by receipts.
        let mut contacts: Vec<_> = (0..13)
            .map(|unit| {
                let mut a = attack(AttackKind::Bind, 12);
                a.unit = unit;
                a
            })
            .collect();
        contacts[12].kind = AttackKind::Seize;
        contacts[12].captured = true;
        contacts[12].anchor = contacts[12].surface[0];
        let a = contacts.iter().take(MAX_CONTACTS).find(|a| a.captured).unwrap();
        assert_eq!(a.unit, 12);
        let before = render(a, true);
        check(&before);
        let mut moved = (*a).clone();
        for p in &mut moved.surface {
            p[0] += 1024;
            p[2] += 512;
        }
        moved.anchor = moved.surface[0];
        let shifted = assemble(&moved, 7, true, Vec3::splat(0.22),
            Vec3::new(1024., 0., 512.), 2., false, plane);
        // Local mesh must stay on the same plate under a large translation.
        for (local, translated) in before.iter().zip(&shifted) {
            assert_eq!(local.indices, translated.indices);
            assert_eq!(local.positions, translated.positions);
        }
    }

    #[test]
    fn mycelium_contact_proxy_fits_a_crowded_hull_without_changing_the_draw_mesh() {
        use render::gas::water_rays::Surface;
        let mut total = [0usize; 2];
        // Exercise all 16 extra close rings, nine buds and a confirmed fan.
        // Count two unique examples and multiply by the 12+12 publication cap.
        for captured in [false, true] {
            let mut a = attack(AttackKind::Seize, MAX_SURFACE);
            a.captured = captured;
            for (i, cell) in a.surface.iter_mut().enumerate() {
                *cell = [(i as i32 + 1) / 2, 1, i as i32 / 2];
            }
            let base = render(&a, true);
            let layers = assemble(&a, 7, true, Vec3::splat(0.22), Vec3::ZERO, 2., true, plane);
            for (i, mut layer) in layers.into_iter().enumerate() {
                assert_eq!(base[i].positions, layer.positions);
                assert_eq!(base[i].indices, layer.indices);
                assert!(base[i].plan.is_none());
                if i == SAP {
                    assert!(layer.plan.is_none());
                    continue;
                }
                let plan = layer.plan.take().unwrap();
                let mesh = layer.mesh();
                let proxy = plan.build(&mesh).unwrap();
                let draw = Surface::read(&mesh).unwrap();
                let compact = Surface::read(&proxy).unwrap();
                assert_eq!(Surface::face_capacity(&proxy), Some(plan.faces()));
                assert!(!compact.is_empty() && compact.payload_bytes() < draw.payload_bytes());
                total[0] += 12 * draw.len();
                total[1] += 12 * plan.faces();
            }
        }
        assert!(total[0] > 196_608, "{total:?}");
        assert!(total[1] <= 80_928, "{total:?}");
        assert!(total[1] + (6 * 16_384 + 12) < 196_608);
    }

    #[test]
    fn mycelium_contact_proxy_keeps_cuts_empty_on_both_lods() {
        use bevy::mesh::VertexAttributeValues;
        let a = attack(AttackKind::Bind, 32);
        let gone = assemble(&a, 1, true, Vec3::ONE, Vec3::ZERO, 1., true, |_| false);
        assert!(gone.iter().all(|layer| {
            layer.indices.is_empty() && layer.plan.as_ref().is_none_or(|q| q.faces() == 0)
        }));
        for close in [true, false] {
            let cut = assemble(&a, 1, close, Vec3::ONE, Vec3::ZERO, 1., true, |p| {
                plane(p) && !(7..=23).contains(&p[0])
            });
            for mut layer in cut.into_iter().take(2) {
                let plan = layer.plan.take().unwrap();
                let proxy = plan.build(&layer.mesh()).unwrap();
                let Some(VertexAttributeValues::Float32x3(xyz)) =
                    proxy.attribute(Mesh::ATTRIBUTE_POSITION) else { panic!("no contact shape") };
                assert!(xyz.iter().any(|p| p[0] < 12.) && xyz.iter().any(|p| p[0] > 18.));
                let ix = proxy.indices().unwrap().iter().collect::<Vec<_>>();
                for t in ix.chunks_exact(3) {
                    assert!(t.iter().all(|&i| xyz[i][0] < 12.) || t.iter().all(|&i| xyz[i][0] > 18.));
                }
            }
        }
    }

    #[test]
    fn budgets_and_normals_hold_for_repeated_points_and_all_modes() {
        for kind in [AttackKind::Bind, AttackKind::Bore, AttackKind::Seize] {
            let mut a = attack(kind, MAX_SURFACE);
            a.captured = kind == AttackKind::Seize;
            a.surface[5] = a.surface[4];
            a.surface[6] = a.surface[3];
            let near = render(&a, true);
            let far = render(&a, false);
            check(&near);
            check(&far);
            assert!(count(&near) <= 5500);
            assert!(count(&far) <= 2600);
            assert!(count(&near) > count(&far));
        }
    }
}
