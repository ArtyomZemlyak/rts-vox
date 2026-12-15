//! Damage meshing runs off the frame thread; a bounded job per changed unit.
use super::*;
use bevy::tasks::{block_on, poll_once, AsyncComputeTaskPool, Task};
pub(super) use sim_core::blast::read_model::geometry::Revision;
#[cfg(test)]
use sim_core::blast::read_model::geometry::View;
use sim_core::blast::read_model::geometry::{Cursor, Mesh as Snapshot, Sampling};
pub(super) struct Pending {
    revision: Revision,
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

pub(super) struct PristineTemplateCache {
    entries: [[Option<Vec<CachedPart>>; TINT_BUCKETS]; RangeUnitKind::COUNT],
}

impl Default for PristineTemplateCache {
    fn default() -> Self {
        Self {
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
                build_pristine(kind, bucket_idx as u8, pristine, skins)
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

fn split_crawler_cutter(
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
fn build(unit: &Snapshot, pristine: &voxel::unit::UnitBody, skins: &SkinBindings) -> Vec<Built> {
    build_body(unit, pristine, skins, None, true)
}

fn build_body(
    unit: &Snapshot,
    pristine: &voxel::unit::UnitBody,
    skins: &SkinBindings,
    raster: Option<&str>,
    stock: bool,
) -> Vec<Built> {
    let config = &unit.config;
    let id = unit.id;
    let mut result = Vec::new();
    let centre = Vec3::from(render::model::root_centre(&unit.body));
    let lost = |v: Vec3| {
        let q = v.floor().as_ivec3();
        q.cmpge(IVec3::ZERO).all()
            && q.cmplt(IVec3::new(
                pristine.vol.nx as i32,
                pristine.vol.ny as i32,
                pristine.vol.nz as i32,
            ))
            .all()
            && pristine.vol.get(q.x as usize, q.y as usize, q.z as usize)
            && !unit.body.vol.get(q.x as usize, q.y as usize, q.z as usize)
    };
    let mut draw = |body: &voxel::unit::UnitBody,
                    pivot: [f32; 3],
                    pos: Vec3,
                    rot: Quat,
                    segment: Option<usize>,
                    rows: (usize, usize),
                    turret: bool| {
        let mut bufs = std::array::from_fn(|_| MeshBuf::default());
        let dent = |cell: [u8; 3]| {
            let work = match segment {
                Some(seg) if raster.is_some() => unit.segment_dents.get(&(seg as u8,cell)),
                _ => unit.dents.get(&cell),
            };
            let Some(&work) = work else { return 0.0 };
            let cost = sim_core::blast::unit_work(body, cell.map(usize::from), config);
            (work as f32 / cost as f32).clamp(0.0, 1.0)
        };
        let tower = if stock && matches!(segment, None | Some(255)) && raster.is_none() {
            render::model::tower_mesh(
                unit.revision.kind, body, turret, body_tint(unit.allied, id), &mut bufs, dent,
            )
        } else {
            None
        };
        let damaged_part = segment.filter(|&s| raster.is_none() && s != 255 && unit.revision.damage > 0);
        let owners = if let Some(seg) = damaged_part {
            // A segment cell belongs to this part, regardless of its pose,
            // bevel normal or the location of a neighbouring hull panel.
            render::model::segment_to_mesh(
                body, &pristine.segments[seg].body, body_tint(unit.allied, id), pivot, &mut bufs,
                if stock { render::model::stock_paint(unit.revision.kind, segment) } else { None },
                |cell| {
                    let direct = unit.segment_dents.get(&(seg as u8, cell)).map_or(0., |&work| {
                        let cost = sim_core::blast::unit_work(body, cell.map(usize::from), config);
                        work as f32 / cost.max(1) as f32
                    });
                    let backing = skins.owner(pristine, seg, cell)
                        .and_then(|p| unit.dents.get(&p).map(|&work| (p, work)))
                        .map_or(0., |(p, work)| {
                            let cost = sim_core::blast::unit_work(&unit.body, p.map(usize::from), config);
                            work as f32 / cost.max(1) as f32
                        });
                    direct.max(backing)
                },
            );
            None
        } else if let Some(micro) = raster {
            let local = segment.map(|seg| render::model::segment_micro(pristine,seg,micro));
            let micro = local.as_deref().unwrap_or(micro);
            if rows.0 == rows.1 {
                return;
            }
            Some(render::model::raster_body_to_mesh(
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
        for (k, buf) in bufs.iter_mut().enumerate() {
            if buf.idx.is_empty() {
                continue;
            }
            if unit.revision.kind == RangeUnitKind::ArtilleryTurretT3
                && k == usize::from(voxel::unit::FINISH_STEEL - 1)
            {
                siege_steel(buf);
            }
            weather(buf, k);
            if unit.revision.damage > 0 && damaged_part.is_none() {
                for j in 0..buf.pos.len() {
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
                    let mut severity = 0.0_f32;
                    if let Some(owner) = owner {
                        let work = unit.dents.get(&owner).copied().unwrap_or(0);
                        if work > 0 {
                            let cost = sim_core::blast::unit_work(
                                &unit.body,
                                owner.map(usize::from),
                                config,
                            );
                            severity = (work as f32 / cost as f32).clamp(0.0, 1.0);
                        }
                    }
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
                        // The net already moved shared corners together.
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
            result.push(Built {
                mesh: mesh(buf),
                finish: k,
                local: Transform::from_translation(pos).with_rotation(rot),
                segment,
                turret,
            });
        }
    };
    // The cutter remains authoritative voxels of the hull for damage and
    // mining, but gets its own picture so it can pivot and spin.
    let (shell, cutter) = if unit.revision.kind == RangeUnitKind::Crawler {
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
        (0, unit.body.turret_y as usize),
        false,
    );
    draw(
        root,
        centre.to_array(),
        Vec3::ZERO,
        Quat::IDENTITY,
        None,
        (unit.body.turret_y as usize, usize::MAX),
        true,
    );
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
        let clipped = skins.clipped(pristine, &unit.body, seg);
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

pub(super) fn update(
    mut commands: Commands,
    scene: Res<Scene>,
    mut art: ResMut<WitnessArt>,
    debris_art: Res<Art>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut cache: Local<PristineTemplateCache>,
    mut old: Query<(Entity, &Witness, &mut MeshMaterial3d<StandardMaterial>)>,
) {
    let art = &mut *art;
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
                if let Some(finish) = art.materials.iter().position(|m| *m == material.0) {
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
        let pristine_ready = art.seen[id] != Some(unit.revision)
            && scene.sim.units.get(id).is_some_and(|live| {
                live.kind == unit.revision.kind
                    && live.at == unit.anchor
                    && live.authored_template().is_none()
                    && is_pristine_unit(unit.revision, live, &art.pristine[kind_idx])
            });
        if pristine_ready {
            if art.pending[id].take().is_some() {
                active -= 1;
            }
            if replaced.is_empty() {
                replaced.resize(count, false);
            }
            replaced[id] = true;
            let allied = battle_mode.then(|| scene.sim.allied(id));
            let bucket = tint_bucket(allied, id);
            let parts = pristine_template_parts(
                &mut cache,
                unit.revision.kind,
                bucket,
                &art.pristine[kind_idx],
                &art.skins[kind_idx],
                &mut meshes,
            );
            let base = Vec3::from(unit.anchor.map(|v| v as f32));
            for part in parts {
                let mut transform = part.local;
                transform.translation += base;
                commands.spawn((
                    Mesh3d(part.handle.clone()),
                    MeshMaterial3d(art.materials[part.finish].clone()),
                    transform,
                    Witness(id, part.local, part.segment, part.turret),
                ));
            }
            art.seen[id] = Some(unit.revision);
            continue;
        }
        if let Some(pending) = art.pending[id].as_mut() {
            if let Some(parts) = block_on(poll_once(&mut pending.task)) {
                let built_revision = pending.revision;
                art.pending[id] = None;
                active -= 1;
                // A reset invalidates all jobs above. Damage may have advanced
                // while this job ran: show this completed revision, then build
                // the latest one; never restart an in-flight job every tick.
                if replaced.is_empty() {
                    replaced.resize(count, false);
                }
                replaced[id] = true;
                let base = Vec3::from(unit.anchor.map(|v| v as f32));
                for mut b in parts {
                    // Section view needs the original vertices in the main world.
                    b.mesh.asset_usage |= RenderAssetUsages::MAIN_WORLD;
                    let mut transform = b.local;
                    transform.translation += base;
                    commands.spawn((
                        Mesh3d(meshes.add(b.mesh)),
                        MeshMaterial3d(if !unit.revision.dead {
                            art.materials[b.finish].clone()
                        } else {
                            art.burned_materials[b.finish].clone()
                        }),
                        transform,
                        Witness(id, b.local, b.segment, b.turret),
                    ));
                }
                art.seen[id] = Some(built_revision);
            }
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
            .and_then(|layout| layout.unit_bodies.get(&id))
            .filter(|body| body.voxels.is_some())
            .map(|body| body.micro.clone());
        let authored = scene.sim.units.get(id).and_then(|u| u.authored_template()).cloned();
        let pristine = art.pristine.clone();
        let skins = art.skins.clone();
        art.pending[id] = Some(Pending {
            revision,
            task: AsyncComputeTaskPool::get().spawn(async move {
                if let Some(authored) = authored {
                    build_body(
                        &snapshot,
                        &authored,
                        &SkinBindings::structural(&authored),
                        raster.as_deref(),
                        false,
                    )
                } else {
                    build(&snapshot, &pristine[kind], &skins[kind])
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
