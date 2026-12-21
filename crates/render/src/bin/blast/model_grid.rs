//! Optional inspection of the *actual* occupied cells of a bound model.
//! Attach once per drawn frame of reference, independently of finish count.
//! The parent controls interpolation and despawns its grid on every remesh.
use super::*;
use bevy::light::NotShadowCaster;
use std::collections::BTreeMap;

#[derive(Resource, Default)]
pub(super) struct Grid(pub bool);

#[derive(Component)]
pub(super) struct Outline(Option<(Handle<Mesh>, Vec4)>);

/// Independent of the selected visual mode. Its parent is the moving piece.
#[derive(Component)]
pub(super) struct Section(pub u64);

/// A single edge per exposed cell boundary. Internal faces never emit lines.
fn lines(
    v: &voxel::topo::unit::UnitVol,
    rows: std::ops::Range<u8>,
    mm: u16,
    centre: [f32; 3],
    (basis, offset): (Mat3, Vec3),
    pos: &mut Vec<[f32; 3]>,
) {
    let size = [v.nx, v.ny, v.nz];
    // Three edge bits per grid corner. Avoid tree allocation and ordering
    // work for every visible wire on a dense model.
    let [nx, ny, nz] = size.map(|n| usize::from(n) + 1);
    let mut edges = vec![0u8; nx * ny * nz];
    let slot = |[x, y, z]: [u8; 3]| (usize::from(x) * ny + usize::from(y)) * nz + usize::from(z);
    let mut count = 0;
    for x in 0..size[0] {
        for y in rows.clone() {
            for z in 0..size[2] {
                if !v.get(x as usize, y as usize, z as usize) {
                    continue;
                }
                let p = [x, y, z];
                for axis in 0..3 {
                    for high in [false, true] {
                        let mut q = p;
                        q[axis] = if high {
                            q[axis] + 1
                        } else {
                            q[axis].wrapping_sub(1)
                        };
                        if q[axis] < size[axis]
                            && rows.contains(&q[1])
                            && v.get(q[0] as usize, q[1] as usize, q[2] as usize)
                        {
                            continue;
                        }
                        let mut start = p;
                        start[axis] += u8::from(high);
                        for across in [(axis + 1) % 3, (axis + 2) % 3] {
                            let mut end = start;
                            end[3 - axis - across] += 1;
                            for corner in [start, end] {
                                let bits = &mut edges[slot(corner)];
                                let mask = 1 << across;
                                count += usize::from(*bits & mask == 0);
                                *bits |= mask;
                            }
                        }
                    }
                }
            }
        }
    }
    let scale = f32::from(mm) / voxel::unit::WORLD_MM as f32;
    let xyz = |p: [u8; 3]| {
        let local = (Vec3::from_array(p.map(f32::from)) - Vec3::from_array(centre)) * scale;
        (basis * local + offset).to_array()
    };
    pos.reserve(count * 2);
    for (index, mut bits) in edges.into_iter().enumerate() {
        while bits != 0 {
            let a = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            let mut p = [index / (ny * nz), index / nz % ny, index % nz].map(|v| v as u8);
            pos.push(xyz(p));
            p[a] += 1;
            pos.push(xyz(p));
        }
    }
}

fn mesh_lines(pos: Vec<[f32; 3]>) -> Mesh {
    Mesh::new(
        PrimitiveTopology::LineList,
        RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, pos)
}

fn layer_rows(body: &voxel::unit::UnitBody, layer: Option<bool>) -> std::ops::Range<u8> {
    match layer {
        Some(true) if body.turret_y > 0 => body.turret_y..body.vol.ny,
        Some(false) if body.turret_y > 0 => 0..body.turret_y,
        _ => 0..body.vol.ny,
    }
}

fn wire(body: &voxel::unit::UnitBody, centre: [f32; 3], layer: Option<bool>) -> Mesh {
    let mut pos = Vec::new();
    lines(
        &body.vol,
        layer_rows(body, layer),
        body.mm,
        centre,
        (Mat3::IDENTITY, Vec3::ZERO),
        &mut pos,
    );
    mesh_lines(pos)
}

fn section_wire(c: &sim_core::burst::chunk::Chunk, root: &voxel::unit::UnitBody) -> Mesh {
    use render::model::{attached_section_frames, pivot_centre, section_frames};
    let template = c.segment.map_or(root, |i| &root.segments[i as usize].body);
    let frames = section_frames(c);
    let mut pos = Vec::new();
    let mut root_lines = |v: &voxel::topo::unit::UnitVol| {
        for (layer, frame) in frames.iter().copied().enumerate() {
            if layer == 1 && template.turret_y == 0 {
                break;
            }
            let centre = c.frames[layer]
                .centre
                .map(|a| a.raw() as f32 / fx::ONE_RAW as f32);
            lines(
                v,
                layer_rows(template, Some(layer == 1)),
                template.mm,
                centre,
                frame,
                &mut pos,
            );
        }
    };
    if let Some(b) = c.body.as_deref() {
        root_lines(&b.vol);
        for (i, pose) in attached_section_frames(template, b) {
            let s = &b.segments[i];
            let frame = frames[usize::from(pose.turret)];
            let at = (
                frame.0 * Mat3::from_quat(pose.rot),
                frame.0 * pose.pos + frame.1,
            );
            lines(
                &s.body.vol,
                0..s.body.vol.ny,
                s.body.mm,
                pivot_centre(&s.attach),
                at,
                &mut pos,
            );
        }
    } else {
        let v = &template.vol;
        let mut selected = voxel::topo::unit::UnitVol::new(v.nx, v.ny, v.nz);
        for &[x, y, z] in &c.cells {
            selected.set(x.into(), y.into(), z.into(), true);
        }
        root_lines(&selected);
    }
    mesh_lines(pos)
}

pub(super) fn sync(
    mut commands: Commands,
    grid: Res<Grid>,
    scene: Res<Scene>,
    art: Option<Res<WitnessArt>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut paint: Local<Option<[Handle<StandardMaterial>; 2]>>,
    parts: Query<(Entity, &Witness, &Mesh3d)>,
    added: Query<Entity, Or<(Added<Witness>, Added<Section>)>>,
    sections: Query<(Entity, &Section)>,
    displayed: Query<(Entity, &ChildOf), With<Outline>>,
) {
    if !grid.0 {
        if grid.is_changed() {
            for (id, _) in &displayed {
                commands.entity(id).try_despawn();
            }
        }
        return;
    }
    if !grid.is_changed() && added.is_empty() {
        return;
    }
    let ink = paint.get_or_insert_with(|| {
        [
            Color::srgba(0.06, 0.94, 1., 0.46),
            Color::srgba(1., 0.63, 0.10, 0.6),
        ]
        .map(|color| {
            materials.add(StandardMaterial {
                base_color: color,
                unlit: true,
                alpha_mode: AlphaMode::Blend,
                ..default()
            })
        })
    });
    let mut frames = BTreeMap::new();
    let mut missing: BTreeMap<_, _> = sections.iter().map(|(e, s)| (s.0, e)).collect();
    for (_, parent) in &displayed {
        if let Ok((_, w, _)) = parts.get(parent.parent()) {
            frames.insert((w.0, w.2, w.3), None);
        } else if let Ok((_, s)) = sections.get(parent.parent()) {
            missing.remove(&s.0);
        }
    }
    if !missing.is_empty() {
        for f in &scene.sim.matter.debris.fragments {
            let Some(&parent) = missing.get(&f.id) else {
                continue;
            };
            let Some(chunk) = &f.chunk else { continue };
            let Some(unit) = scene.sim.units.get(usize::from(chunk.template)) else {
                continue;
            };
            let Some(root) = unit
                .authored_template()
                .map(|t| t.as_ref())
                .or_else(|| art.as_ref().map(|a| &a.pristine[fragments::section_kind(chunk, unit.kind).index()]))
            else {
                continue;
            };
            commands.spawn((
                Mesh3d(meshes.add(section_wire(chunk, root))),
                MeshMaterial3d(ink[usize::from(chunk.segment.is_some())].clone()),
                ChildOf(parent),
                Transform::IDENTITY,
                NotShadowCaster,
                Outline(None),
            ));
        }
    }
    for (entity, w, mesh) in &parts {
        frames
            .entry((w.0, w.2, w.3))
            .or_insert(Some((entity, mesh.0.id())));
    }
    // A shared rigid mesh has identical rest geometry and cell occupancy.
    // Keep distinct transforms, and retain no extra handles after F4 goes off.
    let mut wires = BTreeMap::new();
    for ((id, seg, upper), parent) in frames {
        let Some((parent, source)) = parent else {
            continue;
        };
        let Some(unit) = scene.sim.units.get(id) else {
            continue;
        };
        if !unit_names::supports_models(&scene.sim, id) {
            continue;
        }
        let authored = unit.authored_template().is_some();
        let foundry_tools = unit.kind == RangeUnitKind::Crawler
            && unit
                .authored_template()
                .and_then(witness::foundry_crawler_tools)
                .is_some();
        let foundry_cannons = unit
            .authored_template()
            .and_then(witness::foundry_cannons)
            .is_some();
        if foundry_cannons
            && matches!(
                seg,
                Some(witness::FOUNDRY_CANNON_0_SEG..=witness::FOUNDRY_CANNON_1_SEG)
            )
        {
            continue;
        }
        let cutter;
        let (body, pivot) = match crawler_grid_mode(unit.kind, authored, foundry_tools, seg) {
            CrawlerGridMode::SkipFoundryDrum => continue,
            CrawlerGridMode::StockSplit => {
                let (hull, head) = witness::split_crawler_cutter(&unit.body);
                cutter = if seg.is_some() { head } else { hull };
                (&cutter, render::model::root_centre(&unit.body))
            }
            CrawlerGridMode::Normal => {
                if let Some(i) = seg {
                    let Some(s) = unit.body.segments.get(i) else {
                        continue;
                    };
                    (&s.body, render::model::pivot_centre(&s.attach))
                } else {
                    (&unit.body, render::model::root_centre(&unit.body))
                }
            }
        };
        let handle = wires
            .entry(source)
            .or_insert_with(|| meshes.add(wire(body, pivot, seg.is_none().then_some(upper))));
        commands.spawn((
            Mesh3d(handle.clone()),
            MeshMaterial3d(ink[usize::from(seg.is_some())].clone()),
            ChildOf(parent),
            Transform::IDENTITY,
            NotShadowCaster,
            Outline(None),
        ));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CrawlerGridMode {
    Normal,
    StockSplit,
    SkipFoundryDrum,
}

fn crawler_grid_mode(
    kind: RangeUnitKind,
    authored: bool,
    foundry_tools: bool,
    seg: Option<usize>,
) -> CrawlerGridMode {
    if foundry_tools {
        if matches!(
            seg,
            Some(witness::FOUNDRY_CRAWLER_BORE_SEG..=witness::FOUNDRY_CRAWLER_DRUM_SEG)
        ) {
            CrawlerGridMode::SkipFoundryDrum
        } else {
            CrawlerGridMode::Normal
        }
    } else if !authored && kind == RangeUnitKind::Crawler && matches!(seg, None | Some(255)) {
        CrawlerGridMode::StockSplit
    } else {
        CrawlerGridMode::Normal
    }
}

#[cfg(test)]
mod foundry_crawler_drum_grid_tests {
    use super::*;

    #[test]
    fn crawler_overlay_keeps_foundry_and_foreign_studio_whole() {
        for seg in [Some(255), Some(254), Some(253)] {
            assert_eq!(
                crawler_grid_mode(RangeUnitKind::Crawler, true, true, seg),
                CrawlerGridMode::SkipFoundryDrum
            );
        }
        assert_eq!(
            crawler_grid_mode(RangeUnitKind::Crawler, true, true, None),
            CrawlerGridMode::Normal
        );
        assert_eq!(
            crawler_grid_mode(RangeUnitKind::Crawler, true, false, None),
            CrawlerGridMode::Normal
        );
        assert_eq!(
            crawler_grid_mode(RangeUnitKind::Crawler, false, false, None),
            CrawlerGridMode::StockSplit
        );
        assert_eq!(
            crawler_grid_mode(RangeUnitKind::Crawler, false, false, Some(255)),
            CrawlerGridMode::StockSplit
        );
    }
}

/// Clip local line pairs by the exact lab half-space used for triangles.
/// Keep one immutable source handle so dragging the plane is reversible.
fn halfspace(points: &[[f32; 3]], plane: Vec4) -> Vec<[f32; 3]> {
    let mut result = Vec::new();
    for pair in points.chunks_exact(2) {
        let a = Vec3::from_array(pair[0]);
        let b = Vec3::from_array(pair[1]);
        let da = plane.dot(a.extend(1.));
        let db = plane.dot(b.extend(1.));
        if da < 0. && db < 0. {
            continue;
        }
        if (da < 0.) == (db < 0.) {
            result.extend_from_slice(pair);
        } else {
            let at = a.lerp(b, da / (da - db)).to_array();
            if da < 0. {
                result.extend([at, pair[1]]);
            } else {
                result.extend([pair[0], at]);
            }
        }
    }
    result
}

pub(super) fn clip(
    grid: Res<Grid>,
    lab: Option<Res<laboratory::Laboratory>>,
    transforms: Query<&Transform>,
    mut lines: Query<(&ChildOf, &mut Mesh3d, &mut Outline)>,
    mut meshes: ResMut<Assets<Mesh>>,
) {
    if !grid.0 {
        return;
    }
    let cut = lab.as_ref().and_then(|l| l.section_cut());
    for (parent, mut displayed, mut outline) in &mut lines {
        let Some((axis, point, positive)) = cut else {
            if let Some((original, _)) = outline.0.take() {
                displayed.0 = original;
            }
            continue;
        };
        let Ok(t) = transforms.get(parent.parent()) else {
            continue;
        };
        let sign = if positive { 1. } else { -1. };
        let n = (t.rotation.inverse() * Vec3::AXES[axis]) * t.scale * sign;
        let plane = n.extend((t.translation[axis] - point as f32) * sign);
        if outline.0.as_ref().is_some_and(|(_, p)| *p == plane) {
            continue;
        }
        let full = outline
            .0
            .as_ref()
            .map_or_else(|| displayed.0.clone(), |(src, _)| src.clone());
        let Some(bevy::mesh::VertexAttributeValues::Float32x3(points)) = meshes
            .get(&full)
            .and_then(|m| m.attribute(Mesh::ATTRIBUTE_POSITION))
        else {
            continue;
        };
        let cut = mesh_lines(halfspace(points, plane));
        outline.0 = Some((full, plane));
        displayed.0 = meshes.add(cut);
    }
}

#[test]
fn section_preserves_line_pairs_and_exact_intersection_on_both_sides() {
    let points = [[-2., 1., 0.], [2., 1., 0.], [-2., 0., 1.], [-3., 0., 1.]];
    let right = halfspace(&points, Vec4::X);
    let left = halfspace(&points, -Vec4::X);
    assert_eq!(right, [[0., 1., 0.], [2., 1., 0.]]);
    assert_eq!(left, [[-2., 1., 0.], [0., 1., 0.], points[2], points[3]]);
}

#[test]
fn grid_has_no_duplicate_edges_and_uses_physical_scale() {
    use voxel::unit::{Part, UnitBody};
    let mut body = UnitBody::new_scaled(3, 3, 3, 1, 200);
    body.set(1, 1, 1, Part::Armour);
    let pivot = [1.; 3];
    let mesh = wire(&body, pivot, None);
    assert_eq!(mesh.count_vertices(), 24);
    let Some(bevy::mesh::VertexAttributeValues::Float32x3(p)) =
        mesh.attribute(Mesh::ATTRIBUTE_POSITION)
    else {
        panic!()
    };
    assert!(p.iter().flatten().all(|v| *v == 0. || *v == 2.));
    body.set(2, 1, 1, Part::Armour);
    assert_eq!(wire(&body, pivot, None).count_vertices(), 40);
}
