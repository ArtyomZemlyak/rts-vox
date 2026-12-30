//! A rigid Studio body with a fruiting palette. The three lobes in Living Veins
//! are already physical. Find their centres once, then dress only exposed faces
//! of the current occupancy. No second body, world coordinates or ownership test.
use super::*;
#[path = "holdfast/rind.rs"]
mod rind;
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
pub(crate) struct Cache(BTreeMap<usize, (Weak<UnitBody>, Growth)>);

impl Cache {
    pub(crate) fn clear(&mut self) {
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

// The strong transmission lobes see the shadow cascades. Leave ordinary
// rind, exposed pith, voxel mode and all non-fungal materials alone.
pub(crate) fn transmitted(finish: Surface) -> bool {
    matches!(finish, Surface::Finish(GILL | LIP))
}

fn optical_depth(channel: usize) -> f32 {
    // Distance to the opposite scattering layer, in world units. This
    // models the shallow tissue underneath the outer rind.
    let mm = match channel {
        GILL => 88.,
        LIP => 132.,
        _ => 0.,
    };
    mm / voxel::unit::WORLD_MM as f32
}

#[derive(Default)]
pub(crate) struct Materials {
    live: [Option<Handle<StandardMaterial>>; 5],
    relief: Option<[Handle<Image>; 2]>,
    charred: Option<Handle<StandardMaterial>>,
}

impl Materials {
    pub(crate) fn burned_for(
        &self,
        handle: &Handle<StandardMaterial>,
    ) -> Option<Handle<StandardMaterial>> {
        self.charred
            .as_ref()
            .filter(|_| self.live.iter().flatten().any(|h| h == handle))
            .cloned()
    }

    pub(crate) fn get(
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
                    CAP => (0.72, 0.065, 0.31),
                    GILL => (0.74, 0.32, 0.27),
                    STEM => (0.81, 0.045, 0.29),
                    LIP => (0.56, 0.29, 0.35),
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
                    thickness: optical_depth(channel),
                    reflectance,
                    metallic: 0.,
                    emissive: if channel == LIP {
                        LinearRgba::rgb(0.014, 0.007, 0.001)
                    } else {
                        LinearRgba::BLACK
                    },
                    ..default()
                })
            })
            .clone()
    }
}

// Periodic value noise uses the same lattice as the other particle detail.
// Both dimensions wrap after domain warping, including negative coordinates.
fn grain(p: Vec2, period: i32, salt: u32) -> f32 {
    let q = p * period as f32;
    let cell = q.floor();
    let a = q - cell;
    let w = a * a * (Vec2::splat(3.) - 2. * a);
    let sample = |x: i32, y: i32| {
        let i = (cell.x as i32 + x).rem_euclid(period);
        let j = (cell.y as i32 + y).rem_euclid(period);
        render::dust::frac(render::dust::hash(i, j, 0, salt)) * 2. - 1.
    };
    let low = sample(0, 0) * (1. - w.x) + sample(1, 0) * w.x;
    let high = sample(0, 1) * (1. - w.x) + sample(1, 1) * w.x;
    low + (high - low) * w.y
}

fn nap(p: Vec2) -> (f32, f32, f32) {
    let drift = Vec2::new(grain(p, 5, 51), grain(p, 7, 79));
    let q = p + drift * 0.021;
    let body = grain(q, 14, 16);
    let fur = grain(q, 43, 13);
    let fleck = grain(q, 58, 17);
    // Rolled pore rims, recessed throats and fine broken fibres. Reuse
    // the same six samples for relief, ambient occlusion and roughness.
    let wall = grain(q, 22, 21) + 0.27 * body + 0.073 * fur;
    let pit = fade(0.31, 0.74, wall);
    let collar = fade(0.02, 0.34, wall) * (1. - pit);
    let silk = (1. - fade(0.04, 0.49, (fur + 0.26 * fleck).abs())) * (1. - pit);
    let height = 0.22 * body + 0.088 * fur + 0.091 * silk + 0.13 * collar
        - 0.49 * pit + 0.039 * fleck;
    let occlusion = (0.916 + 0.066 * body + 0.054 * collar + 0.031 * silk
        - 0.313 * pit + 0.021 * fleck).clamp(0.605, 1.);
    let rough = (0.86 + 0.073 * body + 0.052 * fur + 0.024 * fleck
        - 0.068 * pit + 0.035 * silk).clamp(0.716, 1.);
    (height, occlusion, rough)
}

/// One pair of maps across all bodies. Keep the normal and ORM field in
/// register throughout the mip chain, without additional material samples.
fn pores() -> [look::Tile; 2] {
    use render::model::polygon::qoi::{build_tile, MipMode, QoiImage};
    const N: usize = 128;
    let tile = || QoiImage {
        width: N as u32,
        height: N as u32,
        rgba: Vec::with_capacity(N * N * 4),
    };
    let (mut normal, mut orm) = (tile(), tile());
    let mut heights = vec![0f32; N * N];
    for (i, h) in heights.iter_mut().enumerate() {
        let uv = (Vec2::new((i % N) as f32, (i / N) as f32) + Vec2::splat(0.5)) / N as f32;
        let (height, ao, rough) = nap(uv);
        *h = height;
        orm.rgba.extend([(ao * 255.) as u8, (rough * 255.) as u8, 0, 255]);
    }
    let get = |x: usize, y: usize| heights[x % N + N * (y % N)];
    for y in 0..N {
        for x in 0..N {
            let slope = Vec2::new(
                get(x + N - 1, y) - get(x + 1, y),
                get(x, y + N - 1) - get(x, y + 1),
            );
            let n = slope.clamp_length_max(1.62).extend(1.55).normalize();
            normal.rgba.extend(n.to_array().map(|v| (127.5 * v + 127.5).round() as u8));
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

const SECTORS: usize = 32;

struct Shelf {
    centre: Vec3,
    radius: Vec3,
    outline: [f32; SECTORS],
}

impl Shelf {
    // Normalized in the measured, unbroken outline. The outer flesh
    // tapers above and beyond the lip. Keep the centre free of angle
    // dependence, including the point where the radial vector vanishes.
    fn attachment(r: f32, y: f32, outward: f32) -> f32 {
        let taper = fade(1.22, 1., r) * fade(1.45, 0.95, y + 1.5 * (r - 0.6).max(0.));
        let inward = fade(0.7, 0.95, r) * fade(0.15, -0.4, outward);
        taper * (1. - inward)
    }

    fn sector(angle: f32) -> f32 {
        (1. + angle / std::f32::consts::TAU) * SECTORS as f32
    }

    // Sample the pristine iris outline instead of imposing concentric ellipses.
    // Neighbouring angles share a low-pass envelope, even at the atan2 seam.
    fn measure(centre: Vec3, radius: Vec3, cells: &[IVec3]) -> Self {
        let mut edge = [0f32; SECTORS];
        for &cell in cells {
            let d = (cell.as_vec3() + Vec3::splat(0.5) - centre) / radius;
            let i = Self::sector(d.z.atan2(d.x)).round() as usize % SECTORS;
            edge[i] = edge[i].max(d.x.hypot(d.z));
        }
        let padding = 0.5 / radius.x.min(radius.z).max(1.);
        let outline = std::array::from_fn(|i| {
            let sample = |i: usize| {
                let r = edge[i % SECTORS];
                if r < 0.42 { 0.91 } else { r }
            };
            let r = 0.5 * sample(i) + 0.25 * (sample(i + SECTORS - 1) + sample(i + 1));
            (1.065 * r + padding).clamp(0.72, 1.42)
        });
        Self { centre, radius, outline }
    }

    fn reach(&self, angle: f32) -> f32 {
        let sector = Self::sector(angle);
        let i = sector as usize % SECTORS;
        self.outline[i] + (self.outline[(i + 1) % SECTORS] - self.outline[i]) * sector.fract()
    }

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
        let mut component = Vec::new();
        let mut shelves = Vec::new();
        for p in seeds {
            if !std::mem::take(&mut iris[index(p, dim)]) {
                continue;
            }
            component.clear();
            stack.push(p);
            let (mut lo, mut hi, mut centre, mut count) = (p, p, Vec3::ZERO, 0usize);
            while let Some(q) = stack.pop() {
                component.push(q);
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
            shelves.push((count, Self::measure(centre / count as f32, radius, &component)));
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
    fracture: Vec3, // area-weighted normal, separate from the outer rind
    occlusion: f32,
    // The four live tissues share positions, normals and albedo, with one
    // local index per material and projection. Fresh cuts own their UV seams.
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

fn wear<T: Copy + Into<u64>>(
    dents: &BTreeMap<[u8; 3], T>, body: &UnitBody, at: [usize; 3],
    config: &modding::explosion::ExplosionConfig,
) -> f32 {
    if dents.is_empty() { return 0.; }
    let Some(&work) = dents.get(&at.map(|v| v as u8)) else { return 0. };
    let cost = sim_core::blast::unit_work(body, at, config);
    let work: u64 = work.into();
    (work as f32 / cost.max(1) as f32).clamp(0., 1.)
}

impl Shell {
    fn extract(snapshot: &Snapshot, template: &UnitBody) -> Self {
        let body = &snapshot.body;
        Self::from_cells(
            template, cells(body), IVec3::ZERO, grid(body),
            |p| present(body, p),
            |cell| wear(&snapshot.dents, body, cell, &snapshot.config),
        )
    }

    fn from_cells(
        template: &UnitBody,
        owners: impl Iterator<Item = [usize; 3]>,
        lo: IVec3,
        size: IVec3,
        occupied: impl Fn(IVec3) -> bool,
        damage: impl Fn([usize; 3]) -> f32,
    ) -> Self {
        let dim = size + IVec3::ONE;
        let mut lookup = vec![u32::MAX; (dim.x * dim.y * dim.z) as usize];
        let mut shell = Self::default();
        for [x, y, z] in owners {
            let cell = IVec3::new(x as i32, y as i32, z as i32);
            let finish = template.finish_at(x, y, z);
            let pigment = match finish {
                FINISH_IVORY => Vec3::X,
                FINISH_ENERGY => Vec3::Y,
                FINISH_SMOKED => Vec3::Z,
                _ => Vec3::ZERO,
            };
            let wear = damage([x, y, z]);
            for (axis, dir) in SIDES.into_iter().enumerate() {
                let across = cell + dir;
                if occupied(across) {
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
                    let slot = &mut lookup[index(q - lo, dim)];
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
        for v in &mut shell.knots {
            if v.cut {
                v.fray(&occupied);
            }
        }
        shell
    }

    fn sculpt(&mut self, shelves: &[Shelf], team: Vec3, foot: Vec3) {
        // Minimise local curvature rather than pulling every point towards
        // the centre of the body. Subtract the neighbours' mean displacement
        // so a broad bend moves less than a one-cell stair (bi-Laplacian).
        let mut sums = vec![Vec3::ZERO; self.knots.len()];
        let mut delta = vec![Vec3::ZERO; self.knots.len()];
        for _ in 0..4 {
            sums.fill(Vec3::ZERO);
            for face in &self.faces {
                let [a, b, c, d] = face.corners.map(|i| self.knots[i].point);
                let centre = (a + b + c + d) * 0.25;
                for i in face.corners { sums[i] += centre; }
            }
            for (i, v) in self.knots.iter().enumerate() {
                if !v.cut && v.origin.y > 0. {
                    delta[i] = sums[i] / v.count - v.point;
                }
            }
            sums.fill(Vec3::ZERO);
            for face in &self.faces {
                let [a, b, c, d] = face.corners.map(|i| delta[i]);
                let motion = (a + b + c + d) * 0.25;
                for i in face.corners { sums[i] += motion; }
            }
            for (i, v) in self.knots.iter_mut().enumerate() {
                if !v.cut && v.origin.y > 0. {
                    let target = v.point + (delta[i] - sums[i] / v.count);
                    v.point = v.origin + (target - v.origin).clamp_length_max(0.44);
                }
            }
        }

        // A one-cell lip can see the opposite rind through all three
        // smoothing passes. Retain its incident skin fan before diffusion.
        // fair_skin borrows only non-cut entries of delta. dress_cut clears it.
        for (v, fan) in self.knots.iter().zip(&mut delta) {
            if v.cut {
                *fan = v.normal.normalize_or_zero();
            }
        }

        // Smooth the normal field before selecting the underside. Ignore
        // fresh cuts and taper the averaging across opposing sides of a lip.
        for _ in 0..3 {
            sums.fill(Vec3::ZERO);
            for face in &self.faces {
                if face.wound { continue; }
                let n = face.corners.map(|i| self.knots[i].normal.normalize_or_zero());
                let avg = n[0] + n[1] + n[2] + n[3];
                for (i, local) in face.corners.into_iter().zip(n) {
                    sums[i] += avg + local * (1. - local.dot(avg) * 0.25);
                }
            }
            for (v, sum) in self.knots.iter_mut().zip(&sums) {
                v.normal = sum.normalize_or_zero();
            }
        }
        for v in &mut self.knots {
            v.pigment /= v.count;
            v.dress(shelves, team, foot);
        }
        self.fair_skin(&mut sums, &mut delta);
        self.protect_faces();

        // Recompute area-weighted normals *after* raising folds and depressing
        // impacts. Both halves of a material boundary see the same normal.
        sums.fill(Vec3::ZERO);
        for f in &self.faces {
            let [a, b, c, d] = f.corners.map(|i| self.knots[i].point);
            let cross = (c - a).cross(d - b);
            for i in f.corners {
                if f.wound {
                    self.knots[i].fracture += cross;
                } else {
                    sums[i] += cross;
                }
            }
        }
        for ((v, sum), &fan) in self.knots.iter_mut().zip(sums).zip(&delta) {
            if v.cut {
                v.fracture = v.fracture.normalize_or_zero();
                if fan != Vec3::ZERO {
                    // Keep the smooth estimate where it follows the local
                    // skin. At grazing angles let the actual rim bound it.
                    // The cut still gets its own area field and two passes.
                    let aligned = fan.dot(v.normal).clamp(0., 1.);
                    v.normal = fan.lerp(v.normal, aligned * aligned).normalize_or_zero();
                }
            }
            v.normal = (sum.normalize_or_zero() + 1.52 * v.normal).normalize_or_zero();
        }
        self.dress_cut(&mut delta);
    }

    // Only intact skin participates. Neither the underside of a support
    // nor the opposite bank of a wound supplies a target for this pass.
    fn skin_triangles(&self) -> impl Iterator<Item = [usize; 3]> + '_ {
        self.faces.iter().filter(move |face| {
            !face.core && face.corners.into_iter().all(|i| {
                let v = &self.knots[i];
                !v.cut && v.origin.y > 0. && v.dent == 0.
            })
        }).flat_map(move |face| {
            let [a, b, c, d] = face.corners;
            if face.use_bd(&self.knots) {
                [[b, c, d], [b, d, a]]
            } else {
                [[a, b, c], [a, c, d]]
            }
        })
    }

    // The face-centre stencil cannot see a twist about the diagonal of
    // a quad. After the physical folds are raised, take one bounded step
    // towards agreement of the actual triangle normals in each vertex fan.
    fn fair_skin(&mut self, fans: &mut [Vec3], motion: &mut [Vec3]) {
        fans.fill(Vec3::ZERO);
        for tri in self.skin_triangles() {
            let [a, b, c] = tri.map(|i| self.knots[i].point);
            let n = (b - a).cross(c - a).normalize_or_zero();
            for i in tri {
                fans[i] += n;
            }
        }
        for (i, v) in self.knots.iter().enumerate() {
            fans[i] = fans[i].normalize_or_zero();
            // Cut entries still hold the undiffused rind fan for dress_cut.
            if !v.cut {
                motion[i] = Vec3::ZERO;
            }
        }
        for tri @ [i, j, k] in self.skin_triangles() {
            let [a, b, c] = tri.map(|index| self.knots[index].point);
            let cross = (b - a).cross(c - a);
            let area = cross.length();
            if area < 1e-6 {
                continue;
            }
            let n = cross / area;
            let target = (fans[i] + fans[j] + fans[k]) / 3.;
            // Gradient of dot(unit(cross), target), with a bounded
            // denominator and a small area penalty for collapsing slivers.
            let turn = (target - n * n.dot(target)) / area.max(0.65)
                + n * (0.4 - area).max(0.);
            let db = (c - a).cross(turn);
            let dc = turn.cross(b - a);
            motion[j] += db;
            motion[k] += dc;
            motion[i] -= db + dc;
        }
        for (v, &gradient) in self.knots.iter_mut().zip(motion.iter()) {
            if v.cut || gradient == Vec3::ZERO {
                continue;
            }
            // Up to 16 mm on the 200 mm Studio grid. Project back into
            // the same envelope as dress, then recheck winding as usual.
            let step = (gradient * (0.55 / v.count)).clamp_length_max(0.08);
            v.point = v.origin + (v.point - v.origin + step).clamp_length_max(0.445);
        }
    }

    fn protect_faces(&mut self) {
        // The distance cap alone does not guarantee winding on the short
        // diagonal. Locally back off the relief around a folded triangle.
        for _ in 0..3 {
            let mut changed = false;
            for f in &self.faces {
                let [a, b, c, d] = f.corners.map(|i| self.knots[i].point);
                if (b - a).cross(c - a).dot(f.normal) > 0.035
                    && (c - a).cross(d - a).dot(f.normal) > 0.035
                { continue; }
                for i in f.corners {
                    let knot = &mut self.knots[i];
                    knot.point = knot.origin.lerp(knot.point, 0.5);
                }
                changed = true;
            }
            if !changed { return; }
        }
        // Pathological edited bodies only. Three projected points cannot
        // become collinear under shifts below half the shortest altitude
        // of the original right triangle (1 / sqrt(8)).
        for v in &mut self.knots {
            v.point = v.origin + (v.point - v.origin).clamp_length_max(0.31);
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
                let normal = if f.wound {
                    v.scar_normal(f.normal)
                } else if group == 4 || v.normal == Vec3::ZERO {
                    f.normal
                } else {
                    v.normal
                };
                let tint = if f.core {
                    Vec3::new(0.92, 0.33, 0.036)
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
                // A long grain on the stem and finer, round pores underneath.
                // Positive per-axis scale keeps the projected tangent frame.
                let tile = match group { 1 => 11.6, 2 | 4 => 14.2, _ => 14.8 };
                let mut rest = position;
                if group == 2 || f.wound { rest.y *= 0.38; }
                buf.uv.push([rest.dot(u) / tile, rest.dot(w) / tile]);
                buf.pos.push(position.to_array());
                buf.nrm.push(normal.to_array());
                buf.col.push(tint.extend(1.).to_array());
                id
            });
            if f.use_bd(&self.knots) {
                buf.idx.extend_from_slice(&[b, c, d, b, d, a]);
            } else {
                buf.idx.extend_from_slice(&[a, b, c, a, c, d]);
            }
        }
        buffers
    }
}

fn fade(start: f32, end: f32, t: f32) -> f32 {
    let a = ((t - start) / (end - start)).clamp(0., 1.);
    a * a * (3. - 2. * a)
}

// Linear reflectances. Broad changes in mineral colour survive the tactical
// view. The thin, pale front is part of the same continuous growth coordinate.
const SOIL: Vec3 = Vec3::new(0.071, 0.034, 0.017);
const WALNUT: Vec3 = Vec3::new(0.147, 0.055, 0.021);
const SLATE: Vec3 = Vec3::new(0.056, 0.066, 0.069);
const OCHRE: Vec3 = Vec3::new(0.474, 0.192, 0.044);
const HONEY: Vec3 = Vec3::new(0.749, 0.377, 0.074);
const FLAX: Vec3 = Vec3::new(0.819, 0.625, 0.339);
const BONE: Vec3 = Vec3::new(0.891, 0.773, 0.527);

fn growth_band(t: f32) -> Vec3 {
    WALNUT
        .lerp(OCHRE, fade(0.04, 0.23, t))
        .lerp(SLATE, fade(0.235, 0.36, t))
        .lerp(FLAX, fade(0.36, 0.425, t))
        .lerp(WALNUT, fade(0.427, 0.518, t))
        .lerp(HONEY, fade(0.53, 0.663, t))
        .lerp(SLATE, fade(0.667, 0.773, t))
        .lerp(OCHRE, fade(0.80, 0.905, t))
        .lerp(FLAX, fade(0.90, 1.01, t))
}

impl Knot {
    // Only recess a broken vertex along axes where *all* surviving
    // incident owners lie on the same side. Thus every wound triangle
    // remains inside its actual cell, even on tiny bridges and inside bores.
    // The undamaged surface keeps its old curvature solver.
    fn fray(&mut self, occupied: &impl Fn(IVec3) -> bool) {
        let q = self.origin.as_ivec3();
        let mut sides = 0u8;
        for mask in 0..8 {
            let corner = IVec3::new(mask & 1, (mask >> 1) & 1, (mask >> 2) & 1);
            if occupied(q - corner) {
                sides |= 1 << mask;
            }
        }
        self.occlusion = (sides.count_ones() as f32 - 3.).max(0.) * 0.21;
        if self.origin.y == 0. || sides == 0 {
            return;
        }
        let inward = Vec3::from_array([0xaa_u8, 0xcc, 0xf0].map(|neg| {
            if sides & neg == 0 { 1. } else if sides & !neg == 0 { -1. } else { 0. }
        }));
        let p = self.origin;
        let texture = grain(Vec2::new(p.x + 0.25 * p.y, p.z - 0.17 * p.y) / 47., 12, 37);
        let depth = if inward.length_squared() >= 2. {
            0.377 + 0.031 * texture
        } else {
            0.083 + 0.051 * texture
        };
        self.point += inward.normalize_or_zero() * (depth + self.dent * 0.033);
    }

    fn pith(&self) -> Vec3 {
        // Grain follows the stem in original material space. Flight, split
        // order and the camera do not change the fibres on a severed part.
        let p = self.origin;
        let field = Vec2::new(p.x + 0.09 * p.y, p.z - 0.14 * p.y);
        let cord = grain(field / 53., 17, 53);
        let bruise = grain(field / 83., 9, 31);
        let split = fade(0.34, 0.90, cord + 0.31 * bruise);
        let fibre = 1. - fade(0.045, 0.345, (cord - 0.21 - 0.19 * bruise).abs());
        let sap = OCHRE.lerp(FLAX, 0.62 + 0.24 * bruise);
        let raw = WALNUT.lerp(sap, 0.61 + 0.24 * bruise + 0.13 * cord);
        raw.lerp(BONE, 0.38 * fibre)
            .lerp(SOIL, 0.64 * split)
            * (1. - 0.58 * self.occlusion) * (1. - 0.68 * self.dent)
    }

    fn dress(&mut self, shelves: &[Shelf], team: Vec3, foot: Vec3) {
        let p = self.point;
        let mut nearest = None;
        let mut score = 2.65;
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
        // Long pale clefts and darker soil at the foot. Separate the
        // fine grain from the template's load-bearing ribs and team recesses.
        let angle = (p.z - foot.z).atan2(p.x - foot.x);
        let field = Vec2::new(p.x + p.y * 0.23, p.z - p.y * 0.15) / 73.;
        let stain = grain(field, 12, 45);
        let fleck = grain(field, 28, 82);
        let phase = angle * 12. + p.y * 0.17 + 1.21 * stain + 0.33 * fleck;
        let channel = fade(0.17, 0.98, phase.cos());
        let strand = fade(0.39, 0.97, (phase + 0.59 + stain * 0.5).cos());
        let height = fade(0.1, 15., p.y + 2.1 * stain);
        let lace = fade(0.33, 0.88, (phase * 2. + 1.62 * fleck).sin());
        let ridge = (0.31 * ivory + 0.68 * vein + 0.21 * strand).min(1.);
        let recess = SLATE.lerp(team, 0.14);
        let stem = SOIL.lerp(WALNUT, height)
            .lerp(recess, 0.78 * teal)
            .lerp(OCHRE, ridge)
            .lerp(FLAX, (0.11 * ivory + 0.45 * vein + 0.36 * channel) * (0.38 + 0.62 * height))
            .lerp(SOIL, 0.22 * lace * (1. - strand))
            * (0.43 + 0.48 * height + 0.14 * stain + 0.096 * fleck);
        self.tint = stem;
        let mut relief = 0.086 * ridge - 0.13 * channel + 0.042 * fleck - 0.034 * lace;
        if let Some((s, q)) = nearest {
            let a = q.z.atan2(q.x);
            let radial = q.x.hypot(q.z);
            let r = radial / s.reach(a);
            // A vertical stem inside the ellipsoid can face back toward
            // the growing shelf. Its shaded recess is not a free margin.
            // Fit colour, displacement and transmitted-light group together.
            let outward = (q.x * self.normal.x + q.z * self.normal.z) / radial.max(1e-5);
            let seat = fade(2.65, 1.58, score) * fade(-1.36, -0.71, q.y)
                * Shelf::attachment(r, q.y, outward);
            let underside = fade(0.15, -0.55, self.normal.y) * fade(0.36, -0.095, q.y);
            // Fan out from the actual shelf. Integer angular harmonics keep
            // both sides of the atan2 seam identical. The drift fades at the hub.
            let ribs = (s.radius.x * 0.83).round().clamp(7., 24.);
            let ripple = (a * 5. + s.centre.y * 0.21 + q.y).sin();
            let phase = ribs * a + r * 2.65 + 0.74 * ripple + 0.79 * stain;
            let groove = fade(0.23, 0.96, phase.cos()) * fade(0.18, 0.61, r);
            let arc = r * (1. + 0.041 * ripple + 0.057 * stain + 0.018 * fleck)
                - 0.045 * q.y;
            let edge = fade(0.862, 0.998, arc + 0.036 * ivory + 0.012 * vein);
            let rolled = edge * (1. - 0.53 * underside);
            let fold = (arc * 31.3 + 0.78 * stain).cos();
            let fine = (arc * 76. + 0.56 * ripple + 1.25 * stain).cos();
            let crown = growth_band(arc)
                .lerp(HONEY, 0.19 * vein)
                .lerp(BONE, 0.12 * ivory)
                * (0.88 + 0.095 * fold + 0.12 * stain + 0.064 * fleck
                    + 0.062 * fine - 0.135 * groove);
            // Toward the stem the flesh is thicker and the folds are
            // deep. Only the free edge shows the pale end of each rib.
            let open = fade(0.33, 0.97, r + 0.052 * ripple + 0.034 * fleck);
            let gill = WALNUT.lerp(BONE, 0.41 + 0.15 * open + 0.19 * vein + 0.12 * stain)
                .lerp(recess, 0.21 * teal)
                * (0.71 + 0.24 * open - 0.39 * groove + 0.081 * fleck);
            let rim = FLAX.lerp(BONE, 0.71 + 0.21 * stain)
                .lerp(HONEY, 0.26 * vein) * (0.90 + 0.066 * fleck + 0.09 * fine - 0.126 * groove);
            self.tint = stem.lerp(crown.lerp(gill, underside).lerp(rim, rolled), seat);
            self.weight = Vec3::new(1. - underside, underside, rolled) * seat;
            let ridges = 0.092 * fold * (1. - underside)
                + 0.082 * rolled + 0.034 * fleck + 0.034 * fine
                - (0.042 + 0.168 * underside) * groove;
            relief += (ridges - relief) * seat;
        }
        if !self.cut && self.origin.y > 0. {
            let shift = p - self.origin + self.normal * (relief - 0.19 * self.dent);
            self.point = self.origin + shift.clamp_length_max(0.445);
        }
        if self.cut {
            self.tint *= 0.73 - 0.24 * self.occlusion;
        }
        self.tint = self.tint
            .lerp(Vec3::new(0.045, 0.014, 0.009), self.dent * 0.92)
            .clamp(Vec3::ZERO, Vec3::ONE);
    }
}

#[path = "holdfast/detached.rs"]
mod detached;
pub(crate) use detached::section;

fn foot(body: &UnitBody) -> Vec3 {
    let (x, _, z) = body.core;
    let half = f32::from(body.core_size) * 0.5;
    Vec3::new(f32::from(x) + half, 0., f32::from(z) + half)
}

impl Growth {
    pub(super) fn build(&self, unit: &Snapshot, pristine: &UnitBody) -> Vec<Built> {
        let shelves = self.0.get_or_init(|| Shelf::discover(pristine));
        let mut skin = Shell::extract(unit, pristine);
        skin.sculpt(shelves, Vec3::from(body_tint(unit.allied, unit.id)), foot(pristine));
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
