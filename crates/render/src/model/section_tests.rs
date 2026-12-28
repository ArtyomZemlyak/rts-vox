use super::*;
use modding::range::RangeUnitKind;
use sim_core::{
    burst::chunk::{Chunk, Shape},
    damage::{Frame, V3},
};

#[test]
fn raster_foot_paint_follows_both_parents_and_disappears_with_its_cell() {
    use voxel::unit::{Attach, Part};
    let mut root = UnitBody::new(16, 16, 16, 1);
    // Rest origins are (4,6,3), (6,3,4), (5,1,6).
    root.push_segment(Attach::flat((5, 6, 4), (1, 0, 1)), UnitBody::new(5, 5, 5, 1));
    let mut knee = Attach::flat((2, 1, 1), (0, 4, 0));
    knee.parent = 1;
    root.push_segment(knee, UnitBody::new(5, 5, 5, 1));
    let mut ankle = Attach::flat((1, 0, 2), (2, 2, 0));
    ankle.parent = 2;
    let mut foot = UnitBody::new(4, 3, 5, 1);
    foot.set(1, 1, 1, Part::Armour);
    root.push_segment(ankle, foot);
    // Only (6,2,7) is occupied. The first sample is outside the part
    // and the last lies in an empty cell of its bounding box.
    let samples = "0000011234007262cde30072748129";
    assert_eq!(segment_micro(&root, 2, samples), "000112cde3");
    assert!(root.segments[2].body.remove(1, 1, 1));
    assert!(segment_micro(&root, 2, samples).is_empty());
}

fn loose(body: &UnitBody) -> Chunk {
    let frame = Frame::new(body, V3::ZERO, 0, V3::UP);
    let mut cells = Vec::new();
    for z in 0..body.vol.nz {
        for y in 0..body.vol.ny {
            for x in 0..body.vol.nx {
                if body.vol.get(x as usize, y as usize, z as usize) {
                    cells.push([x, y, z]);
                }
            }
        }
    }
    Chunk::new(0, 0, cells, [frame; 2], Shape::from_body(body)).with_turret_y(body.turret_y)
}

#[test]
fn detached_rail_wheel_keeps_the_live_tread_and_only_its_own_hub() {
    use polygon::series;
    use RangeUnitKind::*;
    for (kind, body, xs, ys, zs) in [
        (RailLoco, voxel::unit::rail_loco(), 21..30, 0..8, 26..32),
        (RailDeck, voxel::unit::rail_deck(7, 1), 4..7, 0..3, 12..16),
    ] {
        // Cut the outside wheel at the axle. Its real detached frame is
        // centred on the subset, not the centre of the original consist.
        let mut wheel = body.clone();
        wheel.vol.cols.fill(0);
        for x in xs {
            for y in ys.clone() {
                for z in zs.clone() {
                    wheel.vol.set(x, y, z, body.vol.get(x, y, z));
                }
            }
        }
        let piece = loose(&wheel);
        let offset = Vec3::from([piece.centre.x, piece.centre.y, piece.centre.z]
            .map(|v| v.raw() as f32 / fx::ONE_RAW as f32));
        let tint = [0.2; 3];
        let pivot = root_centre(&body);
        let scale = f32::from(body.mm) / voxel::unit::WORLD_MM as f32;
        let mut live = std::array::from_fn(|_| MeshBuf::default());
        let _ = unit_to_mesh(&wheel, tint, (0, body.vol.ny.into()), pivot, &mut live,
            stock_paint(kind, None), |_| 0.);
        let base: usize = live.iter().map(|b| b.pos.len()).sum();
        series::draw(kind, &body, None, false, pivot, tint, &mut live,
            |[x, y, z]| wheel.vol.get(x.into(), y.into(), z.into()), |_| 0., None);
        let hub = live.iter().map(|b| b.pos.len()).sum::<usize>() - base;
        assert!(hub > 0);
        let cells = section_with_art(&body, &piece, tint, SectionArt::Stock(kind));
        let loose = section_with_art(&body, &piece, tint, SectionArt::Equipped(kind));
        let count = |mesh: &[(usize, MeshBuf)]| mesh.iter().map(|(_, b)| b.pos.len()).sum::<usize>();
        assert_eq!(count(&loose), count(&cells) + hub);
        let bounds = |bufs: Vec<&MeshBuf>, s: f32, at: Vec3| {
            let mut min = Vec3::splat(f32::INFINITY);
            let mut max = -min;
            for p in bufs.iter().flat_map(|b| &b.pos) {
                let v: Vec3 = Vec3::from(*p) * s + at;
                min = min.min(v);
                max = max.max(v);
            }
            (min, max)
        };
        let (raw, _) = bounds(cells.iter().map(|(_, b)| b).collect(), 1., offset);
        let (low, high) = bounds(loose.iter().map(|(_, b)| b).collect(), 1., offset);
        let (a, b) = bounds(live.iter().collect(), scale, Vec3::ZERO);
        assert!(raw.y.abs() < 0.001, "physical wheel moved in inspection");
        assert!((low.y - series::RAIL_HEAD_Y).abs() < 0.001, "{kind:?} {low:?}");
        assert!(low.distance(a) < 0.001 && high.distance(b) < 0.001);
        assert!(high.x - low.x < 12. && high.z - low.z < 10.);

        let config = modding::explosion::ExplosionConfig::from_ron(include_str!(
            "../../../../data/explosion.ron"
        )).unwrap();
        let equipped = range_section_geometry(
            &body, &piece, tint, SectionArt::Equipped(kind), &config, None,
        );
        assert!(equipped.iter().all(|(s,_)| matches!(s,
            Surface::Shell(series::rolling::ATLAS) | Surface::Cut)));
        assert!(equipped.iter().any(|(s,_)| *s == Surface::Cut));
        let (lo, hi) = bounds(equipped.iter()
            .filter(|(s,_)| *s == Surface::Shell(series::rolling::ATLAS))
            .map(|(_,b)| b).collect(), 1., offset);
        assert!((lo.y - series::RAIL_HEAD_Y).abs() < 0.05, "{kind:?} {lo:?}");
        assert!(hi.x - lo.x < 17. && hi.z - lo.z < 15.);
        let physical = range_section_geometry(
            &body, &piece, tint, SectionArt::Stock(kind), &config, None,
        );
        assert!(physical.iter().all(|(s,_)| matches!(s, Surface::Finish(_))));
    }
}

// Compare to the live mesh, not a stored triangle count. A shape redesign
// must carry through to large pieces and persistently saved wrecks.
#[test]
fn detached_towers_match_live_halves_with_a_cut_and_registered_trim() {
    for (kind, template) in [
        (RangeUnitKind::TurretT1, voxel::unit::turret_t1()),
        (RangeUnitKind::TurretT2, voxel::unit::turret_t2()),
        (RangeUnitKind::Crawler, voxel::unit::crawler()),
    ] {
        let mut damaged = template.clone();
        for z in 0..damaged.vol.nz {
            for y in 0..damaged.vol.ny {
                for x in 0..damaged.vol.nx {
                    if x < damaged.vol.nx / 3 || (x == damaged.vol.nx / 2 && z < damaged.vol.nz / 2)
                    {
                        damaged.remove(x as usize, y as usize, z as usize);
                    }
                }
            }
        }
        let piece = loose(&damaged);
        let saved = Chunk::from_body(
            0,
            0,
            std::sync::Arc::new(damaged.clone()),
            piece.frames,
            Shape::from_body(&damaged),
        );
        let tint = [0.2; 3];
        let mut live = Vec::new();
        for upper in [false, true] {
            let mut buffers = std::array::from_fn(|_| MeshBuf::default());
            tower_mesh(kind, &damaged, upper, tint, &mut buffers, |_| 0.0).unwrap();
            live.extend(
                buffers
                    .into_iter()
                    .enumerate()
                    .filter(|(_, b)| !b.is_empty()),
            );
        }
        assert!(!live.is_empty());
        for chunk in [&piece, &saved] {
            let mesh = section_with_art(&template, chunk, tint, SectionArt::Stock(kind));
            let offset = Vec3::from(
                [chunk.centre.x, chunk.centre.y, chunk.centre.z]
                    .map(|v| v.raw() as f32 / fx::ONE_RAW as f32),
            );
            assert_eq!(live.len(), mesh.len());
            for ((f, a), (g, b)) in live.iter().zip(&mesh) {
                assert_eq!(f, g);
                assert_eq!(a.pos.len(), b.pos.len());
                assert_eq!(a.idx.len(), b.idx.len());
                for (p, q) in a.pos.iter().zip(&b.pos) {
                    assert!(
                        (Vec3::from(*p) - Vec3::from(*q) - offset).length() < 0.001,
                        "{kind:?} {p:?} {q:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn loose_piece_and_saved_wreck_keep_the_same_breach_and_cut() {
    let mut template = UnitBody::new_scaled(12, 9, 10, 1, 200);
    for x in 3..10 {
        for y in 2..7 {
            for z in 3..6 {
                template.set(x,y,z,voxel::Part::Armour);
            }
        }
    }
    template.set_cut(3,6,3,2);
    let mut damaged = template.clone();
    for z in 3..6 {
        assert!(damaged.remove(5,4,z));
    }
    let piece = loose(&damaged);
    let saved = Chunk::from_body(
        0, 0, std::sync::Arc::new(damaged.clone()), piece.frames, Shape::from_body(&damaged),
    );
    let config = modding::explosion::ExplosionConfig::from_ron(include_str!(
        "../../../../data/explosion.ron"
    )).unwrap();
    let build = |chunk| range_section(&template, chunk, [0.2;3], SectionArt::Plain, &config);
    let flat = section_with_art(&template, &piece, [0.2;3], SectionArt::Plain);
    let moved = build(&piece);
    let wreck = build(&saved);
    assert!(!moved.is_empty());
    assert_eq!(moved.len(), wreck.len());
    assert_eq!(moved.len(), flat.len());
    for (((f,a),(g,b)),(_,original)) in moved.iter().zip(&wreck).zip(&flat) {
        assert_eq!(f,g);
        assert_eq!(a.idx,original.idx);
        assert_eq!(a.idx,b.idx);
        assert_eq!(a.pos.len(),b.pos.len());
        assert_eq!(a.pos, original.pos);
        for (p,q) in a.pos.iter().zip(&b.pos) {
            assert!(Vec3::from(*p).distance(Vec3::from(*q)) < 0.0001, "{p:?} {q:?}");
        }
    }
}

#[test]
fn plain_and_cut_scars_respect_the_bearing() {
    let mut body = UnitBody::new(8, 8, 8, 1);
    body.turret_y = 4;
    for y in 3..=4 {
        for x in 2..=4 {
            body.set(x, y, 3, voxel::Part::Armour);
        }
    }
    for cut in [false, true] {
        if cut {
            body.set_cut(2, 4, 3, 1);
        }
        for rows in [(0, 4), (4, 8)] {
            let draw = |missing: bool, depth: f32| {
                let mut buffers = std::array::from_fn(|_| MeshBuf::default());
                body_to_mesh_region(
                    &body, [0.2; 3], 1., rows, 0., [0.; 3], &mut buffers,
                    ([0; 3], [8; 3]), None,
                    |x, y, z| body.vol.get(x, y, z) && !(missing && x == 3),
                    Some(scars::Damage { original: &body, dent: &|_| depth }),
                );
                buffers
            };
            let intact = draw(false, 0.);
            assert!(intact.iter().any(|b| !b.pos.is_empty()));
            assert!(intact.iter().all(|b| b.scars.is_empty()), "{cut} {rows:?}");
            let damaged = draw(true, 0.5);
            let mut exposed = 0;
            for b in &damaged {
                if cut {
                    assert_eq!(b.scars.len() * 4, b.pos.len());
                }
                for (span, depth) in &b.scars {
                    if *depth == 0. {
                        // Dents can tilt a face slightly on the uncut path.
                        assert!(b.nrm[span.start][0].abs() > 0.99);
                        exposed += 1;
                    }
                }
            }
            assert_eq!(exposed, 2);
        }
    }
}

#[test]
fn detached_raster_segment_preserves_physical_half_and_its_four_paint_tiles() {
    use voxel::unit::{Attach, Part};
    let mut root = UnitBody::new_scaled(10, 10, 10, 1, 200);
    let mut plate = UnitBody::new_scaled(4, 3, 5, 1, 200);
    plate.set(1, 1, 1, Part::Armour);
    plate.set_cut(1, 1, 1, 1);
    let piece = loose(&plate).in_segment(0);
    // A neighbouring half cell belongs to the original, not the loose piece.
    plate.set(2, 1, 1, Part::Armour);
    plate.set_cut(2, 1, 1, 1);
    root.push_segment(Attach::flat((4, 4, 4), (1, 1, 1)), plate);
    let tiles = segment_micro(&root, 0, "001bc21234"); // (4,4,4), +Y
    assert_eq!(tiles, "0001121234");
    let config = modding::explosion::ExplosionConfig::from_ron(include_str!(
        "../../../../data/explosion.ron"
    )).unwrap();
    for art in [SectionArt::Plain, SectionArt::Raster(&tiles)] {
        let mesh = range_section(&root, &piece, [0.2; 3], art, &config);
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = -min;
        let mut roof = Vec::new();
        for (finish, buf) in &mesh {
            for (p, n) in buf.pos.iter().zip(&buf.nrm) {
                min = min.min(Vec3::from(*p));
                max = max.max(Vec3::from(*p));
                if n[1] > 0.99 {
                    roof.push(*finish);
                }
            }
        }
        assert!((max - min).abs_diff_eq(Vec3::new(2., 1., 2.), 1e-5), "{min:?} {max:?}");
        let scars: Vec<_> = mesh.iter().flat_map(|(_, b)| b.scars.iter().map(|(s, depth)| {
            assert_eq!(*depth, 0.);
            Vec3::from(b.nrm[s.start])
        })).collect();
        assert_eq!(scars, vec![Vec3::X]);
        if matches!(art, SectionArt::Raster(_)) {
            roof.sort_unstable();
            assert_eq!(roof, (0..4).flat_map(|i| [i; 4]).collect::<Vec<_>>());
        }
    }
}

#[test]
fn detached_raster_keeps_original_tile_address_and_world_scale() {
    let mut body = UnitBody::new_scaled(12, 8, 10, 1, 200);
    body.set(8, 3, 5, voxel::Part::Armour);
    let piece = loose(&body);
    let tile = format!("{:05x}01234", (5 * 8 + 3) * 12 + 8);
    let mesh = section_with_art(&body, &piece, [0.2; 3], SectionArt::Raster(&tile));
    assert_eq!(
        mesh.iter().map(|(_, b)| b.pos.len()).sum::<usize>(),
        (5 + 4) * 4
    );
    let extent = mesh
        .iter()
        .flat_map(|(_, b)| &b.pos)
        .map(|p| Vec3::from(*p).abs().max_element())
        .fold(0.0, f32::max);
    assert!((0.4..=1.0).contains(&extent), "{extent}");
}

#[test]
fn loose_stock_segments_keep_paint_while_custom_bodies_stay_plain() {
    for (kind, root) in [
        (RangeUnitKind::Tank, voxel::unit::tank()),
        (RangeUnitKind::Strider, voxel::unit::strider()),
    ] {
        let i = (0..root.segments.len())
            .find(|&i| stock_paint(kind, Some(i)).is_some())
            .unwrap();
        let piece = loose(&root.segments[i].body).in_segment(i as u8);
        let tint = [0.2; 3];
        let stock = section_with_art(&root, &piece, tint, SectionArt::Stock(kind));
        let plain = section_to_mesh_tinted(&root, &piece, tint);
        assert!(
            stock.iter().map(|(_, b)| b.pos.len()).sum::<usize>()
                > plain.iter().map(|(_, b)| b.pos.len()).sum::<usize>()
        );
    }
}

#[test]
fn dented_corpses_keep_shared_corners_closed_and_mark_direct_tower_owners() {
    for (kind, mut template) in [
        (RangeUnitKind::Tank, voxel::unit::tank()),
        (RangeUnitKind::TurretT1, voxel::unit::turret_t1()),
        (RangeUnitKind::TurretT2, voxel::unit::turret_t2()),
    ] {
        // Test the root hull/turret buffers directly without trailing barrel segments.
        template.segments.clear();
        let piece = loose(&template);
        let mut live = std::array::from_fn(|_| MeshBuf::default());
        let pivot = root_centre(&template);
        let upper = kind != RangeUnitKind::Tank;
        let owners = tower_mesh(kind, &template, upper, [0.3; 3], &mut live, |_| 0.0)
            .or_else(|| {
                unit_to_mesh(
                    &template,
                    [0.3; 3],
                    (0, template.turret_y as usize),
                    pivot,
                    &mut live,
                    stock_paint(kind, None),
                    |_| 0.0,
                )
            })
            .unwrap();
        // Every vertex must stay within the cell half-diagonal plus the facet displacement.
        let (finish, face, target) = owners
            .iter()
            .enumerate()
            .find_map(|(k, group)| {
                group.iter().enumerate().find_map(|(j, owner)| {
                    let [x, y, z] = owner.cell.map(usize::from);
                    let centre = Vec3::from(owner.cell.map(f32::from)) + Vec3::splat(0.5);
                    let vertex = Vec3::from(live[k].pos[4 * j]) + Vec3::from(pivot);
                    assert!(vertex.distance(centre) < 1.34);
                    (template.part_at(x, y, z) != voxel::Part::Core)
                        .then_some((k, j, owner.cell))
                })
            })
            .unwrap_or_else(|| panic!("{kind:?} visible plate"));
        let clean = Chunk::from_body(
            0,
            0,
            std::sync::Arc::new(template.clone()),
            piece.frames,
            Shape::from_body(&template),
        );
        let mut dents = voxel::impact::Dents::new();
        dents.insert(target, 100);
        let dented = clean.clone().with_dents(dents);
        let before = section_with_art(&template, &clean, [0.3; 3], SectionArt::Stock(kind));
        let after = section_with_art(&template, &dented, [0.3; 3], SectionArt::Stock(kind));
        assert_eq!(before.len(), after.len());
        let mut corners = std::collections::BTreeMap::new();
        let mut moved = false;
        let marked = |mesh: &[(usize, MeshBuf)]| {
            let mut group = mesh.iter().filter(|(k, _)| *k == finish);
            let buf = &if upper {
                group.next_back()
            } else {
                group.next()
            }
            .unwrap()
            .1;
            buf.col[4 * face..4 * face + 4].to_vec()
        };
        assert_ne!(
            marked(&before),
            marked(&after),
            "{kind:?} missing owner mark"
        );
        for ((_, a), (_, b)) in before.iter().zip(&after) {
            assert_eq!(a.pos.len(), b.pos.len());
            moved |= a.pos != b.pos;
            for (u, v) in a.pos.iter().zip(&b.pos) {
                let key = u.map(f32::to_bits);
                let slot = corners.entry(key).or_insert(*v);
                assert!(
                    Vec3::from(*slot).abs_diff_eq(Vec3::from(*v), 1e-5),
                    "{kind:?} split shared corner at {key:?}: {slot:?} vs {v:?}"
                );
            }
        }
        assert!(moved, "{kind:?} missing dent");
    }
}

#[test]
fn raster_cut_marks_only_the_newly_exposed_side() {
    let mut body = UnitBody::new(4, 4, 4, 1);
    body.set(0, 0, 0, voxel::Part::Armour);
    let mut buffers = std::array::from_fn(|_| MeshBuf::default());
    let owners = raster_body_to_mesh(&body, [0.3; 3], [0.; 3], &mut buffers, "", |_| 0.);
    let removed = [[1, 0, 0]].into_iter().collect();
    let mut marked = 0;
    for (buf, faces) in buffers.iter_mut().zip(owners) {
        let clean = buf.col.clone();
        owned_damage_marks(buf, &faces, &body, &Default::default(), &removed);
        for (i, face) in faces.iter().enumerate() {
            let changed = buf.col[4 * i..4 * i + 4] != clean[4 * i..4 * i + 4];
            assert_eq!(changed, face.outward() == Vec3::X);
            marked += usize::from(changed);
        }
    }
    assert_eq!(marked, 1);
}

#[test]
fn detached_segment_preserves_cuts_dents_and_shared_edges_across_finishes() {
    for (kind, root) in [
        (RangeUnitKind::Tank, voxel::unit::tank()),
        (RangeUnitKind::Strider, voxel::unit::strider()),
    ] {
        let i = root.legs.first().map_or(0, |leg| leg.thigh as usize);
        let mut damaged = root.segments[i].body.clone();
        let mark = [2, 0, 0];
        assert!(damaged.remove(3, 0, 0));
        let part = loose(&damaged).in_segment(i as u8);
        let dented = part.clone().with_dents([(mark, 40)].into_iter().collect());
        assert_eq!(dented.geom_hash(), part.geom_hash());
        assert_ne!(dented.hash(), part.hash());
        let build = |chunk| section_with_art(&root, chunk, [0.2; 3], SectionArt::Stock(kind));
        let baseline = build(&part);
        let mesh = build(&dented);
        let mut config = modding::explosion::ExplosionConfig::from_ron(include_str!(
            "../../../../data/explosion.ron"
        )).unwrap();
        config.unit_ablation_resistance = 180; // Same as the crawler field scenario.
        let depth = |work| {
            let piece = part.clone().with_dents([(mark, work)].into_iter().collect());
            range_section(&root, &piece, [0.2; 3], SectionArt::Stock(kind), &config)
                .iter().flat_map(|(_, b)| b.scars.iter().map(|(_, d)| *d))
                .fold(0.0_f32, f32::max)
        };
        assert!(depth(1) > 0. && depth(1) < depth(40), "{kind:?}");
        let mut shared = std::collections::BTreeMap::new();
        let mut moved = false;
        let mut cut = false;
        let mut dent = false;
        for ((f, old), (g, new)) in baseline.iter().zip(&mesh) {
            assert_eq!(f, g);
            assert_eq!(old.idx, new.idx);
            assert_eq!(old.pos.len(), new.pos.len());
            moved |= old.pos != new.pos;
            for (span, depth) in &new.scars {
                assert!(span.end <= new.pos.len());
                cut |= *depth == 0.;
                dent |= *depth > 0.;
            }
            for (u, v) in old.pos.iter().zip(&new.pos) {
                let key = u.map(f32::to_bits);
                assert_eq!(shared.entry(key).or_insert(*v), v);
            }
            for t in new.pos.chunks_exact(3) {
                let [a, b, c] = [t[0], t[1], t[2]].map(Vec3::from);
                assert!((b - a).cross(c - a).length_squared() > 1e-12);
            }
        }
        assert!(moved && cut && dent, "{kind:?}");
    }
}
