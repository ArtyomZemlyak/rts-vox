//! Damage meshing runs off the frame thread; a bounded job per changed unit.
use super::*;
use render::model::polygon;
use bevy::tasks::{block_on, poll_once, AsyncComputeTaskPool, Task};
pub(super) use sim_core::blast::read_model::geometry::Revision;
#[cfg(test)]
use sim_core::blast::read_model::geometry::View;
use sim_core::blast::read_model::geometry::{Cursor, Mesh as Snapshot, Sampling};
pub(super) struct Pending {
    revision: Revision,
    publish: Option<(ModelKey, u16)>,
    task: Task<Vec<Built>>,
}
struct Built {
    mesh: Mesh,
    finish: usize,
    local: Transform,
    segment: Option<usize>,
    turret: bool,
}
pub(super) const TINT_BUCKETS: usize = 4;

pub(super) fn tint_bucket(allied: Option<bool>, id: usize) -> u8 {
    match allied {
        Some(true) => 0,
        Some(false) => 1,
        None if id == 0 => 2,
        None => 3,
    }
}

pub(super) fn tint_of_bucket(bucket: u8) -> [f32; 3] {
    match bucket {
        0 => [0.14, 0.30, 0.40],
        1 => [0.44, 0.17, 0.12],
        2 => [0.38, 0.34, 0.25],
        _ => [0.22, 0.32, 0.27],
    }
}

pub(super) fn body_tint(allied: Option<bool>, id: usize) -> [f32; 3] {
    tint_of_bucket(tint_bucket(allied, id))
}

#[derive(Clone, Debug)]
pub(super) struct CachedPart {
    pub(super) handle: Handle<Mesh>,
    pub(super) finish: usize,
    pub(super) local: Transform,
    pub(super) segment: Option<usize>,
    pub(super) turret: bool,
}

// A mixed range can contain different models with the same tint and view.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct ModelKey {
    pack: u8,
    view: usize,
    tint: usize,
}

impl ModelKey {
    fn new(pack: &render::model::polygon::Pack, polygonal: bool, atlas: bool, tint: u8) -> Self {
        Self {
            pack: pack.catalog_index(),
            view: if !polygonal { 0 } else if atlas { 2 } else { 1 },
            tint: usize::from(tint),
        }
    }
}

// Root plus up to twelve moving links in the quadruped pack.
fn group_bit(segment: Option<usize>) -> u16 {
    match segment {
        None => 1,
        Some(i) if i < 15 => 2 << i,
        _ => 0,
    }
}

#[derive(Default)]
struct ModelParts {
    ready: u16,
    parts: Vec<CachedPart>,
}

impl ModelParts {
    fn prepare(
        &mut self, meshes: &Assets<Mesh>, key: ModelKey, snapshot: &Snapshot,
        template: &voxel::unit::UnitBody,
    ) -> (u16, Option<(ModelKey, u16)>) {
        self.validate(meshes);
        let reusable = reusable_groups(snapshot, template);
        (reusable & self.ready, (reusable != 0).then_some((key, reusable)))
    }

    fn validate(&mut self, meshes: &Assets<Mesh>) {
        if self.parts.iter().any(|p| !meshes.contains(&p.handle)) {
            *self = Self::default();
        }
    }

    /// Keep a full pristine group when it first appears, even on a damaged
    /// checkpoint. Two simultaneous jobs can finish in either order. The
    /// first handle wins and other units reuse it without a second upload.
    fn publish(
        &mut self,
        built: Vec<Built>,
        reusable: u16,
        meshes: &mut Assets<Mesh>,
    ) -> Vec<Built> {
        let mut unique = Vec::new();
        for mut part in built {
            let bit = group_bit(part.segment);
            if reusable & bit == 0 {
                unique.push(part);
            } else if self.ready & bit == 0 {
                part.mesh.asset_usage |= RenderAssetUsages::MAIN_WORLD;
                self.parts.push(CachedPart {
                    handle: meshes.add(part.mesh),
                    finish: part.finish,
                    local: part.local,
                    segment: part.segment,
                    turret: part.turret,
                });
            }
        }
        self.ready |= reusable;
        unique
    }
}

// Cold loads admit one new model. On an explicit view change charge
// individual cache misses by their cell count, including tint variants.
// Small assets have a minimum charge so a custom catalogue stays bounded.
struct ImmediateBuilds {
    available: usize,
    first: bool,
}

impl ImmediateBuilds {
    fn new(switching: bool) -> Self {
        Self { available: if switching { u16::MAX as usize } else { 0 }, first: true }
    }

    fn admit(&mut self, n: usize) -> bool {
        let work = n.max(4096);
        // A single custom model can be larger than the aggregate allowance.
        if !self.first && self.available < work {
            return false;
        }
        self.first = false;
        self.available = self.available.saturating_sub(work);
        true
    }
}

pub(super) struct PristineTemplateCache {
    polygonal: bool,
    model_parts: std::collections::BTreeMap<ModelKey, ModelParts>,
    entries: [[Option<Vec<CachedPart>>; TINT_BUCKETS]; RangeUnitKind::COUNT],
}

impl Default for PristineTemplateCache {
    fn default() -> Self {
        Self {
            polygonal: false,
            model_parts: default(),
            entries: std::array::from_fn(|_| std::array::from_fn(|_| None)),
        }
    }
}

impl PristineTemplateCache {
    pub(super) fn get_or_build(
        &mut self,
        kind: RangeUnitKind,
        tint_bucket: u8,
        pristine: &voxel::unit::UnitBody,
        skins: &SkinBindings,
        meshes: &mut Assets<Mesh>,
    ) -> &[CachedPart] {
        let kind_idx = kind.index();
        let bucket_idx = usize::from(tint_bucket).min(TINT_BUCKETS - 1);
        let slot = &mut self.entries[kind_idx][bucket_idx];
        let valid = slot
            .as_ref()
            .is_some_and(|parts| parts.iter().all(|p| meshes.contains(&p.handle)));
        if !valid {
            *slot = Some(
                build_pristine(kind, bucket_idx as u8, pristine, skins, self.polygonal)
                    .into_iter()
                    .map(|mut b| {
                        // Section view needs the original vertices in the main world.
                        b.mesh.asset_usage |= RenderAssetUsages::MAIN_WORLD;
                        CachedPart {
                            handle: meshes.add(b.mesh),
                            finish: b.finish,
                            local: b.local,
                            segment: b.segment,
                            turret: b.turret,
                        }
                    })
                    .collect(),
            );
        }
        slot.as_ref().unwrap()
    }
}

pub(super) fn pristine_template_parts<'a>(
    cache: &'a mut PristineTemplateCache,
    kind: RangeUnitKind,
    tint_bucket: u8,
    pristine: &voxel::unit::UnitBody,
    skins: &SkinBindings,
    meshes: &mut Assets<Mesh>,
) -> &'a [CachedPart] {
    cache.get_or_build(kind, tint_bucket, pristine, skins, meshes)
}

fn matches_pristine_body(
    body: &voxel::unit::UnitBody,
    pristine: &voxel::unit::UnitBody,
) -> bool {
    body.mm == pristine.mm
        && body.turret_y == pristine.turret_y
        && body.vol.nx == pristine.vol.nx
        && body.vol.ny == pristine.vol.ny
        && body.vol.nz == pristine.vol.nz
        && body.vol.cols == pristine.vol.cols
        && body.segments.len() == pristine.segments.len()
        && body.segments.iter().zip(&pristine.segments).all(|(a, b)| {
            a.attach == b.attach
                && a.body.mm == b.body.mm
                && a.body.vol.nx == b.body.vol.nx
                && a.body.vol.ny == b.body.vol.ny
                && a.body.vol.nz == b.body.vol.nz
                && a.body.vol.cols == b.body.vol.cols
        })
}

pub(super) fn is_pristine_unit(
    revision: Revision,
    unit: &sim_core::blast::RangeUnit,
    pristine: &voxel::unit::UnitBody,
) -> bool {
    revision.damage == 0
        && revision.removed == 0
        && !revision.dead
        && unit.status.alive
        && unit.removed.is_empty()
        && unit.seg_removed.is_empty()
        && unit.dents.is_empty()
        && unit.segment_dents().is_empty()
        && unit.seg_gone.iter().all(|&gone| !gone)
        && matches_pristine_body(&unit.body, pristine)
}

pub(super) fn split_crawler_cutter(
    body: &voxel::unit::UnitBody,
) -> (voxel::unit::UnitBody, voxel::unit::UnitBody) {
    let mut hull = body.clone();
    let mut head = voxel::unit::UnitBody::new_scaled(
        body.vol.nx,
        body.vol.ny,
        body.vol.nz,
        8,
        body.mm,
    );
    // Both pictures retain the template frame. Their complementary masks
    // assign each visible detail to either the rotor or the fixed housing.
    head.turret_y = body.turret_y;
    for x in 150..174 {
        for y in 0..usize::from(body.vol.ny) {
            for z in 0..usize::from(body.vol.nz) {
                if body.vol.get(x, y, z) && body.part_at(x, y, z) == voxel::unit::Part::Weapon {
                    head.set(x, y, z, voxel::unit::Part::Weapon);
                    head.set_finish(x, y, z, body.finish_at(x, y, z));
                    hull.remove(x, y, z);
                }
            }
        }
    }
    (hull, head)
}

fn build_pristine(
    kind: RangeUnitKind,
    tint_bucket: u8,
    pristine: &voxel::unit::UnitBody,
    skins: &SkinBindings,
    detailed: bool,
) -> Vec<Built> {
    let tint = tint_of_bucket(tint_bucket);
    let centre = Vec3::from(render::model::root_centre(pristine));
    let mut result = Vec::new();
    let mut draw = |body: &voxel::unit::UnitBody,
                    pivot: [f32; 3],
                    pos: Vec3,
                    rot: Quat,
                    segment: Option<usize>,
                    rows: (usize, usize),
                    turret: bool| {
        let mut bufs = std::array::from_fn(|_| MeshBuf::default());
        if !matches!(segment, None | Some(255))
            || render::model::tower_mesh(kind, body, turret, tint, &mut bufs, |_| 0.0).is_none()
        {
            render::model::unit_to_mesh(
                body,
                tint,
                rows,
                pivot,
                &mut bufs,
                render::model::stock_paint(kind, segment),
                |_| 0.0,
            );
        }
        if detailed && rows.0 < rows.1 {
            polygon::series::draw(kind, body, segment, turret, pivot, tint, &mut bufs,
                |[x,y,z]| (rows.0..rows.1).contains(&usize::from(y))
                    && body.vol.get(x.into(), y.into(), z.into()),
                |_| 0., None);
        }
        let scale = body.mm as f32 / voxel::unit::WORLD_MM as f32;
        for (k, buf) in bufs.iter_mut().enumerate() {
            if buf.idx.is_empty() {
                continue;
            }
            if kind == RangeUnitKind::ArtilleryTurretT3
                && k == usize::from(voxel::unit::FINISH_STEEL - 1)
            {
                siege_steel(buf);
            }
            weather(buf, k);
            for p in &mut buf.pos {
                *p = p.map(|v| v * scale);
            }
            result.push(Built {
                mesh: mesh(buf),
                finish: k,
                local: Transform::from_translation(pos).with_rotation(rot),
                segment,
                turret,
            });
        }
    };
    let (shell, cutter) = if kind == RangeUnitKind::Crawler {
        let (hull, head) = split_crawler_cutter(pristine);
        (Some(hull), Some(head))
    } else {
        (None, None)
    };
    let root = shell.as_ref().unwrap_or(pristine);
    draw(
        root,
        centre.to_array(),
        Vec3::ZERO,
        Quat::IDENTITY,
        None,
        (0, usize::from(pristine.turret_y)),
        false,
    );
    draw(
        root,
        centre.to_array(),
        Vec3::ZERO,
        Quat::IDENTITY,
        None,
        (usize::from(pristine.turret_y), usize::MAX),
        true,
    );
    if let Some(head) = &cutter {
        draw(
            head,
            centre.to_array(),
            Vec3::ZERO,
            Quat::IDENTITY,
            Some(255),
            (0, usize::MAX),
            false,
        );
    }
    for (seg, (segment, frame)) in pristine
        .segments
        .iter()
        .zip(render::model::segment_frames(pristine, 0.01))
        .enumerate()
    {
        let clipped = skins.clipped(pristine, pristine, seg);
        draw(
            &clipped,
            render::model::pivot_centre(&segment.attach),
            frame.pos,
            frame.rot,
            Some(seg),
            (0, usize::MAX),
            frame.turret,
        );
    }
    result
}
/// The siege turret uses ivory armour and team-coloured stripes, while
/// retaining the existing steel material and ordinary destructible voxels.
pub(super) fn siege_steel(buf: &mut MeshBuf) {
    let ivory = look::to_linear([0.84, 0.82, 0.77]);
    for c in &mut buf.col {
        c[0] = ivory[0];
        c[1] = ivory[1];
        c[2] = ivory[2];
    }
}
#[cfg(test)]
fn build(unit: &Snapshot, pristine: &voxel::unit::UnitBody, skins: &SkinBindings) -> Vec<Built> {
    build_body(unit, pristine, skins, None, StockView::Cells, None)
}

// A damaged bearing does not invalidate the other wheels or the hull.
// A bit is set only when the exact immutable template handles will be
// installed together with the newly built parts of this same snapshot.
fn reusable_groups(snapshot: &Snapshot, pristine: &voxel::unit::UnitBody) -> u16 {
    if snapshot.revision.dead {
        return 0;
    }
    let body = &snapshot.body;
    let mut mask = u16::from(snapshot.dents.is_empty() && body.vol.cols == pristine.vol.cols);
    for (i,(a,b)) in body.segments.iter().zip(&pristine.segments).enumerate() {
        if i < 15 && !snapshot.seg_gone[i] && a.attach == b.attach
            && a.body.vol.cols == b.body.vol.cols
            && !snapshot.segment_dents.keys().any(|&(s,_)| usize::from(s)==i)
        {
            mask |= group_bit(Some(i));
        }
    }
    mask
}

#[derive(Clone, Copy)]
struct ModelDraw<'a> {
    pack: &'a polygon::Pack,
    polygonal: bool,
    shared: u16,
    atlas: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StockView {
    Imported,
    Cells,
    Equipped,
}

fn build_body(
    unit: &Snapshot,
    pristine: &voxel::unit::UnitBody,
    skins: &SkinBindings,
    raster: Option<&str>,
    view: StockView,
    model: Option<ModelDraw<'_>>,
) -> Vec<Built> {
    let stock = view != StockView::Imported;
    let config = &unit.config;
    let shared = model.map_or(0, |p| p.shared);
    // A bound body always uses the same ownership map, including with F3 off.
    let id = unit.id;
    let mut result = Vec::new();
    let centre = Vec3::from(render::model::root_centre(&unit.body));
    let mut draw = |body: &voxel::unit::UnitBody,
                    pivot: [f32; 3],
                    pos: Vec3,
                    rot: Quat,
                    segment: Option<usize>,
                    rows: (usize, usize),
                    turret: bool| {
        if shared & group_bit(segment) != 0 || (model.is_some() && rows.0 == rows.1) {
            return;
        }
        let mut bufs = std::array::from_fn(|_| MeshBuf::default());
        // Every segment owns local cells. Only the cutter shares the
        // chassis volume. Root dents can cross through explicit skin links.
        let local = segment.filter(|&s| s != 255);
        let (before, now) = match local {
            Some(s) => (&pristine.segments[s].body.vol, &body.vol),
            None => (&pristine.vol, &unit.body.vol),
        };
        let lost = |v: Vec3| {
            let [x, y, z] = v.floor().as_ivec3().to_array().map(|q| q as usize);
            x < before.nx as usize && y < before.ny as usize && z < before.nz as usize
                && before.get(x, y, z) && !now.get(x, y, z)
        };
        let dent = |cell: [u8; 3]| {
            let severity = |body: &voxel::unit::UnitBody, p: [u8; 3], work| {
                let cost = sim_core::blast::unit_work(body, p.map(usize::from), config);
                (work as f32 / cost.max(1) as f32).clamp(0.0, 1.0)
            };
            let Some(seg) = local else {
                return unit.dents.get(&cell).map_or(0., |&work| severity(body, cell, work));
            };
            let direct = unit.segment_dents.get(&(seg as u8, cell))
                .map_or(0., |&work| severity(body, cell, work));
            if !stock || unit.dents.is_empty() {
                return direct;
            }
            let backing = skins.owner(pristine, seg, cell)
                .and_then(|p| unit.dents.get(&p).map(|&work| severity(&unit.body, p, work)))
                .unwrap_or(0.);
            direct.max(backing)
        };
        let tower = if stock && matches!(segment, None | Some(255)) && raster.is_none() {
            render::model::tower_mesh(
                unit.revision.kind, body, turret, body_tint(unit.allied, id), &mut bufs, dent,
            )
        } else {
            None
        };
        let damaged_part = segment.filter(|&s| raster.is_none() && s != 255 && unit.revision.damage > 0);
        let owners = if let Some(plan) = model {
            plan.pack.draw(segment, pivot, body_tint(unit.allied, id), &mut bufs,
                |[x, y, z]| (rows.0..rows.1).contains(&usize::from(y))
                    && body.vol.get(x as usize, y as usize, z as usize),
                dent, polygon::View::select(plan.polygonal, plan.atlas));
            None
        } else if let Some(seg) = damaged_part {
            // A segment cell belongs to this part, regardless of its pose,
            // bevel normal or the location of a neighbouring hull panel.
            render::model::segment_to_mesh(
                body, &pristine.segments[seg].body, body_tint(unit.allied, id), pivot, &mut bufs,
                if stock { render::model::stock_paint(unit.revision.kind, segment) } else { None },
                dent,
            );
            None
        } else if let Some(micro) = raster {
            let local = segment.map(|seg| render::model::segment_micro(pristine,seg,micro));
            let micro = local.as_deref().unwrap_or(micro);
            if rows.0 == rows.1 {
                return;
            }
            Some(render::model::imported_body_to_mesh(
                body, body_tint(unit.allied, id), pivot, &mut bufs, micro, dent,
            ))
        } else if tower.is_some() {
            tower
        } else {
            render::model::unit_to_mesh(
                body,
                body_tint(unit.allied, id),
                rows,
                pivot,
                &mut bufs,
                if stock {
                    render::model::stock_paint(unit.revision.kind, segment)
                } else {
                    None
                },
                dent,
            )
        };
        let base_len = bufs.each_ref().map(|b| b.pos.len());
        if view == StockView::Equipped && rows.0 < rows.1 {
            polygon::series::draw(unit.revision.kind, body, segment, turret, pivot,
                body_tint(unit.allied, id), &mut bufs,
                |[x,y,z]| (rows.0..rows.1).contains(&usize::from(y)) &&
                    body.vol.get(x.into(),y.into(),z.into()),dent,None);
        }
        let mut batch = model.filter(|p| p.polygonal && p.atlas).map(|_| model_atlas::buffer(bufs.iter()));
        for (k, buf) in bufs.iter_mut().enumerate() {
            if buf.idx.is_empty() {
                continue;
            }
            if unit.revision.kind == RangeUnitKind::ArtilleryTurretT3
                && k == usize::from(voxel::unit::FINISH_STEEL - 1)
            {
                siege_steel(buf);
            }
            if model.is_none() || !unit.revision.dead {
                weather(buf, k);
            }
            if model.is_none() && unit.revision.damage > 0 && damaged_part.is_none() {
                // Quadrant ownership covers the voxel hull. The continuous
                // parts already used their own clipped owners and dent depths.
                for j in 0..base_len[k] {
                    let normal = Vec3::from(buf.nrm[j]);
                    let local = Vec3::from(buf.pos[j]) + Vec3::from(pivot) - normal * 0.08;
                    let cell = local.floor().as_ivec3();
                    let local_cell = cell.cmpge(IVec3::ZERO).all().then_some([
                        cell.x as u8,
                        cell.y as u8,
                        cell.z as u8,
                    ]);
                    let face = owners.as_ref().map(|cells| cells[k][j / 4]);
                    let owner = face.map(|f| f.cell).or(local_cell);
                    let severity = owner.map_or(0.0, dent);
                    if severity > 0.0 {
                        let mark = owner.or(local_cell).unwrap();
                        let p = Vec3::from(mark.map(|v| v as f32)) + Vec3::splat(0.5);
                        let grain = (p.dot(Vec3::new(17.1, 7.7, 23.3)).sin() * 437.1)
                            .fract()
                            .abs();
                        let steel = Vec3::new(0.14, 0.155, 0.165) * (0.65 + grain * 0.7);
                        let burned = Vec3::new(0.026, 0.03, 0.035);
                        let col = steel.lerp(burned, severity * 0.85);
                        buf.col[j] = [col.x, col.y, col.z, 1.0];
                        // Sub-voxel deformation is presentation of the
                        // persisted work, never a second collision body.
                        if owners.is_none() {
                            buf.pos[j] = (Vec3::from(buf.pos[j]) - normal * severity * 0.13).to_array();
                        }
                    }
                    let Some(owner) = owner else {
                        continue;
                    };
                    let p = Vec3::from(owner.map(|v| v as f32)) + Vec3::splat(0.5);
                    let outward = face.map_or(normal, |face| face.outward());
                    let cut = lost(p + outward * 0.55);
                    let scorched = cut
                        || [
                            Vec3::X,
                            Vec3::NEG_X,
                            Vec3::Y,
                            Vec3::NEG_Y,
                            Vec3::Z,
                            Vec3::NEG_Z,
                        ]
                        .iter()
                        .any(|d| lost(p + *d * 1.4));
                    if scorched {
                        let grain = (p.dot(Vec3::new(17.1, 7.7, 23.3)).sin() * 437.1)
                            .fract()
                            .abs();
                        let c = if cut {
                            0.038 + grain * 0.065
                        } else {
                            0.025 + grain * 0.022
                        };
                        buf.col[j] = [c, c * 0.95, c * 0.87, 1.0];
                    }
                }
            }
            if unit.revision.dead {
                wreck::charred(buf, k);
            } else {
                render::model::finish_damage(buf, false);
            }
            let scale = body.mm as f32 / voxel::unit::WORLD_MM as f32;
            for p in &mut buf.pos {
                *p = p.map(|v| v * scale);
            }
            if let Some(dst) = &mut batch {
                model_atlas::append(dst,buf);
            } else {
                result.push(Built {
                    mesh: mesh(buf),
                    finish: k,
                    local: Transform::from_translation(pos).with_rotation(rot),
                    segment,
                    turret,
                });
            }
        }
        if let Some(buf) = batch.filter(|b| !b.idx.is_empty()) {
            result.push(Built {
                mesh: model_atlas::into_mesh(buf),
                finish: model_atlas::CHANNEL,
                local: Transform::from_translation(pos).with_rotation(rot),
                segment,
                turret,
            });
        }
    };
    // The cutter remains authoritative voxels of the hull for damage and
    // mining, but gets its own picture so it can pivot and spin.
    let (shell, cutter) = if stock && unit.revision.kind == RangeUnitKind::Crawler {
        let (hull, head) = split_crawler_cutter(&unit.body);
        (Some(hull), Some(head))
    } else {
        (None, None)
    };
    let root = shell.as_ref().unwrap_or(&unit.body);
    draw(
        root,
        centre.to_array(),
        Vec3::ZERO,
        Quat::IDENTITY,
        None,
        (0, if !stock && unit.body.turret_y == 0 { usize::MAX } else { unit.body.turret_y as usize }),
        false,
    );
    if stock || unit.body.turret_y != 0 {
        draw(
            root,
            centre.to_array(),
            Vec3::ZERO,
            Quat::IDENTITY,
            None,
            (unit.body.turret_y as usize, usize::MAX),
            true,
        );
    }
    if let Some(head) = &cutter {
        draw(head, centre.to_array(), Vec3::ZERO, Quat::IDENTITY, Some(255), (0, usize::MAX), false);
    }
    for (seg, (segment, frame)) in unit
        .body
        .segments
        .iter()
        .zip(render::model::segment_frames(&unit.body, 0.01))
        .enumerate()
    {
        if unit.seg_gone[seg] {
            continue;
        }
        let clipped;
        let part = if !stock {
            &segment.body
        } else {
            clipped = skins.clipped(pristine, &unit.body, seg);
            &clipped
        };
        draw(
            part,
            render::model::pivot_centre(&segment.attach),
            frame.pos,
            frame.rot,
            Some(seg),
            (0, usize::MAX),
            frame.turret,
        );
    }

    result
}

pub(super) fn update(
    mut commands: Commands,
    scene: Res<Scene>,
    mut art: ResMut<WitnessArt>,
    debris_art: Res<Art>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut cache: Local<PristineTemplateCache>,
    geometry: Option<Res<PolygonModels>>,
    atlas: Option<Res<model_atlas::Atlas>>,
    mut old: Query<(Entity, &Witness, &mut MeshMaterial3d<StandardMaterial>)>,
) {
    let art = &mut *art;
    let polygonal = geometry.is_some_and(|g| g.0);
    let batched = atlas.is_some();
    let material = |art: &WitnessArt, finish: usize, dead: bool| {
        if finish == model_atlas::CHANNEL {
            let atlas = atlas.as_deref().expect("static model materials");
            if dead { atlas.burned.clone() } else { atlas.clean.clone() }
        } else if dead {
            art.burned_materials[finish].clone()
        } else {
            art.materials[finish].clone()
        }
    };
    let switching = cache.polygonal != polygonal
        && art.generation == scene.generation && !art.seen.is_empty();
    if cache.polygonal != polygonal {
        // Keep the previous draw until replacement. Do not rewind the
        // removal cursor: a display toggle must not replay old debris.
        cache.polygonal = polygonal;
        cache.entries = std::array::from_fn(|_| std::array::from_fn(|_| None));
        for id in 0..scene.sim.units.len() {
            if unit_names::supports_models(&scene.sim, id) {
                if let Some(entry) = art.seen.get_mut(id) { *entry = None; }
                if let Some(job) = art.pending.get_mut(id) { *job = None; }
            }
        }
    }
    if art.generation != scene.generation {
        art.pending.clear();
        art.seen.clear();
        art.emitted.clear();
        art.generation = scene.generation;
    }
    art.geometry.update(
        &scene.sim,
        scene.generation,
        Cursor {
            generation: art.generation,
            counts: &art.emitted,
        },
        Sampling {
            stride: std::num::NonZeroUsize::new(97).unwrap(),
            per_unit: 32,
        },
    );
    for (entity, w, mut material) in &mut old {
        if let Some(unit) = art.geometry.units.get(w.0) {
            if unit.revision.dead {
                // Darken immediately while the bounded mesh worker bakes soot.
                if let Some(model) = atlas.as_ref().filter(|a| a.clean == material.0) {
                    material.0 = model.burned.clone();
                } else if let Some(finish) = art.materials.iter().position(|m| *m == material.0) {
                    material.0 = art.burned_materials[finish].clone();
                }
            }
        } else {
            commands.entity(entity).despawn();
        }
    }
    let count = art.geometry.units.len();
    art.seen.resize(count, None);
    art.emitted.resize(count, 0);
    art.pending.resize_with(count, || None);
    // Limit concurrent snapshots and CPU work, regardless of the unit count.
    let mut active = art.pending.iter().filter(|p| p.is_some()).count();
    let mut removed_cells = art.geometry.removed.iter().peekable();
    let mut replaced: Vec<bool> = Vec::new();
    let mut immediate = ImmediateBuilds::new(switching);
    let battle_mode = scene.sim.battle_mode();
    for (id, unit) in art.geometry.units.iter().enumerate() {
        let removed = unit.revision.removed;
        if let Some(at) = art.geometry.impact {
            let hit = Vec3::from(at.map(|v| v as f32));
            while removed_cells.peek().is_some_and(|cell| cell.unit == id) {
                let cell = removed_cells.next().unwrap();
                let p = cell.cell;
                let pos = Vec3::from(cell.position.map(|v| v as f32));
                let seed = f32::from(p[0] ^ p[1] ^ p[2]) / 63.0;
                commands.spawn((
                    Mesh3d(debris_art.cube.clone()),
                    MeshMaterial3d(debris_art.rock.clone()),
                    Transform::from_translation(pos).with_scale(Vec3::new(1.0 + seed, 0.35, 1.5)),
                    Ejecta {
                        velocity: (pos - hit).normalize_or_zero() * (20.0 + seed * 24.0)
                            + Vec3::Y * 24.0,
                        life: 4.0,
                    },
                ));
            }
        }

        art.emitted[id] = removed;
        let kind_idx = unit.revision.kind.index();
        let mut custom = None;
        let pristine_ready = art.seen[id] != Some(unit.revision)
            && scene.sim.units.get(id).is_some_and(|live| {
                if live.kind != unit.revision.kind || live.at != unit.anchor { return false; }
                if let Some(body) = live.authored_template() {
                    let Some(pack) = unit_names::picture(&scene.sim, id) else { return false };
                    custom = Some((body,pack));
                    is_pristine_unit(unit.revision, live, body)
                } else {
                    is_pristine_unit(unit.revision, live, &art.pristine[kind_idx])
                }
            });
        // A pristine cold miss may already be building on a worker. Poll
        // that exact revision below. Cancelling it each frame would both
        // waste the worker and move the work back to the main thread.
        let pending_current = art.pending[id].as_ref().is_some_and(|p| p.revision == unit.revision);
        if pristine_ready && !pending_current {
            if art.pending[id].take().is_some() {
                active -= 1;
            }
            let allied = battle_mode.then(|| scene.sim.allied(id));
            let bucket = tint_bucket(allied, id);
            let parts = if let Some((template,pack)) = custom {
                let key = ModelKey::new(pack, polygonal, batched, bucket);
                let slot = cache.model_parts.entry(key).or_default();
                slot.validate(&meshes);
                let all = (0..template.segments.len()).fold(group_bit(None), |mask, i| {
                    mask | group_bit(Some(i))
                });
                if slot.ready != all {
                    if !immediate.admit(pack.cell_count()) { continue; }
                    let Some(snapshot) = art.geometry.mesh(&scene.sim, scene.generation, id) else {
                        continue;
                    };
                    let parts = build_body(
                        &snapshot, template, &SkinBindings::structural(template), Some(""), StockView::Imported,
                        Some(ModelDraw { pack, polygonal, shared: slot.ready, atlas:batched }),
                    );
                    let extra = slot.publish(parts, all, &mut meshes);
                    debug_assert!(extra.is_empty());
                }
                slot.parts.as_slice()
            } else {
                pristine_template_parts(
                    &mut cache, unit.revision.kind, bucket,
                    &art.pristine[kind_idx], &art.skins[kind_idx], &mut meshes,
                )
            };
            // Only retire a visible unit when this frame installs its replacement.
            if replaced.is_empty() {
                replaced.resize(count, false);
            }
            replaced[id] = true;
            let base = Vec3::from(unit.anchor.map(|v| v as f32));
            for part in parts {
                let mut transform = part.local;
                transform.translation += base;
                commands.spawn((
                    Mesh3d(part.handle.clone()),
                    MeshMaterial3d(material(art,part.finish,false)),
                    transform,
                    Witness(id, part.local, part.segment, part.turret),
                ));
            }
            art.seen[id] = Some(unit.revision);
            continue;
        }
        // A damaged Studio checkpoint cannot use the pristine path. Give
        // a manual switch the same bounded publication path as an intact
        // model. Ordinary damage stays on the asynchronous worker queue.
        let instant = if switching {
            custom.and_then(|(template, pack)| {
                let snapshot = art.geometry.mesh(&scene.sim, scene.generation, id)?;
                if !immediate.admit(pack.cell_count()) { return None; }
                let key = ModelKey::new(pack, polygonal, batched, tint_bucket(snapshot.allied, id));
                let (shared, publish) = cache.model_parts.entry(key).or_default()
                    .prepare(&meshes, key, &snapshot, template);
                let parts = build_body(
                    &snapshot, template, &SkinBindings::structural(template), Some(""), StockView::Imported,
                    Some(ModelDraw { pack, polygonal, shared, atlas:batched }),
                );
                Some((snapshot.revision, publish, parts))
            })
        } else {
            None
        };
        let ready = instant.or_else(|| {
            let pending = art.pending[id].as_mut()?;
            let parts = block_on(poll_once(&mut pending.task))?;
            Some((pending.revision, pending.publish, parts))
        });
        if let Some((built_revision, publish, parts)) = ready {
            let mut shared = Vec::new();
            let parts = if let Some((key, reusable)) = publish {
                let slot = cache.model_parts.entry(key).or_default();
                let rest = slot.publish(parts, reusable, &mut meshes);
                shared.extend(slot.parts.iter().filter(|p| reusable & group_bit(p.segment) != 0).cloned());
                rest
            } else {
                parts
            };
            if art.pending[id].take().is_some() { active -= 1; }
            // A reset invalidates all jobs above. Damage may have advanced
            // while this job ran: show this completed revision, then build
            // the latest one; never restart an in-flight job every tick.
            if replaced.is_empty() {
                replaced.resize(count, false);
            }
            replaced[id] = true;
            let base = Vec3::from(unit.anchor.map(|v| v as f32));
            for part in shared {
                let mut transform = part.local;
                transform.translation += base;
                commands.spawn((
                    Mesh3d(part.handle),
                    MeshMaterial3d(material(art,part.finish,unit.revision.dead)),
                    transform,
                    Witness(id, part.local, part.segment, part.turret),
                ));
            }
            for mut b in parts {
                // Section view needs the original vertices in the main world.
                b.mesh.asset_usage |= RenderAssetUsages::MAIN_WORLD;
                let mut transform = b.local;
                transform.translation += base;
                commands.spawn((
                    Mesh3d(meshes.add(b.mesh)),
                    MeshMaterial3d(material(art,b.finish,unit.revision.dead)),
                    transform,
                    Witness(id, b.local, b.segment, b.turret),
                ));
            }
            art.seen[id] = Some(built_revision);
        }
    }
    if !replaced.is_empty() && !old.is_empty() {
        for (entity, w, _) in &old {
            if replaced.get(w.0).copied().unwrap_or(false) {
                commands.entity(entity).despawn();
            }
        }
    }
    let first = art.next_mesh;
    for offset in 0..count {
        if active >= 2 {
            break;
        }
        let id = (first + offset) % count;
        let revision = art.geometry.units[id].revision;
        if art.seen[id] == Some(revision) || art.pending[id].is_some() {
            continue;
        }
        let Some(snapshot) = art.geometry.mesh(&scene.sim, scene.generation, id) else {
            continue;
        };
        art.next_mesh = (id + 1) % count;
        let kind = snapshot.revision.kind.index();
        let raster = scene.sim.layout.as_ref()
            .and_then(|layout| layout.unit_body(id))
            .filter(|body| body.voxels.is_some())
            .map(|body| body.micro.clone());
        let authored = scene.sim.units.get(id).and_then(|u| u.authored_template()).cloned();
        let pristine = art.pristine.clone();
        let skins = art.skins.clone();
        let mut publish = None;
        let model = unit_names::picture(&scene.sim, id).zip(authored.as_ref()).map(|(pack,template)| {
            let key = ModelKey::new(pack, polygonal, batched, tint_bucket(snapshot.allied, id));
            let (shared, groups) = cache.model_parts.entry(key).or_default()
                .prepare(&meshes, key, &snapshot, template);
            publish = groups;
            ModelDraw { pack, polygonal, shared, atlas:batched }
        });
        art.pending[id] = Some(Pending {
            revision,
            publish,
            task: AsyncComputeTaskPool::get().spawn(async move {
                if let Some(authored) = authored {
                    build_body(
                        &snapshot,
                        &authored,
                        &SkinBindings::structural(&authored),
                        raster.as_deref(),
                        StockView::Imported,
                        model,
                    )
                } else {
                    let view = if polygonal { StockView::Equipped } else { StockView::Cells };
                    build_body(&snapshot, &pristine[kind], &skins[kind], None, view, None)
                }
            }),
        });
        active += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sim_core::blast::RangeUnit;

    #[cfg(test)]
    fn single(kind: RangeUnitKind) -> BlastRange {
        let mut sim = BlastRange::new(scaled_config(true, false, 1000));
        sim.units = vec![RangeUnit::of_kind(kind, [300, 16, 300])];
        sim
    }
    #[cfg(test)]
    fn snapshot(sim: &BlastRange, id: usize) -> Snapshot {
        let mut view = View::default();
        view.update(
            sim,
            1,
            Cursor {
                generation: 1,
                counts: &[],
            },
            Sampling {
                stride: std::num::NonZeroUsize::new(97).unwrap(),
                per_unit: 32,
            },
        );
        view.mesh(sim, 1, id).unwrap()
    }
    #[test]
    fn crawler_cutter_is_a_separate_damage_aware_picture() {
        let sim = single(RangeUnitKind::Crawler);
        let pristine = sim.units[0].body.clone();
        let skins = SkinBindings::new(&pristine);
        let mut snap = snapshot(&sim, 0);
        let clean = build(&snap, &pristine, &skins);
        assert!(clean.iter().any(|part| part.segment == Some(255)));
        assert!(clean.iter().any(|part| part.segment.is_none()));
        assert!(snap.body.remove(170, 30, 40));
        snap.revision.damage += 1;
        let damaged = build(&snap, &pristine, &skins);
        assert!(damaged.iter().any(|part| part.segment == Some(255)));
        let before: Vec<_> = clean.iter().filter(|part| part.segment == Some(255)).map(|p| p.mesh.attribute(Mesh::ATTRIBUTE_POSITION)).collect();
        let after: Vec<_> = damaged.iter().filter(|part| part.segment == Some(255)).map(|p| p.mesh.attribute(Mesh::ATTRIBUTE_POSITION)).collect();
        assert_ne!(before, after);
    }
    #[test]
    fn destruction_chars_every_root_and_segment_without_erasing_geometry() {
        for kind in [
            RangeUnitKind::Tank,
            RangeUnitKind::Strider,
            RangeUnitKind::Spider,
            RangeUnitKind::Crawler,
            RangeUnitKind::Artillery,
            RangeUnitKind::TurretT1,
            RangeUnitKind::TurretT2,
            RangeUnitKind::Base,
            RangeUnitKind::ArtilleryT2,
            RangeUnitKind::ArtilleryTurretT2,
            RangeUnitKind::ArtilleryTurretT3,
            RangeUnitKind::NuclearSilo,
        ] {
            let sim = single(kind);
            let pristine = sim.units[0].body.clone();
            let skins = SkinBindings::new(&pristine);
            let clean = snapshot(&sim, 0);
            let mut dead = clean.clone();
            dead.revision.dead = true; // No dent revision: alive state itself invalidates the finish.
            let clean = build(&clean, &pristine, &skins);
            let dead = build(&dead, &pristine, &skins);
            assert_eq!(clean.len(), dead.len());
            assert!(dead.iter().any(|p| p.segment.is_none()));
            if !pristine.segments.is_empty() {
                assert!(dead.iter().any(|p| p.segment.is_some()));
            }
            for (a, b) in clean.iter().zip(&dead) {
                assert_eq!(
                    a.mesh.attribute(Mesh::ATTRIBUTE_POSITION),
                    b.mesh.attribute(Mesh::ATTRIBUTE_POSITION)
                );
                assert_eq!(
                    a.mesh.attribute(Mesh::ATTRIBUTE_UV_0),
                    b.mesh.attribute(Mesh::ATTRIBUTE_UV_0)
                );
                let bevy::mesh::VertexAttributeValues::Float32x4(colours) =
                    b.mesh.attribute(Mesh::ATTRIBUTE_COLOR).unwrap()
                else {
                    panic!("colours");
                };
                assert!(colours
                    .iter()
                    .all(|c| c[0] <= 0.14 && c[1] <= c[0] && c[2] <= c[1] && c[3] == 1.0));
                assert_ne!(
                    a.mesh.attribute(Mesh::ATTRIBUTE_COLOR),
                    b.mesh.attribute(Mesh::ATTRIBUTE_COLOR)
                );
            }
        }
    }
    #[test]
    fn dead_moving_parts_retain_local_holes_and_dents_without_repainting_neighbours() {
        for kind in [RangeUnitKind::Tank, RangeUnitKind::Strider] {
            let sim = single(kind);
            let pristine = &sim.units[0].body;
            let skins = SkinBindings::new(pristine);
            let mut snap = snapshot(&sim, 0);
            let seg = pristine.legs.first().map_or(0, |leg| leg.thigh as usize);
            let part = &mut snap.body.segments[seg].body;
            let cell = [2, 0, 0];
            assert!(part.remove(3, 0, 0));
            let cost = sim_core::blast::unit_work(part, cell.map(usize::from), &snap.config);
            snap.revision.damage += 1;
            snap.revision.dead = true;
            let hole = build(&snap, pristine, &skins);
            snap.segment_dents.insert((seg as u8, cell), cost / 2);
            snap.revision.damage += 1;
            let dead = build(&snap, pristine, &skins);
            snap.revision.dead = false;
            let live = build(&snap, pristine, &skins);
            assert_eq!(dead.len(), live.len());
            assert_eq!(dead.len(), hole.len());
            let mut changed = (false, false);
            for ((before, after), alive) in hole.iter().zip(&dead).zip(&live) {
                let position = Mesh::ATTRIBUTE_POSITION;
                let color = Mesh::ATTRIBUTE_COLOR;
                assert_eq!(after.mesh.attribute(position), alive.mesh.attribute(position));
                let moved = before.mesh.attribute(position) != after.mesh.attribute(position);
                let marked = before.mesh.attribute(color) != after.mesh.attribute(color);
                if after.segment == Some(seg) {
                    changed.0 |= moved;
                    changed.1 |= marked;
                } else {
                    assert!(!moved && !marked, "{kind:?} changed a different part");
                }
            }
            assert_eq!(changed, (true, true), "{kind:?}");
            snap.seg_gone[seg] = true;
            assert!(build(&snap, pristine, &skins).iter().all(|p| p.segment != Some(seg)));
        }
    }

    #[test]
    fn stock_segment_plates_never_read_an_unrelated_root_dent_at_the_same_index() {
        let sim = single(RangeUnitKind::Tank);
        let pristine = &sim.units[0].body;
        // Suppress explicit backing links so the same coordinate in a
        // different frame is deliberately unrelated to this plate.
        let skins = SkinBindings::structural(pristine);
        let mut snap = snapshot(&sim, 0);
        snap.revision.damage += 1;
        let draw = |snapshot: &Snapshot| {
            build_body(snapshot, pristine, &skins, None, StockView::Equipped, None)
                .into_iter().filter(|part| matches!(part.segment, Some(0..=254)))
                .collect::<Vec<_>>()
        };
        let intact = draw(&snap);
        assert!(!intact.is_empty());
        for part in &pristine.segments {
            let v = &part.body.vol;
            for x in 0..v.nx.min(pristine.vol.nx) {
                for y in 0..v.ny.min(pristine.vol.ny) {
                    for z in 0..v.nz.min(pristine.vol.nz) {
                        if v.get(x.into(),y.into(),z.into()) {
                            snap.dents.insert([x,y,z], 9000);
                        }
                    }
                }
            }
        }
        let marked = draw(&snap);
        assert_eq!(intact.len(), marked.len());
        for (a,b) in intact.iter().zip(&marked) {
            for attr in [Mesh::ATTRIBUTE_POSITION, Mesh::ATTRIBUTE_COLOR] {
                assert!(a.mesh.attribute(attr) == b.mesh.attribute(attr),
                    "unrelated body damage moved or repainted group {:?}", a.segment);
            }
        }
    }

    #[test]
    fn raster_segment_uses_its_own_dents_and_lost_neighbours() {
        use voxel::unit::{Attach, Part, UnitBody};
        let mut pristine = UnitBody::new(8, 8, 8, 1);
        let mut panel = UnitBody::new(3, 2, 2, 1);
        for x in 0..2 {
            pristine.set(x, 0, 0, Part::Armour);
            panel.set(x, 0, 0, Part::Armour);
        }
        panel.set_cut(0, 0, 0, 1);
        pristine.push_segment(Attach::flat((4, 4, 4), (0, 0, 0)), panel);
        let skins = SkinBindings::structural(&pristine);
        let mut snap = snapshot(&single(RangeUnitKind::Tank), 0);
        snap.body = pristine.clone();
        snap.seg_gone = vec![false];
        snap.revision.damage = 1;
        let colours = |s: &Snapshot| {
            build_body(s, &pristine, &skins, Some(""), StockView::Imported, None)
                .into_iter()
                .filter(|b| b.segment == Some(0))
                .flat_map(|b| {
                    let Some(bevy::mesh::VertexAttributeValues::Float32x4(v)) =
                        b.mesh.attribute(Mesh::ATTRIBUTE_COLOR) else { panic!("missing colours") };
                    v.clone()
                })
                .collect::<Vec<_>>()
        };
        let clean = colours(&snap);
        assert!(!clean.is_empty());
        snap.dents.insert([0, 0, 0], 100);
        assert!(snap.body.remove(1, 0, 0));
        assert_eq!(colours(&snap), clean);
        snap.segment_dents.insert((0, [0, 0, 0]), 100);
        assert_ne!(colours(&snap), clean);
    }

    #[test]
    fn damaged_tank_plate_changes_its_own_visible_mesh() {
        let pristine = voxel::unit::tank();
        let skins = SkinBindings::new(&pristine);
        let sim = single(RangeUnitKind::Tank);
        let clean = snapshot(&sim, 0);
        let mut marked = clean.clone();
        let cell = [0, 0, 0];
        assert!(marked.body.segments[0].body.vol.get(0, 0, 0));
        let cost =
            sim_core::blast::unit_work(&marked.body.segments[0].body, [0, 0, 0], &marked.config);
        marked.segment_dents.insert((0, cell), cost / 2);
        marked.revision.damage = 1;
        let clean = build(&clean, &pristine, &skins);
        let marked = build(&marked, &pristine, &skins);
        let colors = |meshes: &Vec<Built>| {
            meshes
                .iter()
                .filter(|mesh| mesh.segment == Some(0))
                .map(|mesh| mesh.mesh.attribute(Mesh::ATTRIBUTE_COLOR).unwrap().clone())
                .collect::<Vec<_>>()
        };
        assert_ne!(colors(&clean), colors(&marked));
    }
    #[test]
    fn isolated_surviving_voxel_of_a_damaged_tank_keeps_wide_flat_faces() {
        let sim = single(RangeUnitKind::Tank);
        let pristine = sim.units[0].body.clone();
        let skins = SkinBindings::new(&pristine);
        let mut damaged = snapshot(&sim, 0);
        let (nx, ny, nz) = (
            usize::from(pristine.vol.nx),
            usize::from(pristine.turret_y),
            usize::from(pristine.vol.nz),
        );
        let cell = (0..nx)
            .flat_map(|x| (0..ny).flat_map(move |y| (0..nz).map(move |z| [x, y, z])))
            .find(|p| pristine.vol.get(p[0], p[1], p[2]))
            .expect("occupied hull cell");
        damaged.body.vol.cols.fill(0);
        damaged.body.vol.set(cell[0], cell[1], cell[2], true);
        damaged.revision.damage = 1;
        let built = build(&damaged, &pristine, &skins);
        let piece = built
            .iter()
            .find(|b| b.segment.is_none() && !b.turret)
            .expect("isolated hull voxel");
        let bevy::mesh::VertexAttributeValues::Float32x3(positions) =
            piece.mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap()
        else {
            panic!("positions")
        };
        let bevy::mesh::VertexAttributeValues::Float32x3(normals) =
            piece.mesh.attribute(Mesh::ATTRIBUTE_NORMAL).unwrap()
        else {
            panic!("normals")
        };
        let face: Vec<_> = positions
            .iter()
            .zip(normals)
            .filter(|(_, n)| n[0] > 0.99)
            .map(|(p, _)| p)
            .collect();
        let extent = |a: usize| {
            face.iter().map(|p| p[a]).fold(f32::NEG_INFINITY, f32::max)
                - face.iter().map(|p| p[a]).fold(f32::INFINITY, f32::min)
        };
        assert!(
            face.len() >= 3 && extent(1) > 0.7 && extent(2) > 0.7,
            "damage bevel collapsed a cube into a diamond"
        );
    }
    #[cfg(test)]
    #[test]
    fn engine_owned_mesh_matches_direct_inputs_for_every_unit_kind() {
        for kind in [
            RangeUnitKind::Tank,
            RangeUnitKind::Strider,
            RangeUnitKind::Spider,
            RangeUnitKind::Artillery,
            RangeUnitKind::TurretT1,
            RangeUnitKind::TurretT2,
            RangeUnitKind::Base,
            RangeUnitKind::ArtilleryT2,
            RangeUnitKind::ArtilleryTurretT2,
            RangeUnitKind::ArtilleryTurretT3,
            RangeUnitKind::NuclearSilo,
        ] {
            let mut sim = single(kind);
            let pristine = sim.units[0].body.clone();
            let skins = SkinBindings::new(&pristine);
            let unit = &mut sim.units[0];
            unit.body.vol.cols[0] = 0;
            unit.dents.insert([1, 1, 1], 100);
            unit.revision = 1;
            let expected = Snapshot {
                generation: 1,
                tick: sim.tick,
                id: 0,
                revision: Revision {
                    removed: unit.removed.len(),
                    damage: unit.revision,
                    kind: unit.kind,
                    dead: !unit.status.alive,
                    resistance: sim.config.unit_ablation_resistance,
                    role_resistance_milli: sim.config.unit_role_resistance_milli,
                },
                body: unit.body.clone(),
                dents: unit.dents.clone(),
                segment_dents: unit.segment_dents().clone(),
                seg_gone: unit.seg_gone.clone(),
                allied: None,
                config: sim.config,
            };
            let actual = snapshot(&sim, 0);
            let expected = build(&expected, &pristine, &skins);
            let actual = build(&actual, &pristine, &skins);
            assert_eq!(actual.len(), expected.len());
            for (actual, expected) in actual.iter().zip(&expected) {
                assert_eq!(actual.finish, expected.finish);
                assert_eq!(actual.local, expected.local);
                assert_eq!(actual.segment, expected.segment);
                assert_eq!(actual.turret, expected.turret);
                assert_eq!(actual.mesh.indices(), expected.mesh.indices());
                for attribute in [
                    Mesh::ATTRIBUTE_POSITION,
                    Mesh::ATTRIBUTE_NORMAL,
                    Mesh::ATTRIBUTE_COLOR,
                    Mesh::ATTRIBUTE_UV_0,
                    Mesh::ATTRIBUTE_TANGENT,
                ] {
                    assert_eq!(
                        actual.mesh.attribute(attribute),
                        expected.mesh.attribute(attribute)
                    );
                }
            }
        }
    }
    #[cfg(test)]
    #[test]
    fn work_cost_change_refreshes_visible_dents_without_new_damage() {
        let mut sim = single(RangeUnitKind::Tank);
        let pristine = sim.units[0].body.clone();
        let skins = SkinBindings::new(&pristine);
        let mut cell = None;
        'found: for z in 0..pristine.vol.nz as usize {
            for y in 0..pristine.vol.ny as usize {
                for x in 0..pristine.vol.nx as usize {
                    if pristine.vol.get(x, y, z) {
                        cell = Some([x, y, z]);
                        break 'found;
                    }
                }
            }
        }
        let cell = cell.unwrap();
        let cost = sim_core::blast::unit_work(&pristine, cell, &sim.config);
        sim.units[0].dents.insert(cell.map(|v| v as u8), cost / 2);
        sim.units[0].revision = 1;
        let before = snapshot(&sim, 0);
        let mut config = sim.config;
        config.unit_role_resistance_milli = config.unit_role_resistance_milli.map(|v| v * 2);
        sim.reconfigure(config);
        let after = snapshot(&sim, 0);
        assert_eq!(before.revision.damage, after.revision.damage);
        assert_ne!(before.revision, after.revision);
        let colors = |unit: &Snapshot| {
            build(unit, &pristine, &skins)
                .iter()
                .map(|part| part.mesh.attribute(Mesh::ATTRIBUTE_COLOR).unwrap().clone())
                .collect::<Vec<_>>()
        };
        assert_ne!(colors(&before), colors(&after));
    }
    #[test]
    fn worker_owns_a_snapshot_while_the_authoritative_body_keeps_changing() {
        let layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        let mut sim =
            range_sim(scaled_config(true, false, 1000), Some(&layout), false, None).unwrap();
        for _ in 0..250 {
            sim.step();
        }
        assert!(!sim.units[0].removed.is_empty());
        let pristine = Arc::new(voxel::unit::tank());
        let skins = Arc::new(SkinBindings::new(&pristine));
        let captured = snapshot(&sim, 0);
        let reference = build(&captured, &pristine, &skins);
        assert!(!reference.is_empty());
        let unit = &mut sim.units[0];
        unit.body.vol.cols.fill(0);
        unit.seg_gone.fill(true);
        unit.dents.clear();
        let pool = bevy::tasks::TaskPoolBuilder::new().num_threads(1).build();
        let work = pool.spawn(async move { build(&captured, &pristine, &skins) });
        let result = block_on(work);
        assert_eq!(result.len(), reference.len());
        for (actual, expected) in result.iter().zip(&reference) {
            assert_eq!(actual.finish, expected.finish);
            assert_eq!(actual.local, expected.local);
            assert_eq!(actual.segment, expected.segment);
            for attribute in [
                Mesh::ATTRIBUTE_POSITION,
                Mesh::ATTRIBUTE_NORMAL,
                Mesh::ATTRIBUTE_COLOR,
                Mesh::ATTRIBUTE_UV_0,
                Mesh::ATTRIBUTE_TANGENT,
            ] {
                assert_eq!(
                    actual.mesh.attribute(attribute),
                    expected.mesh.attribute(attribute)
                );
            }
        }
    }

    fn witness_test_scene(sim: BlastRange) -> Scene {
        Scene {
            sim,
            generation: 1,
            energy: false,
            anni: false,
            paused: true,
            frame: 0,
            finish: 330,
            out: None,
            all_frames: false,
            wait: 0,
            captured: 0,
            acc: 0.0,
            present_alpha: None,
            repeat: false,
            view: 1,
            camera_sweep: false,
            patrol: 1,
            previous_shell: None,
            fps: 60.0,
            step_us: 0,
            flame: 0,
            realtime: true,
            live_elapsed: 0.0,
            last_capture: 0,
            layout_file: None,
            power: 1000,
            uncovered: false,
            unit_override: None,
            skip_delta: true,
            notice: String::new(),
        }
    }

    fn witness_test_app(sim: BlastRange) -> App {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>();
        let materials: [Handle<StandardMaterial>; look::FINISHES] = std::array::from_fn(|_| {
            app.world_mut()
                .resource_mut::<Assets<StandardMaterial>>()
                .add(StandardMaterial::default())
        });
        let burned_materials: [Handle<StandardMaterial>; look::FINISHES] =
            std::array::from_fn(|_| {
                app.world_mut()
                    .resource_mut::<Assets<StandardMaterial>>()
                    .add(StandardMaterial::default())
            });
        let cube = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Cuboid::new(1.0, 1.0, 1.0));
        let rock = app
            .world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial::default());
        let ember = app
            .world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial::default());
        let coil = app
            .world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial::default());
        let tank = voxel::unit::tank();
        let strider = voxel::unit::strider();
        let dummy = voxel::unit::UnitBody::new_scaled(1, 1, 1, 1, 100);
        let pristine: [voxel::unit::UnitBody; RangeUnitKind::COUNT] =
            std::array::from_fn(|idx| match idx {
                i if i == RangeUnitKind::Tank.index() => tank.clone(),
                i if i == RangeUnitKind::Strider.index() => strider.clone(),
                _ => dummy.clone(),
            });
        let skins: [SkinBindings; RangeUnitKind::COUNT] = std::array::from_fn(|idx| match idx {
            i if i == RangeUnitKind::Tank.index() => SkinBindings::new(&tank),
            i if i == RangeUnitKind::Strider.index() => SkinBindings::new(&strider),
            _ => SkinBindings::structural(&dummy),
        });
        let generation = 1;
        app.insert_resource(witness_test_scene(sim))
            .insert_resource(Art {
                cube,
                rock,
                ember,
                coil,
            })
            .insert_resource(WitnessArt {
                materials,
                burned_materials,
                pristine: Arc::new(pristine),
                skins: Arc::new(skins),
                seen: Vec::new(),
                pending: Vec::new(),
                emitted: Vec::new(),
                geometry: default(),
                next_mesh: 0,
                generation,
            })
            .add_systems(Update, update);
        app
    }

    fn unit_mesh_ids(world: &mut World, unit_id: usize) -> Vec<(Option<usize>, bool, AssetId<Mesh>)> {
        let mut query = world.query::<(&Witness, &Mesh3d)>();
        let mut parts: Vec<_> = query
            .iter(world)
            .filter(|(w, _)| w.0 == unit_id)
            .map(|(w, m)| (w.2, w.3, m.0.id()))
            .collect();
        parts.sort_by_key(|(seg, turret, id)| (*seg, *turret, *id));
        parts
    }

    #[test]
    fn cold_pristine_miss_does_not_cancel_its_pending_model_every_frame() {
        let sim = single(RangeUnitKind::Meridian);
        let revision = snapshot(&sim, 0).revision;
        let mut app = witness_test_app(sim);
        // Keep the worker outstanding while this cold miss is first in line
        // for the main thread. The worker must not be discarded and rebuilt.
        app.world_mut().resource_mut::<WitnessArt>().pending.push(Some(Pending {
            revision,
            publish: None,
            task: AsyncComputeTaskPool::get().spawn(std::future::pending()),
        }));
        for _ in 0..3 {
            app.update();
            let art = app.world().resource::<WitnessArt>();
            assert!(art.pending[0].is_some() && art.seen[0].is_none());
        }
        // Switching mode invalidates the outstanding work and installs the
        // requested geometry immediately without waiting for the old view.
        app.insert_resource(PolygonModels(true));
        app.update();
        assert!(!unit_mesh_ids(app.world_mut(), 0).is_empty());
        assert!(app.world().resource::<WitnessArt>().pending[0].is_none());
    }

    #[test]
    fn immediate_builds_allow_one_cold_model_or_a_bounded_view_switch() {
        let mut budget = ImmediateBuilds::new(false);
        assert!(budget.admit(5871));
        assert!(!budget.admit(5871));
        let mut budget = ImmediateBuilds::new(true);
        assert!(budget.admit(5871) && budget.admit(10432) && budget.admit(6896));
        // A mixed convoy has another copy of the first pack in a different tint.
        assert!(budget.admit(10432));
        let mut budget = ImmediateBuilds::new(true);
        for _ in 0..15 { assert!(budget.admit(1)); }
        assert!(!budget.admit(1));
        let mut budget = ImmediateBuilds::new(true);
        assert!(budget.admit(50022));
        assert!(!budget.admit(50022));
        let mut budget = ImmediateBuilds::new(true);
        assert!(budget.admit(70000));
        assert!(!budget.admit(1));
    }

    #[test]
    fn model_wheel_only_rebuilds_hit_group_and_repair_rejoins_fleet() {
        let map = RangeLayout::from_ron(include_str!(
            "../../../../../data/asset-studio/meridian/fleet.ron"
        )).unwrap();
        let sim = BlastRange::with_layout(scaled_config(true,false,1000),map).unwrap();
        let mut app = witness_test_app(sim);
        let clean = app.world_mut().resource_mut::<Assets<StandardMaterial>>().add(StandardMaterial::default());
        let burned = app.world_mut().resource_mut::<Assets<StandardMaterial>>().add(StandardMaterial::default());
        app.insert_resource(model_atlas::Atlas { clean, burned });
        app.insert_resource(model_grid::Grid(true))
            .add_systems(Update, model_grid::sync.after(update));
        let mut counts = Vec::new();
        for enabled in [false,true] {
            app.insert_resource(PolygonModels(enabled));
            app.update();
            let template = unit_mesh_ids(app.world_mut(),0);
            assert!(!template.is_empty());
            for id in 1..8 {
                assert_eq!(unit_mesh_ids(app.world_mut(),id),template);
            }
            let assets = app.world().resource::<Assets<Mesh>>();
            let triangles: usize = template.iter().map(|(_,_,id)|
                assets.get(*id).unwrap().indices().unwrap().len()/3).sum();
            let vertices: usize = template.iter().map(|(_,_,id)|
                assets.get(*id).unwrap().count_vertices()).sum();
            println!("MODEL enabled={enabled} instances=8 handles={} vertices={vertices} triangles={triangles}",template.len());
            if enabled { assert_eq!(template.len(),5); }
            counts.push(triangles);
            let world = app.world_mut();
            let mut query = world.query_filtered::<&Mesh3d, With<model_grid::Outline>>();
            let wires = query.iter(world).map(|p| p.0.id()).collect::<Vec<_>>();
            assert_eq!(wires.len(), 8 * 5);
            assert_eq!(wires.into_iter().collect::<std::collections::BTreeSet<_>>().len(), 5);
        }
        assert_eq!(counts[1],17_464);
        let template = unit_mesh_ids(app.world_mut(),0);
        let settle = |app: &mut App| {
            for _ in 0..200 {
                app.update();
                let art = app.world().resource::<WitnessArt>();
                if art.seen[0] == Some(art.geometry.units[0].revision) && art.pending[0].is_none() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            panic!("wheel meshing did not settle");
        };
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            let u = &mut scene.sim.units[0];
            assert!(u.body.segments[1].body.remove(7,12,1));
            u.seg_removed.push((1,[7,12,1]));
            u.revision+=1;
        }
        settle(&mut app);
        let changed = unit_mesh_ids(app.world_mut(),0);
        let unchanged = |&(seg,_,_): &&(Option<usize>,bool,AssetId<Mesh>)| *seg != Some(1);
        assert!(template.iter().filter(unchanged).eq(changed.iter().filter(unchanged)));
        let replaced: Vec<_> = changed.iter().filter(|v| v.0==Some(1)).collect();
        assert!(!replaced.is_empty() && replaced.iter().all(|p| !template.contains(p)));
        assert_eq!(unit_mesh_ids(app.world_mut(),1),template);
        // F3 updates the damaged wheel and all clean siblings in the same
        // frame. Sharing must neither fill the hole nor leak it to unit 1.
        let mut before = changed;
        for enabled in [false, true] {
            app.insert_resource(PolygonModels(enabled));
            app.update();
            let art = app.world().resource::<WitnessArt>();
            assert!(art.pending.iter().all(Option::is_none));
            assert_eq!(art.seen[0], Some(art.geometry.units[0].revision));
            let switched = unit_mesh_ids(app.world_mut(), 0);
            let clean = unit_mesh_ids(app.world_mut(), 1);
            assert!(!switched.is_empty() && switched.iter().all(|v| !before.contains(v)));
            assert!(switched.iter().filter(unchanged).eq(clean.iter().filter(unchanged)));
            assert!(switched.iter().any(|v| v.0 == Some(1) && !clean.contains(v)));
            before = switched;
        }
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            let u = &mut scene.sim.units[0];
            u.body = u.authored_template().unwrap().as_ref().clone();
            u.seg_removed.clear();
            u.revision+=1;
        }
        settle(&mut app);
        assert_eq!(unit_mesh_ids(app.world_mut(),0),template);
    }

    #[test]
    fn model_rebuilding_one_wheel_matches_a_full_damaged_mesh() {
        let map = RangeLayout::from_ron(include_str!(
            "../../../../../data/asset-studio/meridian/scene.ron"
        )).unwrap();
        let sim = BlastRange::with_layout(scaled_config(true, false, 1000), map).unwrap();
        let pristine = sim.units[0].authored_template().unwrap();
        let pack = polygon::bound(pristine).unwrap();
        let bindings = SkinBindings::structural(pristine);
        let clean = snapshot(&sim, 0);
        let mut damaged = snapshot(&sim, 0);
        let cell = [7, 12, 1];
        assert!(damaged.body.segments[1].body.remove(7, 12, 1));
        damaged.segment_dents.insert((1, [7, 12, 2]), 90);
        damaged.revision.damage += 1;
        let shared = reusable_groups(&damaged, pristine);
        assert_eq!(shared, 0b11011, "changed wheel at {cell:?}");
        for (polygonal, atlas) in [(false, false), (true, false), (true, true)] {
            let make = |snap, shared| {
                let plan = ModelDraw { pack, polygonal, shared, atlas };
                build_body(snap, pristine, &bindings, Some(""), StockView::Imported, Some(plan))
            };
            let reference = make(&damaged, 0);
            let partial = make(&damaged, shared);
            let wheel: Vec<_> = reference.iter().filter(|p| p.segment == Some(1)).collect();
            assert!(!wheel.is_empty());
            assert_eq!(partial.len(), wheel.len());
            for (p, q) in partial.iter().zip(wheel) {
                assert_eq!((p.segment, p.finish, p.local), (q.segment, q.finish, q.local));
                assert!(p.mesh.indices().unwrap().iter().eq(q.mesh.indices().unwrap().iter()));
                for attr in [Mesh::ATTRIBUTE_POSITION, Mesh::ATTRIBUTE_COLOR, Mesh::ATTRIBUTE_NORMAL,
                    Mesh::ATTRIBUTE_TANGENT, Mesh::ATTRIBUTE_UV_0] {
                    assert_eq!(p.mesh.attribute(attr), q.mesh.attribute(attr));
                }
            }
            // Optional CPU measurement without scheduling, frame limiter or GPU.
            if std::env::var_os("RTS_VOX_MODEL_BENCH").is_some() {
                for (case, input, mask) in [
                    ("clean", &clean, 0), ("full", &damaged, 0), ("wheel", &damaged, shared),
                ] {
                    let mut times = Vec::new();
                    let mut vertices = 0;
                    for j in 0..110 {
                        let start = std::time::Instant::now();
                        let parts = std::hint::black_box(make(input, mask));
                        let us = start.elapsed().as_micros();
                        vertices = parts.iter().map(|p| p.mesh.count_vertices()).sum::<usize>();
                        if j >= 10 { times.push(us); }
                    }
                    times.sort_unstable();
                    println!("MESH bench={case} polygon={polygonal} atlas={atlas} verts={vertices} median_us={} p95_us={}", times[49], times[94]);
                }
            }
        }
    }

    #[test]
    fn damaged_first_load_shares_only_the_intact_parts_in_both_views() {
        assert_eq!(group_bit(Some(11)), 1 << 12);
        assert_eq!(group_bit(Some(15)), 0);
        assert_eq!(group_bit(Some(usize::MAX)), 0);
        let map = RangeLayout::from_ron(include_str!(
            "../../../../../data/asset-studio/meridian/fleet.ron"
        )).unwrap();
        let mut sim = BlastRange::with_layout(scaled_config(true, false, 1000), map).unwrap();
        for u in &mut sim.units {
            assert!(u.body.segments[1].body.remove(7, 12, 1));
            u.seg_removed.push((1, [7, 12, 1]));
            u.revision += 1;
        }
        let mut app = witness_test_app(sim);
        let clean = app.world_mut().resource_mut::<Assets<StandardMaterial>>().add(StandardMaterial::default());
        let burned = app.world_mut().resource_mut::<Assets<StandardMaterial>>().add(StandardMaterial::default());
        app.insert_resource(model_atlas::Atlas { clean, burned });
        for enabled in [false, true, false] {
            app.insert_resource(PolygonModels(enabled));
            let mut settled = false;
            for _ in 0..500 {
                app.update();
                let art = app.world().resource::<WitnessArt>();
                if art.geometry.units.len() == 8 && (0..8).all(|i| {
                    art.pending[i].is_none() && art.seen[i] == Some(art.geometry.units[i].revision)
                }) {
                    settled = true;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            assert!(settled, "damaged fleet did not settle");
            let first = unit_mesh_ids(app.world_mut(), 0);
            assert!(first.iter().any(|p| p.0.is_none()));
            assert!(first.iter().any(|p| p.0 == Some(1)));
            assert!(first.iter().all(|p| !p.1), "rigid root must not track aim");
            if enabled { assert_eq!(first.len(), 5); }
            for id in 1..8 {
                let other = unit_mesh_ids(app.world_mut(), id);
                assert_eq!(first.len(), other.len());
                for part in &other {
                    assert_eq!(first.contains(part), part.0 != Some(1));
                }
            }
        }
    }

    #[test]
    fn geometry_button_round_trips_real_template_without_replaying_damage() {
        let scene = RangeLayout::from_ron(include_str!(
            "../../../../../data/asset-studio/meridian/scene.ron"
        )).unwrap();
        let sim = BlastRange::with_layout(scaled_config(true, false, 1000), scene).unwrap();
        assert!(polygon::bound(sim.units[0].authored_template().unwrap()).is_some());
        let mut app = witness_test_app(sim);
        let capture = |app: &mut App, enabled| {
            app.insert_resource(PolygonModels(enabled));
            app.update();
            let world = app.world_mut();
            let mut query = world.query::<(&Witness, &Mesh3d)>();
            let assets = world.resource::<Assets<Mesh>>();
            let mut positions = Vec::new();
            for (_, handle) in query.iter(world) {
                let mesh = assets.get(handle.0.id()).unwrap();
                let Some(bevy::mesh::VertexAttributeValues::Float32x3(points)) =
                    mesh.attribute(Mesh::ATTRIBUTE_POSITION) else { panic!("missing positions") };
                positions.extend(points.iter().map(|p| p.map(f32::to_bits)));
            }
            positions.sort_unstable();
            assert!(world.resource::<WitnessArt>().pending.iter().all(Option::is_none));
            assert_eq!(world.query::<&Ejecta>().iter(world).count(), 0);
            positions
        };
        let original = capture(&mut app, false);
        assert!(!original.is_empty());
        let polygonal = capture(&mut app, true);
        assert!(!polygonal.is_empty());
        assert_ne!(original, polygonal);
        assert_eq!(original, capture(&mut app, false));
    }

    #[test]
    fn pristine_template_helper_matches_direct_build_across_all_tint_buckets() {
        let mut meshes = Assets::<Mesh>::default();
        let mut cache = PristineTemplateCache::default();
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        let pristine = voxel::unit::tank();
        let skins = SkinBindings::new(&pristine);
        for (allied, id, expected_bucket) in [
            (Some(true), 0, 0u8),
            (Some(false), 1, 1u8),
            (None, 0, 2u8),
            (None, 1, 3u8),
        ] {
            assert_eq!(tint_bucket(allied, id), expected_bucket);
            assert_eq!(body_tint(allied, id), tint_of_bucket(expected_bucket));
            let mut sim = BlastRange::new(scaled_config(true, false, 1000));
            layout.battle = allied.is_some();
            layout.units = vec![
                modding::range::RangeUnitDef {
                    weapon: None,
                    kind: RangeUnitKind::Tank,
                    at: [200, 16, 200],
                    allied: allied.unwrap_or(false),
                },
                modding::range::RangeUnitDef {
                    weapon: None,
                    kind: RangeUnitKind::Tank,
                    at: [260, 16, 200],
                    allied: allied.unwrap_or(false),
                },
            ];
            sim.layout = Some(layout.clone());
            sim.units = vec![
                RangeUnit::of_kind(RangeUnitKind::Tank, [200, 16, 200]),
                RangeUnit::of_kind(RangeUnitKind::Tank, [260, 16, 200]),
            ];
            let snap = snapshot(&sim, id);
            let direct = build(&snap, &pristine, &skins);
            let first_ids: Vec<_> = pristine_template_parts(
                &mut cache,
                RangeUnitKind::Tank,
                expected_bucket,
                &pristine,
                &skins,
                &mut meshes,
            )
            .iter()
            .map(|p| (p.handle.id(), p.finish, p.local, p.segment, p.turret))
            .collect();
            let second_ids: Vec<_> = pristine_template_parts(
                &mut cache,
                RangeUnitKind::Tank,
                expected_bucket,
                &pristine,
                &skins,
                &mut meshes,
            )
            .iter()
            .map(|p| (p.handle.id(), p.finish, p.local, p.segment, p.turret))
            .collect();
            assert_eq!(first_ids, second_ids, "template built more than once");
            assert_eq!(first_ids.len(), direct.len());
            for ((mesh_id, finish, local, seg, turret), expected) in
                first_ids.iter().zip(&direct)
            {
                assert_eq!((*finish, *local, *seg, *turret), (expected.finish, expected.local, expected.segment, expected.turret));
                let cached_mesh = meshes.get(*mesh_id).expect("cached mesh present");
                assert!(cached_mesh.asset_usage.contains(RenderAssetUsages::MAIN_WORLD));
                assert_eq!(cached_mesh.indices(), expected.mesh.indices());
                for attr in [
                    Mesh::ATTRIBUTE_POSITION,
                    Mesh::ATTRIBUTE_NORMAL,
                    Mesh::ATTRIBUTE_COLOR,
                    Mesh::ATTRIBUTE_UV_0,
                    Mesh::ATTRIBUTE_TANGENT,
                ] {
                    assert_eq!(cached_mesh.attribute(attr), expected.mesh.attribute(attr));
                }
            }
        }
    }

    #[test]
    fn sixty_four_allied_tanks_and_striders_share_template_handles_in_one_pass_and_cow_split_on_damage() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        layout.battle = true;
        let mut defs = Vec::with_capacity(128);
        let mut units = Vec::with_capacity(128);
        for i in 0..64 {
            let at = [120 + (i % 8) as i32 * 40, 16, 120 + (i / 8) as i32 * 40];
            defs.push(modding::range::RangeUnitDef {
                weapon: None,
                kind: RangeUnitKind::Tank,
                at,
                allied: true,
            });
            units.push(RangeUnit::of_kind(RangeUnitKind::Tank, at));
        }
        for i in 0..64 {
            let at = [520 + (i % 8) as i32 * 40, 16, 120 + (i / 8) as i32 * 40];
            defs.push(modding::range::RangeUnitDef {
                weapon: None,
                kind: RangeUnitKind::Strider,
                at,
                allied: true,
            });
            units.push(RangeUnit::of_kind(RangeUnitKind::Strider, at));
        }
        layout.units = defs;
        let mut sim = BlastRange::new(scaled_config(true, false, 1000));
        sim.layout = Some(layout);
        sim.units = units;

        let mut app = witness_test_app(sim);
        // One single update pass must spawn all 128 intact units without touching AsyncComputeTaskPool.
        app.update();
        {
            let art = app.world().resource::<WitnessArt>();
            assert_eq!(art.seen.len(), 128);
            assert!(art.seen.iter().all(Option::is_some));
            assert!(art.pending.iter().all(Option::is_none));
        }
        let tank_template = unit_mesh_ids(app.world_mut(), 0);
        let strider_template = unit_mesh_ids(app.world_mut(), 64);
        assert!(!tank_template.is_empty());
        assert!(!strider_template.is_empty());
        for id in 1..64 {
            assert_eq!(
                unit_mesh_ids(app.world_mut(), id),
                tank_template,
                "tank {id} did not share allied pristine template handles"
            );
        }
        for id in 65..128 {
            assert_eq!(
                unit_mesh_ids(app.world_mut(), id),
                strider_template,
                "strider {id} did not share allied pristine template handles"
            );
        }
        for &(_, _, mesh_id) in tank_template.iter().chain(&strider_template) {
            let mesh = app
                .world()
                .resource::<Assets<Mesh>>()
                .get(mesh_id)
                .expect("shared template mesh must stay live");
            assert!(mesh.asset_usage.contains(RenderAssetUsages::MAIN_WORLD));
        }

        // Damage Tank #0: COW split builds a distinct Mesh for Tank #0 while Tanks 1..64 keep shared handles.
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            let u = &mut scene.sim.units[0];
            let (nx, ty, nz) = (
                usize::from(u.body.vol.nx),
                usize::from(u.body.turret_y),
                usize::from(u.body.vol.nz),
            );
            let cell = (0..nx)
                .flat_map(|x| (0..ty).flat_map(move |y| (0..nz).map(move |z| [x, y, z])))
                .find(|p| u.body.vol.get(p[0], p[1], p[2]))
                .expect("hull cell");
            assert!(u.body.remove(cell[0], cell[1], cell[2]));
            u.removed.push(cell.map(|v| v as u8));
            u.revision += 1;
        }
        for _ in 0..200 {
            app.update();
            let done = {
                let art = app.world().resource::<WitnessArt>();
                let rev = art.geometry.units[0].revision;
                art.seen[0] == Some(rev) && art.pending[0].is_none()
            };
            if done {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let damaged_tank_0 = unit_mesh_ids(app.world_mut(), 0);
        assert_eq!(damaged_tank_0.len(), tank_template.len());
        assert!(
            damaged_tank_0
                .iter()
                .zip(&tank_template)
                .all(|(a, b)| a.2 != b.2),
            "damaged tank must split onto distinct Mesh AssetIds"
        );
        for id in 1..64 {
            assert_eq!(unit_mesh_ids(app.world_mut(), id), tank_template);
        }
        for &(_, _, mesh_id) in &tank_template {
            assert!(app.world().resource::<Assets<Mesh>>().contains(mesh_id));
        }

        // Kill Tank #1 (without prior dents): COW split onto charred meshes while Tanks 2..64 keep shared handles.
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.sim.units[1].status.alive = false;
        }
        for _ in 0..200 {
            app.update();
            let done = {
                let art = app.world().resource::<WitnessArt>();
                let rev = art.geometry.units[1].revision;
                art.seen[1] == Some(rev) && art.pending[1].is_none()
            };
            if done {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let dead_tank_1 = unit_mesh_ids(app.world_mut(), 1);
        assert!(dead_tank_1.iter().zip(&tank_template).all(|(a, b)| a.2 != b.2));
        for id in 2..64 {
            assert_eq!(unit_mesh_ids(app.world_mut(), id), tank_template);
        }

        // Scene generation reset reuses the exact cached handles in 1 pass without leaking duplicates.
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.generation += 1;
            scene.sim.units[0] = RangeUnit::of_kind(RangeUnitKind::Tank, scene.sim.units[0].at);
            scene.sim.units[1] = RangeUnit::of_kind(RangeUnitKind::Tank, scene.sim.units[1].at);
        }
        app.update();
        for id in 0..64 {
            assert_eq!(unit_mesh_ids(app.world_mut(), id), tank_template);
        }
        for id in 64..128 {
            assert_eq!(unit_mesh_ids(app.world_mut(), id), strider_template);
        }
    }

    #[test]
    #[ignore = "manual R&D micro-benchmark"]
    fn bench_cow_shared_template_spawn_512_mixed_units() {
        use std::collections::BTreeSet;
        use std::time::Instant;

        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        layout.battle = true;
        let mut defs = Vec::with_capacity(512);
        let mut units = Vec::with_capacity(512);
        for i in 0..512usize {
            let (kind, allied) = match i / 128 {
                0 => (RangeUnitKind::Tank, true),
                1 => (RangeUnitKind::Tank, false),
                2 => (RangeUnitKind::Strider, true),
                _ => (RangeUnitKind::Strider, false),
            };
            let at = [64 + (i % 32) as i32 * 28, 16, 64 + (i / 32) as i32 * 28];
            defs.push(modding::range::RangeUnitDef {
                weapon: None,
                kind,
                at,
                allied,
            });
            units.push(RangeUnit::of_kind(kind, at));
        }
        layout.units = defs;
        let mut sim = BlastRange::new(scaled_config(true, false, 1000));
        sim.layout = Some(layout);
        sim.units = units;

        let mut app = witness_test_app(sim);
        let t0 = Instant::now();
        app.update();
        let spawn_ms = t0.elapsed().as_secs_f64() * 1e3;

        let total_meshes_in_assets = app.world().resource::<Assets<Mesh>>().len();
        let mut witness_entities = 0usize;
        let mut unique_witness_ids = BTreeSet::new();
        {
            let w = app.world_mut();
            let mut q = w.query::<(&Witness, &Mesh3d)>();
            for (_, m) in q.iter(w) {
                witness_entities += 1;
                unique_witness_ids.insert(m.0.id());
            }
        }
        assert_eq!(app.world().resource::<WitnessArt>().seen.len(), 512);
        assert!(app.world().resource::<WitnessArt>().pending.iter().all(Option::is_none));
        println!(
            "BENCH witness COW 512 mixed units (256 Tank + 256 Strider, 2 teams): spawn_1pass_ms={spawn_ms:.3} witness_part_entities={witness_entities} unique_template_mesh_ids={} total_mesh_assets={total_meshes_in_assets} mesh_dedup_ratio={:.2}x",
            unique_witness_ids.len(),
            witness_entities as f64 / unique_witness_ids.len() as f64
        );
    }
}
