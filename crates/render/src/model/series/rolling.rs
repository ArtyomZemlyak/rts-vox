//! Damageable, modular train shells. All art is authored in dm about a lane,
//! not a new physics volume. The identical immutable layout is used to register
//! both sides of a fracture, even if the original has already lost the owner.
//! Only triangles around the cut are sliced. The intact path stays indexed.
use super::super::{
    bc,
    pbr_mesh::{emit_scar_quad, PbrTextures, SCAR_FACE_QUADS},
};
use super::{rail::Layout, Cell, MeshBuf, RangeUnitKind, Reader, UnitBody, RAIL_HEAD_Y};
use crate::{look, model::Surface};
use bevy::math::{IVec3, Vec2, Vec3};
use std::sync::OnceLock;

macro_rules! asset {
    ($file:literal) => {
        include_bytes!(concat!("../../../../../data/asset-studio/rail-pbr/", $file)).as_slice()
    };
}

// Studio uses at most 8 overrides, 3 shipped bodies and 1 preload. Foundry
// starts at 160. Only material handles are shared across train dimensions.
pub const ATLAS: u8 = 159;

/// Six exposed faces per isolated voxel, with 64-byte PBR vertices and
/// 32-bit indices. Used only for reserving space before the live clip.
pub const MAX_CAP_BYTES_PER_CELL: usize = 6 * SCAR_FACE_QUADS * (4 * 64 + 6 * 4);

pub fn textures() -> &'static PbrTextures {
    static MAPS: OnceLock<PbrTextures> = OnceLock::new();
    MAPS.get_or_init(|| {
        let bc = |bytes: &[u8], vk, size| {
            bc::valid(bytes, vk, size).expect("invalid rail PBR texture");
            Box::<[u8]>::from(bytes)
        };
        PbrTextures {
            albedo: bc(asset!("albedo.ktx2"), 146, 2048),
            normal: Some(bc(asset!("normal.ktx2"), 141, 2048)),
            orm: Some(bc(asset!("orm.ktx2"), 145, 2048)),
            burned_orm: Some(bc(asset!("burned_orm.ktx2"), 145, 1024)),
            emissive_qoi: Some(asset!("signal.qoi").into()),
            emissive_strength: 4.5,
            roughness_scale: 1.,
            metallic_scale: 1.,
        }
    })
}

pub fn original(kind: RangeUnitKind, body: &UnitBody) -> Option<&'static UnitBody> {
    use RangeUnitKind::*;
    static FRAMES: [OnceLock<UnitBody>; 42] = [const { OnceLock::new() }; 42];
    let l = Layout::new(kind, body)?;
    let index = match kind {
        RailLoco => l.lanes - 1,
        RailWagon => 8,
        RailBorer => 9,
        RailDeck => 10 + (l.lanes - 1) * 4 + l.slots - 1,
        _ => return None,
    };
    Some(FRAMES[index as usize].get_or_init(|| match kind {
        RailLoco => voxel::unit::rail_loco_bank(l.lanes),
        RailWagon => voxel::unit::rail_wagon(),
        RailBorer => voxel::unit::rail_borer(),
        RailDeck => voxel::unit::rail_deck(l.lanes, l.slots),
        _ => unreachable!(),
    }))
}

#[derive(Clone, Copy)]
struct Vertex {
    p: Vec3,
    n: Vec3,
    t: Vec3,
    w: f32,
    uv: Vec2,
    ao: f32,
    team: f32,
    group: u8,
}

impl Vertex {
    fn mix(self, other: Self, f: f32) -> Self {
        Self {
            p: self.p.lerp(other.p, f),
            n: self.n.lerp(other.n, f),
            t: self.t.lerp(other.t, f),
            uv: self.uv.lerp(other.uv, f),
            ..self
        }
    }

    fn read(r: &mut Reader<'_>) -> Option<Self> {
        let pos = |r: &mut Reader<'_>| Some((r.short()? as i16) as f32 / 200.);
        let p = Vec3::new(pos(r)?, pos(r)?, pos(r)?);
        let vec = |r: &mut Reader<'_>| {
            let v: [u8; 3] = r.take(3)?.try_into().ok()?;
            Some(Vec3::from(v.map(|k| (k as i8) as f32 / 127.)))
        };
        let n = vec(r)?;
        let t = vec(r)?;
        let w = (r.byte()? as i8) as f32;
        let uv = Vec2::new(f32::from(r.short()?), f32::from(r.short()?)) / 65535.;
        let team = f32::from(r.byte()?) / 255.;
        let ao = f32::from(r.byte()?) / 255.;
        let group = r.byte()?;
        if group > 12
            || w.abs() != 1.
            || (n.length() - 1.).abs() > 0.012
            || (t.length() - 1.).abs() > 0.012
            || n.dot(t).abs() > 0.021
        {
            return None;
        }
        Some(Self {
            p,
            n,
            t,
            w,
            uv,
            team,
            ao,
            group,
        })
    }
}

struct Patch {
    first: usize,
    end: usize,
    group: u8,
    lo: Vec3,
    hi: Vec3,
}

struct Shell {
    v: Vec<Vertex>,
    tris: Vec<[usize; 3]>,
    patches: Vec<Patch>,
}

impl Shell {
    fn read(bytes: &[u8]) -> Option<Self> {
        let mut r = Reader { data: bytes, at: 0 };
        if r.take(4)? != b"RSH1" {
            return None;
        }
        let nv = r.number()?;
        let nt = r.number()?;
        if !(1..=175_000).contains(&nv)
            || !(1..=110_000).contains(&nt)
            || bytes.len() != 12 + 20 * nv + 12 * nt
        {
            return None;
        }
        let v = (0..nv)
            .map(|_| Vertex::read(&mut r))
            .collect::<Option<Vec<_>>>()?;
        let mut patches: Vec<Patch> = Vec::new();
        let mut tris = Vec::with_capacity(nt);
        for i in 0..nt {
            let f = [r.number()?, r.number()?, r.number()?];
            let a = *v.get(f[0])?;
            if f.into_iter()
                .any(|k| v.get(k).is_none_or(|b| b.group != a.group))
            {
                return None;
            }
            if patches
                .last()
                .is_none_or(|p| p.group != a.group || p.end - p.first >= 48)
            {
                patches.push(Patch {
                    first: i,
                    end: i,
                    group: a.group,
                    lo: a.p,
                    hi: a.p,
                });
            }
            let patch = patches.last_mut()?;
            for j in f {
                patch.lo = patch.lo.min(v[j].p);
                patch.hi = patch.hi.max(v[j].p);
            }
            patch.end = i + 1;
            tris.push(f);
        }
        Some(Self { v, tris, patches })
    }
}

fn shell(kind: Option<RangeUnitKind>) -> &'static Shell {
    use RangeUnitKind::*;
    static MODELS: [OnceLock<Shell>; 5] = [const { OnceLock::new() }; 5];
    let (slot, bytes) = match kind {
        Some(RailLoco) => (0, asset!("RailLoco.rsh")),
        Some(RailWagon) => (1, asset!("RailWagon.rsh")),
        Some(RailBorer) => (2, asset!("RailBorer.rsh")),
        Some(RailDeck) => (3, asset!("RailDeck.rsh")),
        None => (4, asset!("Bogie.rsh")),
        _ => unreachable!(),
    };
    MODELS[slot].get_or_init(|| Shell::read(bytes).expect("invalid rail shell"))
}

/// Visual motion tags sit outside the physical segment index space. All
/// wheels on a common lateral shaft can share a single rotating draw.
pub const FAN: usize = 300;
pub const CUTTER: usize = 301;
pub const WHEEL: usize = 302;
pub const LOW_WHEEL: usize = 303;
pub const WIDE_WHEEL: usize = 304;

pub struct Piece {
    pub surface: Surface,
    pub buf: MeshBuf,
    pub motion: Option<usize>,
    pub offset: Vec3,
}

impl Piece {
    fn new(motion: Option<usize>, offset: Vec3) -> Self {
        Self {
            surface: Surface::Shell(ATLAS),
            buf: MeshBuf::default(),
            motion,
            offset,
        }
    }
}

#[derive(Clone, Copy)]
struct Module {
    base: Vec3,
    mask: u16,
    axle: f32,
}

fn modules(kind: RangeUnitKind, l: Layout, mut visit: impl FnMut(Module)) {
    use RangeUnitKind::*;
    let deck = kind == RailDeck;
    let (rear, front, mid, axle) = match kind {
        RailLoco => (31.5, 97.5, 18., 8.),
        RailWagon => (26.5, 94.5, 18., 8.),
        RailBorer => (27.5, 87.5, 19., 8.),
        RailDeck if l.scale == 1 => (17.5, 60. * f32::from(l.slots) - 16.5, 18., 7.),
        RailDeck => (17., 60. * f32::from(l.slots) - 17., 18., 6.),
        _ => return,
    };
    for lane in 0..l.lanes {
        let z = mid + 40. * f32::from(lane);
        for slot in 0..l.slots {
            let mut mask = 1 | 1 << 8 | 1 << 9 | 1 << 10;
            if lane + 1 < l.lanes {
                mask |= 1 << 7;
            }
            if deck {
                mask |= if slot == 0 { 1 << 1 } else { 1 << 3 };
                mask |= if slot + 1 == l.slots { 1 << 2 } else { 1 << 4 };
                if lane == 0 {
                    mask |= 1 << 5;
                }
                if lane + 1 == l.lanes {
                    mask |= 1 << 6;
                }
            }
            visit(Module {
                base: Vec3::new(60. * f32::from(slot), 0., z),
                mask,
                axle: 0.,
            });
        }
        for x in [rear, front] {
            visit(Module {
                base: Vec3::new(x, 0., z),
                // In Bogie.rsh, REAR/FRONT are fixed journal covers. They
                // share the wheel projection but never get a drive.
                mask: 1 | 1 << 1 | 1 << 2 | 1 << 11 | 1 << 12,
                axle,
            });
        }
    }
}

impl Module {
    fn wheel_axis(self, group: u8) -> Option<f32> {
        match group {
            1 | 11 if self.axle > 0. => Some(-6.),
            2 | 12 if self.axle > 0. => Some(6.),
            _ => None,
        }
    }

    fn project(self, mut p: Vec3, group: u8) -> Vec3 {
        if self.axle > 0. {
            let k = 1. - RAIL_HEAD_Y / self.axle;
            p.y = RAIL_HEAD_Y + p.y * k;
            if let Some(axis) = self.wheel_axis(group) {
                p.x = axis + (p.x - axis) * k;
            }
        }
        p + self.base
    }

    /// Coordinates against the native cut grid, in dm. The outer scar
    /// follows X and Z exactly. Below the solebar its Y already carries
    /// the rail lift, so cancel that part of the projection for lookup.
    fn registration(self, p: Vec3, group: u8) -> Vec3 {
        let mut q = self.project(p, group);
        if self.axle > 0. && p.y < self.axle {
            q.y = self.base.y + p.y;
        }
        q
    }

    /// Invert registration on a single axis to split the original RSH1
    /// triangle. Interpolate UVs and tangent frames before projecting it.
    fn local_plane(self, axis: usize, group: u8, grid: f32) -> f32 {
        let d = grid - self.base[axis];
        if self.axle <= 0. {
            return d;
        }
        let k = 1. - RAIL_HEAD_Y / self.axle;
        match axis {
            0 => self.wheel_axis(group).map_or(d, |x| x + (d - x) / k),
            1 if d > self.axle => (d - RAIL_HEAD_Y) / k,
            _ => d,
        }
    }

    fn motion(self, group: u8, centre: Vec3) -> Option<(usize, Vec3)> {
        let (id, p) = match group {
            8 | 9 => (
                FAN,
                Vec3::new(if group == 8 { 46.5 } else { 67.5 }, 0., 0.5),
            ),
            10 => (CUTTER, Vec3::new(0., 23.5, 0.5)),
            11 | 12 => {
                let id = if self.axle == 8. {
                    WHEEL
                } else if self.axle == 7. {
                    LOW_WHEEL
                } else {
                    WIDE_WHEEL
                };
                (id, Vec3::new(if group == 11 { -6. } else { 6. }, 4.5, 0.))
            }
            _ => return None,
        };
        let mut offset = self.project(p, group) - centre;
        if group >= 11 {
            offset.z = 0.;
        }
        Some((id, offset))
    }
}

/// A geometric intersection may sit outside its supporting voxel (a lip,
/// roller flange or grille). Resolve that short offset on the *unaltered*
/// native frame. Stable ties follow X-fastest cell order.
fn occupied(body: &UnitBody, p: IVec3) -> bool {
    let v = &body.vol;
    p.x >= 0
        && p.y >= 0
        && p.z >= 0
        && p.x < i32::from(v.nx)
        && p.y < i32::from(v.ny)
        && p.z < i32::from(v.nz)
        && v.get(p.x as usize, p.y as usize, p.z as usize)
}

fn offsets() -> &'static [IVec3] {
    static PROBES: OnceLock<Vec<IVec3>> = OnceLock::new();
    PROBES.get_or_init(|| {
        let mut v = Vec::new();
        for z in -8..=8 {
            for y in -8..=8 {
                for x in -8..=8 {
                    let d = IVec3::new(x, y, z);
                    if d.length_squared() <= 64 {
                        v.push(d);
                    }
                }
            }
        }
        v.sort_unstable_by_key(|p| (p.length_squared(), p.z, p.y, p.x));
        v
    })
}

fn cell(p: IVec3) -> Cell {
    p.to_array().map(|n| n as u8)
}

fn owner(body: &UnitBody, q: IVec3) -> Option<Cell> {
    let end = if body.mm == 100 { 64 } else { 25 };
    for &d in offsets() {
        if d.length_squared() > end {
            break;
        }
        if occupied(body, q + d) {
            return Some(cell(q + d));
        }
    }
    None
}

pub enum State<'a> {
    /// All exterior tiles can retain their indices.
    Intact {
        moving: bool,
    },
    /// A chip still reports its coordinates in the original frame.
    Chip(&'a [Cell]),
    /// Keep the unaffected parts of an operating unit animated.
    Struck,
    Damaged,
}

struct Cut<'a> {
    original: &'a UnitBody,
    present: &'a dyn Fn(Cell) -> bool,
    dent: &'a dyn Fn(Cell) -> f32,
    // In original body dm. Outside this box all triangles are either
    // rejected (chip) or shared with the intact representation (live).
    lo: Vec3,
    hi: Vec3,
    scale: f32,
    chip: bool,
    // One bit per 4x4x4 region. Sparse hits at either end must not split
    // every panel of a 24 m, eight-lane deck into single voxel polygons.
    dirty: Vec<u64>,
}

impl Cut<'_> {
    fn touches(&self, low: Vec3, high: Vec3) -> bool {
        if !low.cmple(self.hi).all() || !high.cmpge(self.lo).all() {
            return false;
        }
        let reach = Vec3::splat(self.reach());
        let block = |p: Vec3| {
            (p / (4. * self.scale))
                .to_array()
                .map(|v| (v as usize).min(63))
        };
        let [x0, y0, z0] = block(low - reach);
        let [x1, y1, z1] = block(high + reach);
        let mask = (u64::MAX << x0) & (u64::MAX >> (63 - x1));
        (z0..=z1).any(|z| (y0..=y1).any(|y| self.dirty[z * 64 + y] & mask != 0))
    }

    fn reach(&self) -> f32 {
        if self.scale == 1. {
            8.01
        } else {
            10.01
        }
    }

    fn scars(&mut self, buf: &mut MeshBuf, select: Option<&[Cell]>, centre: Vec3) {
        let mut record = |p: Cell, chip: bool| {
            let q = IVec3::from_array(p.map(i32::from));
            if !occupied(self.original, q) {
                return;
            }
            let has = (self.present)(p);
            if has && (chip || (self.dent)(p) > 0.) || !has && !chip {
                let [x, y, z] = p.map(|n| usize::from(n / 4));
                self.dirty[z * 64 + y] |= 1u64 << x;
                self.lo = self.lo.min(q.as_vec3() * self.scale);
                self.hi = self.hi.max((q.as_vec3() + Vec3::ONE) * self.scale);
            }
            if has != chip {
                return;
            }
            for (i, (dir, _, _)) in crate::model::SIDES.iter().enumerate() {
                let d = IVec3::new(dir[0] as i32, dir[1] as i32, dir[2] as i32);
                // Derive the outward direction from the surviving voxel.
                let other = if chip { q + d } else { q - d };
                if !occupied(self.original, other) || (self.present)(cell(other)) == has {
                    continue;
                }
                emit_scar_quad(
                    buf,
                    if chip { p } else { cell(other) },
                    i,
                    centre / self.scale,
                    [0.84, 0.8, 0.77, 1.],
                    self.original.mm,
                    1,
                    1,
                );
            }
        };
        if let Some(cells) = select {
            for &p in cells {
                record(p, true);
            }
        } else {
            let v = &self.original.vol;
            for z in 0..v.nz {
                for y in 0..v.ny {
                    for x in 0..v.nx {
                        record([x, y, z], false);
                    }
                }
            }
        }
        if self.scale != 1. {
            for p in &mut buf.pos {
                *p = p.map(|c| c * self.scale);
            }
        }
        let reach = self.reach();
        self.lo -= Vec3::splat(reach);
        self.hi += Vec3::splat(reach);
    }
}

struct Draw {
    module: Module,
    centre: Vec3,
    team: Vec3,
}
impl Draw {
    fn vertex(&self, buf: &mut MeshBuf, v: Vertex, dent: f32) -> u32 {
        let mut n = v.n;
        let mut t = v.t;
        if self.module.axle > 0. {
            let k = 1. - RAIL_HEAD_Y / self.module.axle;
            n.y /= k;
            t.y *= k;
            if self.module.wheel_axis(v.group).is_some() {
                n.x /= k;
                t.x *= k;
            }
        }
        let n = n.normalize_or(Vec3::Y);
        let t = (t - n * t.dot(n)).normalize_or(n.any_orthonormal_vector());
        let idx = buf.pos.len() as u32;
        let p = self.module.project(v.p, v.group) - self.centre;
        buf.pos.push((p - n * (0.12 * dent)).to_array());
        buf.nrm.push(n.to_array());
        buf.tan.push(t.extend(v.w).to_array());
        buf.uv.push(v.uv.to_array());
        let color = Vec3::ONE.lerp(self.team, v.team) * v.ao * (1. - 0.79 * dent);
        buf.col.push(color.extend(1.).to_array());
        idx
    }

    /// Recursively bisect only the touched triangles on cell planes. A
    /// triangle clipped by six half-spaces has at most nine vertices.
    fn sliced(&self, poly: &[Vertex], c: &Cut<'_>, buf: &mut MeshBuf) {
        let mut low = poly[0].p;
        let mut high = low;
        for v in poly.iter().skip(1) {
            low = low.min(v.p);
            high = high.max(v.p);
        }
        let group = poly[0].group;
        let a = self.module.registration(low, group) / c.scale;
        let b = self.module.registration(high, group) / c.scale;
        if c.chip && !c.touches(a * c.scale, b * c.scale) {
            return;
        }
        for axis in 0..3 {
            let bound = ((a[axis] + 0.0001).floor() + (b[axis] - 0.0001).ceil()) * 0.5;
            let mid = bound.floor();
            if mid <= a[axis] + 0.0001 || mid >= b[axis] - 0.0001 {
                continue;
            }
            let plane = self.module.local_plane(axis, group, mid * c.scale);
            let mut left = [poly[0]; 12];
            let mut right = left;
            let (mut l, mut r) = (0, 0);
            let mut prev = *poly.last().unwrap();
            for &v in poly {
                let p = prev.p[axis] - plane;
                let q = v.p[axis] - plane;
                if (p < 0. && q > 0.) || (p > 0. && q < 0.) {
                    let mut edge = prev.mix(v, p / (p - q));
                    edge.p[axis] = plane;
                    left[l] = edge;
                    l += 1;
                    right[r] = edge;
                    r += 1;
                }
                if q <= 0. {
                    left[l] = v;
                    l += 1;
                }
                if q >= 0. {
                    right[r] = v;
                    r += 1;
                }
                prev = v;
            }
            if l >= 3 {
                self.sliced(&left[..l], c, buf);
            }
            if r >= 3 {
                self.sliced(&right[..r], c, buf);
            }
            return;
        }
        // At a boundary choose the interior cell of the oriented panel.
        let mut centre = (a + b) * 0.5;
        for k in 0..3 {
            if (b[k] - a[k]).abs() < 0.0001 {
                centre[k] -= poly[0].n[k] * 0.0001;
            }
        }
        let Some(id) = owner(c.original, centre.floor().as_ivec3()) else {
            return;
        };
        if !(c.present)(id) {
            return;
        }
        let dent = (c.dent)(id).clamp(0., 1.);
        let start = buf.pos.len() as u32;
        for &v in poly {
            self.vertex(buf, v, dent);
        }
        for i in 2..poly.len() {
            let u = poly[i - 1].p - poly[0].p;
            let v = poly[i].p - poly[0].p;
            if u.cross(v).length_squared() > 1e-13 {
                buf.idx
                    .extend([start, start + i as u32 - 1, start + i as u32]);
            }
        }
    }
}

/// Returns meshes already in world units, with their origin at the native
/// frame's pivot. The occupancy and dent callbacks always receive native
/// cell coordinates. No automatic hull is emitted below the armor.
pub fn pieces(
    kind: RangeUnitKind,
    body: &UnitBody,
    pivot: [f32; 3],
    tint: [f32; 3],
    state: State<'_>,
    present: impl Fn(Cell) -> bool,
    dent: impl Fn(Cell) -> f32,
) -> Option<Vec<Piece>> {
    let l = Layout::new(kind, body)?;
    let scale = f32::from(l.scale);
    let centre = Vec3::from(pivot) * scale;
    let moving = matches!(state, State::Intact { moving: true } | State::Struck);
    let peak = tint.into_iter().fold(0.001, f32::max);
    let [r, g, b, _] = look::to_linear(tint.map(|v| {
        let c = (v / peak).clamp(0., 1.);
        0.20 + 0.80 * c * (0.45 + 0.55 * c)
    }));
    let team = Vec3::new(r, g, b);
    let mut out = vec![Piece::new(None, Vec3::ZERO)];
    let mut scars = MeshBuf::default();
    let cut = if matches!(state, State::Intact { .. }) {
        None
    } else {
        let selected = if let State::Chip(list) = state {
            Some(list)
        } else {
            None
        };
        let mut cut = Cut {
            original: original(kind, body)?,
            present: &present,
            dent: &dent,
            lo: Vec3::splat(f32::INFINITY),
            hi: Vec3::splat(f32::NEG_INFINITY),
            scale,
            chip: selected.is_some(),
            dirty: vec![0; 64 * 64],
        };
        cut.scars(&mut scars, selected, centre);
        // Below the solebar the same raised rail-head projection also
        // applies to torn bulkheads. F3 retains native physical coordinates.
        let stop = match (kind, l.scale) {
            (RangeUnitKind::RailDeck, 1) => 7.,
            (RangeUnitKind::RailDeck, _) => 6.,
            _ => 8.,
        };
        // emit_scar_quad gives each bevel its own four vertices. The
        // solebar is on a cell plane for every pitch. Transform the whole
        // face together, including endpoints at the change in slope.
        let k = 1. - RAIL_HEAD_Y / stop;
        for ((quad, normals), tangents) in scars.pos.chunks_exact_mut(4)
            .zip(scars.nrm.chunks_exact_mut(4))
            .zip(scars.tan.chunks_exact_mut(4))
        {
            if quad.iter().any(|p| p[1] + centre.y < stop) {
                for ((p, normal), tangent) in quad.iter_mut().zip(normals).zip(tangents) {
                    let h = p[1] + centre.y;
                    p[1] += RAIL_HEAD_Y * (1. - h / stop).max(0.);
                    let n = Vec3::new(normal[0], normal[1] / k, normal[2]).normalize();
                    let t = Vec3::new(tangent[0], tangent[1] * k, tangent[2]).normalize();
                    *normal = n.to_array();
                    *tangent = t.extend(tangent[3]).to_array();
                }
            }
        }
        Some(cut)
    };
    let mut remap = Vec::<u32>::new();
    modules(kind, l, |module| {
        let asset = shell((module.axle == 0.).then_some(kind));
        let touches = |c: &Cut<'_>, group, lo, hi| {
            c.touches(module.registration(lo, group), module.registration(hi, group))
        };
        remap.clear();
        let mut frames = [0usize; 13];
        // A cut freezes the affected drive in its native pose. Never split
        // a rotating solid between moving and stationary draw calls.
        let mut locked = 0u16;
        if moving {
            if let Some(c) = &cut {
                for patch in &asset.patches {
                    if patch.group >= 8 && touches(c, patch.group, patch.lo, patch.hi)
                    {
                        locked |= 1 << patch.group;
                    }
                }
            }
        }
        for patch in &asset.patches {
            let group = patch.group;
            if module.mask & (1 << group) == 0 {
                continue;
            }
            let crossing = cut
                .as_ref()
                .filter(|c| touches(c, group, patch.lo, patch.hi));
            if crossing.is_none() && cut.as_ref().is_some_and(|c| c.chip) {
                continue;
            }
            let frame = &mut frames[group as usize];
            if moving && group >= 8 && *frame == 0 && locked & (1 << group) == 0 {
                if let Some((motion, offset)) = module.motion(group, centre) {
                    *frame = out
                        .iter()
                        .position(|p| p.motion == Some(motion) && p.offset == offset)
                        .unwrap_or_else(|| {
                            out.push(Piece::new(Some(motion), offset));
                            out.len() - 1
                        });
                }
            }
            let piece = &mut out[*frame];
            let draw = Draw {
                module,
                centre: centre + piece.offset,
                team,
            };
            let buf = &mut piece.buf;
            for &f in &asset.tris[patch.first..patch.end] {
                if let Some(c) = crossing {
                    let [a, b, d] = f.map(|i| asset.v[i].p);
                    if touches(c, group, a.min(b).min(d), a.max(b).max(d)) {
                        draw.sliced(&f.map(|i| asset.v[i]), c, buf);
                        continue;
                    }
                    if c.chip {
                        continue;
                    }
                }
                if remap.is_empty() {
                    remap.resize(asset.v.len(), u32::MAX);
                }
                for i in f {
                    if remap[i] == u32::MAX {
                        remap[i] = draw.vertex(buf, asset.v[i], 0.);
                    }
                    buf.idx.push(remap[i]);
                }
            }
        }
    });
    if !scars.is_empty() {
        out.push(Piece {
            surface: Surface::Cut,
            buf: scars,
            motion: None,
            offset: Vec3::ZERO,
        });
    }
    out.retain(|p| !p.buf.is_empty());
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use RangeUnitKind::*;

    const TINT: [f32; 3] = [0.27, 0.46, 0.75];

    #[test]
    fn rail_shell_rejects_truncated_streams_and_impossible_indices() {
        let src = asset!("Bogie.rsh");
        assert!(Shell::read(&src[..src.len() - 1]).is_none());
        let mut bad = src.to_vec();
        bad[src.len() - 4..].fill(255);
        assert!(Shell::read(&bad).is_none());
        let maps = textures();
        assert!(maps.emissive_qoi.as_deref().unwrap().starts_with(b"qoif"));
        assert!(maps.normal.is_some() && maps.orm.is_some() && maps.burned_orm.is_some());
    }

    fn audit(kind: RangeUnitKind, b: UnitBody) {
        let l = Layout::new(kind, &b).unwrap();
        let original = original(kind, &b).unwrap();
        assert_eq!(original.vol.cols, b.vol.cols);
        let mut trucks = 0;
        let mut bodies = 0;
        let mut rear = 0;
        let mut front = 0;
        let mut links = 0;
        let high = Vec3::from([b.vol.nx, b.vol.ny, b.vol.nz].map(f32::from)) * f32::from(l.scale);
        modules(kind, l, |m| {
            let mesh = shell((m.axle == 0.).then_some(kind));
            if m.axle > 0. {
                trucks += 1;
            } else {
                bodies += 1;
                rear += (m.mask >> 1) & 1;
                front += (m.mask >> 2) & 1;
                links += (m.mask >> 7) & 1;
            }
            for v in mesh.v.iter().step_by(71) {
                if m.mask & (1 << v.group) == 0 {
                    continue;
                }
                let p = m.project(v.p, v.group);
                assert!(p.cmpge(Vec3::new(-0.001, 1.999, -0.001)).all());
                assert!(
                    p.cmple(high + Vec3::splat(0.001)).all(),
                    "{kind:?} {p:?} exceeds {high:?}"
                );
                let q = (m.registration(v.p, v.group) / f32::from(l.scale)).floor().as_ivec3();
                assert!(owner(&b, q).is_some(), "{kind:?} unregistered {q:?}");
            }
        });
        assert_eq!(trucks, l.lanes * 2);
        assert_eq!(bodies, l.lanes * l.slots);
        assert_eq!(links, u16::from(l.lanes - 1) * u16::from(l.slots));
        if kind == RailDeck {
            assert_eq!(rear, u16::from(l.lanes));
            assert_eq!(front, u16::from(l.lanes));
        }
    }

    #[test]
    fn rail_shell_covers_42_actual_assemblies_and_both_pitches() {
        audit(RailWagon, voxel::unit::rail_wagon());
        audit(RailBorer, voxel::unit::rail_borer());
        for n in 1..=8 {
            audit(RailLoco, voxel::unit::rail_loco_bank(n));
            for k in 1..=4 {
                audit(RailDeck, voxel::unit::rail_deck(n, k));
            }
        }
    }

    fn area(parts: &[Piece]) -> f64 {
        parts
            .iter()
            .filter(|part| part.surface == Surface::Shell(ATLAS))
            .map(|part| {
                let b = &part.buf;
                assert_eq!(b.nrm.len(), b.pos.len());
                assert_eq!(b.uv.len(), b.pos.len());
                assert_eq!(b.tan.len(), b.pos.len());
                assert_eq!(b.col.len(), b.pos.len());
                b.idx
                    .chunks_exact(3)
                    .map(|tri| {
                        let [a, b, c] = [0, 1, 2].map(|i| Vec3::from(b.pos[tri[i] as usize]));
                        f64::from((b - a).cross(c - a).length()) * 0.5
                    })
                    .sum::<f64>()
            })
            .sum()
    }

    // Count a double-sided ray through the entire shell including fracture
    // caps. Any hidden backing mesh would incorrectly stop it.
    fn blocked(parts: &[Piece], ray: Vec2) -> bool {
        parts.iter().any(|p| {
            p.buf.idx.chunks_exact(3).any(|tri| {
                let [a, b, c] = [0, 1, 2]
                    .map(|i| (Vec3::from(p.buf.pos[tri[i] as usize]) + p.offset).truncate());
                let d = (b - a).perp_dot(c - a);
                if d.abs() < 1e-6 {
                    return false;
                }
                let s = (ray - a).perp_dot(c - a) / d;
                let t = (b - a).perp_dot(ray - a) / d;
                s >= 0. && t >= 0. && s + t <= 1.
            })
        })
    }

    #[test]
    fn rail_shell_journals_stay_round_and_fixed_at_each_mount() {
        let bogie = shell(None);
        for (axle, drive) in [(8., WHEEL), (7., LOW_WHEEL), (6., WIDE_WHEEL)] {
            let m = Module {
                base: Vec3::new(31.5, 0., 18.),
                mask: u16::MAX,
                axle,
            };
            let k = 1. - RAIL_HEAD_Y / axle;
            for (fixed, rolling) in [(1, 11), (2, 12)] {
                assert!(m.motion(fixed, Vec3::ZERO).is_none());
                let (tag, pivot) = m.motion(rolling, Vec3::ZERO).unwrap();
                assert_eq!(tag, drive);
                for side in [-1., 1.] {
                    let mut lo = Vec2::splat(f32::INFINITY);
                    let mut hi = Vec2::splat(f32::NEG_INFINITY);
                    let mut count = 0;
                    for v in bogie.v.iter().filter(|v| {
                        v.group == fixed && (v.p.z - side * 14.2).abs() < 0.001
                    }) {
                        let xy = m.project(v.p, fixed).truncate();
                        lo = lo.min(xy);
                        hi = hi.max(xy);
                        count += 1;
                    }
                    assert!(count >= 16, "missing journal in Bogie.rsh");
                    let diameter = hi - lo;
                    assert!((diameter.x / diameter.y - 1.).abs() < 0.0001);
                    assert!((diameter.x - 4.62 * k).abs() < 0.001);
                    assert!(((hi + lo) * 0.5).distance(pivot.truncate()) < 0.001);
                }
                // Wheels and bearings agree on every boundary plane in
                // their rest pose. A hit freezes the affected drive there.
                for group in [fixed, rolling] {
                    for v in bogie.v.iter().filter(|v| v.group == group) {
                        let q = m.registration(v.p, group);
                        for i in 0..3 {
                            assert!((m.local_plane(i, group, q[i]) - v.p[i]).abs() < 0.0001);
                        }
                        let mut at = q;
                        at.y += RAIL_HEAD_Y * (1. - q.y / axle).max(0.);
                        assert!(at.distance(m.project(v.p, group)) < 0.0001);
                    }
                }
            }
        }
    }

    #[test]
    fn rail_shell_wheel_cut_meets_both_caps_at_the_mounted_plane() {
        let body = voxel::unit::rail_loco();
        // The rear wheel is centred at x=25.5. Removing x>=27 through
        // its tread used to put the shell edge at 26.625 and cap at 27.
        let mask = |[x, y, _]: Cell| (27..=29).contains(&x) && y < 7;
        let mut removed = Vec::new();
        for z in 0..body.vol.nz {
            for y in 0..7 {
                for x in 27..=29 {
                    if body.vol.get(x, y, z.into()) {
                        removed.push([x as u8, y as u8, z]);
                    }
                }
            }
        }
        let intact = pieces(
            RailLoco, &body, [0.; 3], TINT, State::Intact { moving: true }, |_| true, |_| 0.,
        ).unwrap();
        let hull = pieces(
            RailLoco, &body, [0.; 3], TINT, State::Struck, |p| !mask(p), |_| 0.,
        ).unwrap();
        let chip = pieces(
            RailLoco, &body, [0.; 3], TINT, State::Chip(&removed), mask, |_| 0.,
        ).unwrap();
        assert!(chip.iter().all(|part| part.motion.is_none()));
        assert!(hull.iter().any(|part| part.motion == Some(WHEEL) && part.offset.x > 90.));
        assert!(!hull.iter().any(|part| part.motion == Some(WHEEL)
            && (part.offset.x - 25.5).abs() < 0.001));
        for parts in [&hull, &chip] {
            let mut rim = false;
            let mut cap = false;
            for part in parts {
                for (i, pos) in part.buf.pos.iter().enumerate() {
                    let p = Vec3::from(*pos) + part.offset;
                    if (p.x - 27.).abs() < 0.001 && (27.0..=29.0).contains(&p.z) {
                        if part.surface == Surface::Cut {
                            cap |= (p.y - RAIL_HEAD_Y).abs() < 0.001;
                        } else {
                            rim |= (2.2..2.65).contains(&p.y);
                        }
                    }
                    let n = Vec3::from(part.buf.nrm[i]);
                    let [x, y, z, hand] = part.buf.tan[i];
                    let t = Vec3::new(x, y, z);
                    assert!(n.is_normalized() && t.is_normalized());
                    assert!(n.dot(t).abs() < 0.001 && hand.abs() == 1.);
                }
            }
            assert!(rim && cap, "wheel rim and torn lip must share x=27");
        }
        let total = area(&intact);
        assert!((area(&hull) + area(&chip) - total).abs() < total * 0.0001);
    }

    #[test]
    fn rail_shell_open_breach_and_chip_are_complementary() {
        let body = voxel::unit::rail_loco();
        let mask = |[x, y, _]: Cell| (23..=36).contains(&x) && (15..=29).contains(&y);
        let mut removed = Vec::new();
        for z in 0..body.vol.nz {
            for y in 15..=29 {
                for x in 23..=36 {
                    if body.vol.get(x, y, z.into()) {
                        removed.push([x as u8, y as u8, z]);
                    }
                }
            }
        }
        let all = pieces(
            RailLoco,
            &body,
            [0.; 3],
            TINT,
            State::Intact { moving: true },
            |_| true,
            |_| 0.,
        )
        .unwrap();
        let hull = pieces(
            RailLoco,
            &body,
            [0.; 3],
            TINT,
            State::Struck,
            |p| !mask(p),
            |_| 0.,
        )
        .unwrap();
        let chip = pieces(
            RailLoco,
            &body,
            [0.; 3],
            TINT,
            State::Chip(&removed),
            mask,
            |_| 0.,
        )
        .unwrap();
        assert!(all.iter().all(|p| p.surface == Surface::Shell(ATLAS)));
        assert!(hull.iter().any(|p| p.surface == Surface::Cut));
        assert!(chip.iter().any(|p| p.surface == Surface::Cut));
        assert!(hull
            .iter()
            .any(|p| p.motion == Some(WHEEL) && p.offset.x > 90.));
        assert!(chip.iter().all(|p| p.motion.is_none()));
        let ray = Vec2::new(29.412, 21.578);
        assert!(blocked(&all, ray));
        assert!(!blocked(&hull, ray));
        assert!(blocked(&chip, ray));
        let total = area(&all);
        let after = area(&hull) + area(&chip);
        assert!(
            (total - after).abs() < total * 0.0001,
            "unpaired shell: {total} {after}"
        );
    }
}
