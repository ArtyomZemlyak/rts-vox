//! A rigid Studio body with a fruiting palette. The three lobes in Living Veins
//! are already physical. Find their centres once, then dress only exposed faces
//! of the current occupancy. No second body, world coordinates or ownership test.
use super::*;
use modding::range::{RangeBody, StudioSurface};
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock, Weak};
use voxel::unit::{UnitBody, FINISH_CORE, FINISH_ENERGY, FINISH_IRIS, FINISH_IVORY, FINISH_SMOKED};

// Only explicitly marked, validated Studio bodies may use this procedural
// surface. The palette is checked by RangeBody when the layout is loaded.
const SHELF_LIMIT: usize = 12;

fn cells(body: &UnitBody) -> impl Iterator<Item = [usize; 3]> + '_ {
    let v = &body.vol;
    let words = usize::from(v.words);
    let ny = usize::from(v.ny);
    v.cols.iter().enumerate().flat_map(move |(i, &bits)| {
        let mut bits = bits;
        std::iter::from_fn(move || {
            if bits == 0 {
                return None;
            }
            let x = i % words * 64 + bits.trailing_zeros() as usize;
            bits &= bits - 1;
            Some([x, i / words % ny, i / words / ny])
        })
    })
}

fn selected(def: &RangeBody, tpl: &UnitBody) -> bool {
    def.surface == Some(StudioSurface::Polypore)
        && def.size == [tpl.vol.nx, tpl.vol.ny, tpl.vol.nz]
        && def.cell_mm.unwrap_or(voxel::unit::BODY_MM) == tpl.mm
        && tpl.segments.is_empty()
        && tpl.turret_y == 0
}

fn source(sim: &BlastRange, id: usize) -> Option<&Arc<UnitBody>> {
    let u = sim.units.get(id)?;
    if u.kind != RangeUnitKind::Base {
        return None;
    }
    let tpl = u.authored_template()?;
    let def = sim.layout.as_ref()?.unit_body(id)?;
    selected(def, tpl).then_some(tpl)
}

// Called only after unit_names::picture has declined the body.
pub(crate) fn supports(sim: &BlastRange, id: usize) -> bool {
    source(sim, id).is_some()
}

#[derive(Clone, Default)]
pub(super) struct Growth(Arc<OnceLock<Vec<Shelf>>>);

#[derive(Default)]
pub(super) struct Cache(BTreeMap<usize, (Weak<UnitBody>, Growth)>);

impl Cache {
    pub(super) fn clear(&mut self) {
        self.0.clear();
    }

    pub(super) fn invalidate(&mut self, sim: &BlastRange, mut forget: impl FnMut(usize)) {
        self.0.retain(|&id, (saved, _)| {
            let keep = source(sim, id).is_some_and(|body| Arc::as_ptr(body) == saved.as_ptr());
            if !keep {
                forget(id);
            }
            keep
        });
    }

    pub(super) fn register(&mut self, sim: &BlastRange, id: usize) -> Option<Growth> {
        let body = source(sim, id)?;
        let entry = self
            .0
            .entry(id)
            .or_insert_with(|| (Arc::downgrade(body), Growth::default()));
        Some(entry.1.clone())
    }

    pub(super) fn active(&self, id: usize) -> bool {
        self.0.contains_key(&id)
    }
}

// Valid fallback finishes also let a headless app omit the material bank.
const CAP: usize = look::Finish::Iris as usize;
const GILL: usize = look::Finish::Smoked as usize;
const STEM: usize = look::Finish::Ivory as usize;
const LIP: usize = look::Finish::Energy as usize;
const SCAR: usize = look::Finish::Rubber as usize;
const CHANNELS: [usize; 5] = [CAP, GILL, STEM, LIP, SCAR];

#[derive(Default)]
pub(super) struct Materials {
    live: [Option<Handle<StandardMaterial>>; 5],
    relief: Option<[Handle<Image>; 2]>,
    charred: Option<Handle<StandardMaterial>>,
}

impl Materials {
    pub(super) fn burned_for(
        &self,
        handle: &Handle<StandardMaterial>,
    ) -> Option<Handle<StandardMaterial>> {
        self.charred
            .as_ref()
            .filter(|_| self.live.iter().flatten().any(|h| h == handle))
            .cloned()
    }

    pub(super) fn get(
        &mut self,
        channel: usize,
        dead: bool,
        materials: &mut Assets<StandardMaterial>,
        images: Option<&mut Assets<Image>>,
    ) -> Handle<StandardMaterial> {
        let charred = self.charred.get_or_insert_with(|| {
            materials.add(StandardMaterial {
                base_color: Color::linear_rgb(0.105, 0.088, 0.075),
                perceptual_roughness: 0.91,
                ..default()
            })
        });
        if dead {
            return charred.clone();
        }
        let i = CHANNELS
            .iter()
            .position(|&n| n == channel)
            .expect("holdfast tissue");
        let maps = images.map(|images| {
            self.relief.get_or_insert_with(|| {
                pores().map(|tile| images.add(render::tex::tile_image(tile, false)))
            })
        });
        self.live[i]
            .get_or_insert_with(|| {
                // Opaque thin-surface transmission for the rolled, translucent edge
                // and pale lamellae. No sorted transparency or scene lights.
                let (roughness, diffuse, reflectance) = match channel {
                    CAP => (0.34, 0.09, 0.43),
                    GILL => (0.57, 0.38, 0.33),
                    STEM => (0.69, 0.08, 0.36),
                    LIP => (0.26, 0.43, 0.46),
                    _ => (0.81, 0.0, 0.27),
                };
                materials.add(StandardMaterial {
                    normal_map_texture: maps.as_ref().map(|m| m[0].clone()),
                    metallic_roughness_texture: maps.as_ref().map(|m| m[1].clone()),
                    occlusion_texture: maps.as_ref().map(|m| m[1].clone()),
                    perceptual_roughness: if maps.is_some() {
                        roughness * 1.15
                    } else {
                        roughness
                    },
                    diffuse_transmission: diffuse,
                    reflectance,
                    metallic: 0.,
                    emissive: if channel == LIP {
                        LinearRgba::rgb(0.063, 0.027, 0.005)
                    } else {
                        LinearRgba::BLACK
                    },
                    ..default()
                })
            })
            .clone()
    }
}

/// Rest-space hyphal fibres and shallow pores. All bands are periodic on the
/// unit square. The two channels share heights, wrap and full filtered mips.
fn pores() -> [look::Tile; 2] {
    use render::model::polygon::qoi::{build_tile, MipMode, QoiImage};
    const N: usize = 64;
    let tile = || QoiImage {
        width: N as u32,
        height: N as u32,
        rgba: Vec::with_capacity(N * N * 4),
    };
    let (mut normal, mut orm) = (tile(), tile());
    let mut heights = [0f32; N * N];
    for (i, h) in heights.iter_mut().enumerate() {
        let step = std::f32::consts::TAU / N as f32;
        let u = (i % N) as f32 * step;
        let v = (i / N) as f32 * step;
        let strand =
            (11. * u + 2. * v + 1.2 * (2. * v + u).sin() + 0.48 * (3. * u - v).sin()).cos();
        let grain = (7. * u - 3. * v + 0.61 * (u + 6. * v).sin()).sin() * (5. * v + u).cos();
        let pit = (0.5
            + 0.5 * (8. * u + 7. * v + 0.8 * strand).sin() * (11. * v - 6. * u + grain).cos())
        .powi(6);
        *h = 0.12 * strand + 0.1 * grain - 0.58 * pit;
        let ao = 1. - 0.39 * pit;
        let rough = 0.84 + 0.10 * grain + 0.06 * strand;
        orm.rgba
            .extend([(ao * 255.) as u8, (rough * 255.) as u8, 0, 255]);
    }
    let get = |x: usize, y: usize| heights[x % N + N * (y % N)];
    for y in 0..N {
        for x in 0..N {
            let n = Vec3::new(
                get(x + N - 1, y) - get(x + 1, y),
                get(x, y + N - 1) - get(x, y + 1),
                2.,
            )
            .normalize();
            normal
                .rgba
                .extend(n.to_array().map(|v| (127.5 * v + 127.5).round() as u8));
            normal.rgba.push(255);
        }
    }
    [
        build_tile(normal, MipMode::NormalMap),
        build_tile(orm, MipMode::LinearData),
    ]
}

const SIDES: [IVec3; 6] = [
    IVec3::X,
    IVec3::Y,
    IVec3::Z,
    IVec3::NEG_X,
    IVec3::NEG_Y,
    IVec3::NEG_Z,
];

fn grid(body: &UnitBody) -> IVec3 {
    IVec3::new(body.vol.nx.into(), body.vol.ny.into(), body.vol.nz.into())
}

fn index(p: IVec3, dim: IVec3) -> usize {
    (p.x + dim.x * (p.y + dim.y * p.z)) as usize
}

fn present(body: &UnitBody, p: IVec3) -> bool {
    body.vol.try_get(p.x as usize, p.y as usize, p.z as usize)
}

struct Shelf {
    centre: Vec3,
    radius: Vec3,
}

impl Shelf {
    // Find the connected iris flesh in the original template, not in the
    // wounded body. Subtracting a bite cannot re-centre the growth rings.
    fn discover(body: &UnitBody) -> Vec<Self> {
        let dim = grid(body);
        let mut iris = vec![false; body.vol.voxels()];
        let mut seeds = Vec::new();
        for [x, y, z] in cells(body) {
            if body.finish_at(x, y, z) != FINISH_IRIS {
                continue;
            }
            let p = IVec3::new(x as i32, y as i32, z as i32);
            iris[index(p, dim)] = true;
            seeds.push(p);
        }
        let mut stack = Vec::new();
        let mut shelves = Vec::new();
        for p in seeds {
            if !std::mem::take(&mut iris[index(p, dim)]) {
                continue;
            }
            stack.push(p);
            let (mut lo, mut hi, mut centre, mut count) = (p, p, Vec3::ZERO, 0usize);
            while let Some(q) = stack.pop() {
                lo = lo.min(q);
                hi = hi.max(q);
                centre += q.as_vec3() + Vec3::splat(0.5);
                count += 1;
                for dir in SIDES {
                    let n = q + dir;
                    if n.cmpge(IVec3::ZERO).all()
                        && n.cmplt(dim).all()
                        && std::mem::take(&mut iris[index(n, dim)])
                    {
                        stack.push(n);
                    }
                }
            }
            if count < 24 {
                continue;
            } // isolated flecks do not seed a cap
            let radius = (hi - lo + IVec3::ONE).as_vec3() * 0.5 + Vec3::ONE;
            shelves.push((
                count,
                Self {
                    centre: centre / count as f32,
                    radius,
                },
            ));
        }
        shelves.sort_by_key(|s| std::cmp::Reverse(s.0));
        shelves
            .into_iter()
            .take(SHELF_LIMIT)
            .map(|(_, s)| s)
            .collect()
    }
}

#[derive(Default)]
struct Knot {
    origin: Vec3,
    point: Vec3,
    normal: Vec3,
    tint: Vec3,
    pigment: Vec3, // ivory cap margin, honey vein, teal fold
    count: f32,
    dent: f32,
    cut: bool,
    // The four live tissues share positions, normals and albedo, with one
    // local index per material and projection. Cuts have hard face normals.
    local: [u32; 12],
    weight: Vec3, // cap, gill, margin
}

struct Face {
    corners: [usize; 4],
    normal: Vec3,
    wound: bool,
    core: bool,
}

#[derive(Default)]
struct Shell {
    knots: Vec<Knot>,
    faces: Vec<Face>,
}

impl Shell {
    fn extract(snapshot: &Snapshot, template: &UnitBody) -> Self {
        let body = &snapshot.body;
        let dim = grid(body) + IVec3::ONE;
        let mut lookup = vec![u32::MAX; (dim.x * dim.y * dim.z) as usize];
        let mut shell = Self::default();
        for [x, y, z] in cells(body) {
            let cell = IVec3::new(x as i32, y as i32, z as i32);
            let finish = template.finish_at(x, y, z);
            let pigment = match finish {
                FINISH_IVORY => Vec3::X,
                FINISH_ENERGY => Vec3::Y,
                FINISH_SMOKED => Vec3::Z,
                _ => Vec3::ZERO,
            };
            let wear = if snapshot.dents.is_empty() {
                0.
            } else {
                snapshot
                    .dents
                    .get(&[x as u8, y as u8, z as u8])
                    .map_or(0., |&work| {
                        let cost = sim_core::blast::unit_work(body, [x, y, z], &snapshot.config);
                        (work as f32 / cost.max(1) as f32).clamp(0., 1.)
                    })
            };
            for (axis, dir) in SIDES.into_iter().enumerate() {
                let across = cell + dir;
                if present(body, across) {
                    continue;
                }
                let wound = present(template, across);
                let p = cell + dir.max(IVec3::ZERO);
                let mut a = SIDES[(axis + 1) % 3];
                let mut b = SIDES[(axis + 2) % 3];
                if axis >= 3 {
                    std::mem::swap(&mut a, &mut b);
                }
                let normal = dir.as_vec3();
                let corners = [p, p + a, p + a + b, p + b].map(|q| {
                    let slot = &mut lookup[index(q, dim)];
                    if *slot == u32::MAX {
                        *slot = shell.knots.len() as u32;
                        shell.knots.push(Knot {
                            origin: q.as_vec3(),
                            point: q.as_vec3(),
                            local: [u32::MAX; 12],
                            ..default()
                        });
                    }
                    let i = *slot as usize;
                    let v = &mut shell.knots[i];
                    v.count += 1.;
                    v.cut |= wound;
                    v.dent = v.dent.max(wear);
                    v.pigment += pigment;
                    if !wound {
                        v.normal += normal;
                    }
                    i
                });
                shell.faces.push(Face {
                    corners,
                    normal,
                    wound,
                    core: finish == FINISH_CORE,
                });
            }
        }
        shell
    }

    fn sculpt(&mut self, shelves: &[Shelf], team: Vec3, foot: Vec3) {
        // Two local smoothing steps share a welded corner map across materials.
        // Pin the floor and every cut to the exact voxel boundary. Each other
        // point stays inside a ball smaller than half a pitch.
        let mut sums = vec![Vec3::ZERO; self.knots.len()];
        for _ in 0..2 {
            sums.fill(Vec3::ZERO);
            for face in &self.faces {
                let c = face.corners.map(|i| self.knots[i].point);
                let centre = (c[0] + c[1] + c[2] + c[3]) * 0.25;
                for i in face.corners {
                    sums[i] += centre;
                }
            }
            for (v, sum) in self.knots.iter_mut().zip(&sums) {
                if !v.cut && v.origin.y > 0. {
                    v.point = v.origin + (*sum / v.count - v.origin).clamp_length_max(0.42);
                }
            }
        }
        // Smooth the voxel-axis field before selecting the underside. A stair
        // on an inclined gill should read as one fold, not alternating stripes.
        sums.fill(Vec3::ZERO);
        for face in &self.faces {
            if face.wound {
                continue;
            }
            let n = face
                .corners
                .map(|i| self.knots[i].normal.normalize_or_zero());
            let avg = n[0] + n[1] + n[2] + n[3];
            for i in face.corners {
                sums[i] += avg;
            }
        }
        for (v, sum) in self.knots.iter_mut().zip(&sums) {
            v.normal = sum.normalize_or_zero();
            v.pigment /= v.count;
            v.dress(shelves, team, foot);
        }
        // Recompute area-weighted normals *after* raising folds and depressing
        // impacts. Both halves of a material boundary see the same normal.
        sums.fill(Vec3::ZERO);
        for f in &self.faces {
            if f.wound {
                continue;
            }
            let [a, b, c, d] = f.corners.map(|i| self.knots[i].point);
            let cross = (c - a).cross(d - b);
            for i in f.corners {
                sums[i] += cross;
            }
        }
        for (v, sum) in self.knots.iter_mut().zip(sums) {
            v.normal = (sum.normalize_or_zero() + 0.72 * v.normal).normalize_or_zero();
        }
    }

    fn split(mut self, body: &UnitBody) -> [MeshBuf; 5] {
        let centre = Vec3::from(render::model::root_centre(body));
        let pitch = f32::from(body.mm) / voxel::unit::WORLD_MM as f32;
        let mut buffers: [MeshBuf; 5] = std::array::from_fn(|_| default());
        for f in self.faces {
            let group = if f.wound || f.core {
                4
            } else {
                let [a, b, c, d] = f.corners.map(|i| self.knots[i].weight);
                let w = (a + b + c + d) * 0.25;
                if w.z > 0.47 {
                    3
                } else if w.y > 0.42 {
                    1
                } else if w.x > 0.48 {
                    0
                } else {
                    2
                }
            };
            // Dominant-axis projection in physical units, shared across the
            // shelf's treads and risers. Only UV seams duplicate live vertices.
            let n = if group == 4 {
                f.normal
            } else {
                f.corners
                    .into_iter()
                    .map(|i| self.knots[i].normal)
                    .sum::<Vec3>()
            }
            .abs();
            let axis = if n.y >= n.x.max(n.z) {
                1
            } else if n.z >= n.x {
                2
            } else {
                0
            };
            let u = SIDES[(axis + 1) % 3].as_vec3();
            let w = SIDES[(axis + 2) % 3].as_vec3();
            let slot = 3 * group + axis;
            let buf = &mut buffers[group];
            let [a, b, c, d] = f.corners.map(|i| {
                let v = &mut self.knots[i];
                if group < 4 && v.local[slot] != u32::MAX {
                    return v.local[slot];
                }
                let id = buf.pos.len() as u32;
                if group < 4 {
                    v.local[slot] = id;
                }
                let normal = if group == 4 || v.normal == Vec3::ZERO {
                    f.normal
                } else {
                    v.normal
                };
                let tint = if f.core {
                    Vec3::new(0.92, 0.33, 0.036)
                } else if f.wound {
                    Vec3::new(0.19, 0.048, 0.022) * (0.82 + 0.18 * (v.origin.y * 1.7).sin())
                } else {
                    v.tint
                };
                let position = (v.point - centre) * pitch;
                let sign = if normal[axis] < 0. { -1. } else { 1. };
                let t = w.cross(normal) * sign;
                let tangent = if t.length_squared() > 1e-8 {
                    t.normalize()
                } else {
                    u
                };
                buf.tan.push(tangent.extend(sign).to_array());
                buf.uv.push([position.dot(u) / 8., position.dot(w) / 8.]);
                buf.pos.push(position.to_array());
                buf.nrm.push(normal.to_array());
                buf.col.push(tint.extend(1.).to_array());
                id
            });
            buf.idx.extend_from_slice(&[a, b, c, a, c, d]);
        }
        buffers
    }
}

fn fade(start: f32, end: f32, t: f32) -> f32 {
    let a = ((t - start) / (end - start)).clamp(0., 1.);
    a * a * (3. - 2. * a)
}

impl Knot {
    fn dress(&mut self, shelves: &[Shelf], team: Vec3, foot: Vec3) {
        let p = self.point;
        let mut nearest = None;
        let mut score = 2.35;
        for s in shelves {
            let q = (p - s.centre) / s.radius;
            let d = q.length_squared();
            if d < score {
                nearest = Some((s, q));
                score = d;
            }
        }
        let ivory = self.pigment.x;
        let vein = self.pigment.y;
        let teal = self.pigment.z;
        let bark = Vec3::new(0.31, 0.124, 0.055);
        let cream = Vec3::new(0.92, 0.72, 0.425);
        let amber = Vec3::new(0.81, 0.325, 0.056);
        let angle = (p.z - foot.z).atan2(p.x - foot.x);
        let fibre = (angle * 23. + p.y * 0.35 + 0.45 * (angle * 7. + p.y * 0.06).sin()).cos();
        let stem = bark
            .lerp(cream, 0.62 * ivory)
            .lerp(team, 0.42 * teal)
            .lerp(amber, vein)
            * (0.82 + 0.12 * fibre + 0.06 * (angle * 47. + 0.51 * p.y).cos());
        let mut relief = 0.064 * fibre;
        self.tint = stem;
        if let Some((s, q)) = nearest {
            let a = q.z.atan2(q.x);
            let r = q.x.hypot(q.z);
            let edge = fade(0.74, 1.03, r);
            let seat = (1. - fade(1.32, 2.35, score)) * fade(-1.37, -0.72, q.y);
            let underside = fade(0.14, -0.54, self.normal.y) * (1. - fade(-0.12, 0.39, q.y));
            let rolled = edge * (0.32 + 0.68 * (ivory + vein)) * (1. - 0.35 * underside);
            let gills = (s.radius.x * 0.93).round().clamp(8., 26.);
            let phase = gills * a + r * 2.8 + 0.66 * (a * 3. + q.y).sin();
            let ribs = (0.5 + 0.5 * phase.cos()).powi(2);
            let lamella = fade(0.22, 0.78, r) * (1. - rolled);
            let fold = (0.49 + 0.51 * ribs) * (0.9 + 0.1 * (2. * phase).cos());
            let gill = bark.lerp(cream, 0.6 + 0.33 * vein).lerp(team, teal * 0.16)
                * (1. - lamella + lamella * fold);
            // Alternating chestnut, ochre and pale growth bands drift with
            // the lobed margin and the local rise of each individual shelf.
            let arc =
                r * (1. + 0.043 * (5. * a).cos() + 0.026 * (9. * a + q.y).sin()) - 0.055 * q.y;
            let rings = 0.5 + 0.5 * (arc * 25. + q.y).cos();
            let crown = Vec3::new(0.151, 0.041, 0.022)
                .lerp(Vec3::new(0.58, 0.184, 0.049), 0.27 * r + 0.67 * rings)
                .lerp(amber, 0.63 * vein)
                .lerp(cream, 0.42 * ivory)
                * (0.94 + 0.06 * (arc * 57.).sin());
            let cap = crown
                .lerp(gill, underside)
                .lerp(cream.lerp(amber, 0.57 * vein), rolled);
            self.tint = stem.lerp(cap, seat);
            self.weight = Vec3::new(1. - underside, underside, rolled) * seat;
            let ridges = 0.13 * (rings - 0.5) * (1. - underside)
                + 0.28 * (ribs - 0.38) * lamella * underside;
            relief += (ridges - relief) * seat;
        }
        if !self.cut && self.origin.y > 0. {
            let shift = p - self.origin + self.normal * (relief - 0.19 * self.dent);
            self.point = self.origin + shift.clamp_length_max(0.445);
        }
        if self.cut {
            self.tint *= 0.57;
        }
        self.tint = self
            .tint
            .lerp(Vec3::new(0.045, 0.014, 0.009), self.dent * 0.92);
    }
}

impl Growth {
    pub(super) fn build(&self, unit: &Snapshot, pristine: &UnitBody) -> Vec<Built> {
        let shelves = self.0.get_or_init(|| Shelf::discover(pristine));
        let mut skin = Shell::extract(unit, pristine);
        let (x, _, z) = pristine.core;
        let half = f32::from(pristine.core_size) * 0.5;
        let foot = Vec3::new(f32::from(x) + half, 0., f32::from(z) + half);
        skin.sculpt(shelves, Vec3::from(body_tint(unit.allied, unit.id)), foot);
        skin.split(&unit.body)
            .into_iter()
            .zip(CHANNELS)
            .filter(|(buf, _)| !buf.idx.is_empty())
            .map(|(buf, ch)| Built {
                mesh: mesh(&buf),
                finish: Surface::Finish(ch),
                segment: None,
                turret: false,
                local: Transform::IDENTITY,
                intact: false, // never enter a shared VXM2 mesh cache
            })
            .collect()
    }
}

#[cfg(test)]
#[path = "holdfast/tests.rs"]
mod tests;
