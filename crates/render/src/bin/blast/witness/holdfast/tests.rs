use super::*;
use modding::range_frontier::{living_veins, Faction};
use voxel::unit::Part;

// Use the bundled Studio bytes and the loader's role/finish convention, without
// instantiating a world, physics pools, frame loop or GPU.
fn fixture() -> Snapshot {
    let map = living_veins(Faction::Mycelium, Faction::Terrans).unwrap();
    let def = map.unit_body(0).unwrap();
    let [nx, ny, nz] = def.size;
    let mut body = UnitBody::new_scaled(nx, ny, nz, def.core_size, def.cell_mm.unwrap());
    let (w, h) = (usize::from(nx), usize::from(ny));
    for (i, b) in def.voxel_codes().enumerate() {
        let b = b.unwrap();
        if b == 0 {
            continue;
        }
        let (x, y, z) = (i % w, i / w % h, i / w / h);
        let role = match b & 15 {
            1 => Part::Armour,
            2 => Part::Core,
            _ => panic!("unexpected Studio role"),
        };
        body.set(x, y, z, role);
        body.set_finish(x, y, z, b >> 4);
    }
    assert!(body.seat_core());
    let config = scaled_config(true, false, 1000);
    Snapshot {
        generation: 1,
        tick: 0,
        id: 0,
        revision: Revision {
            removed: 0,
            damage: 0,
            kind: map.units[0].kind,
            dead: false,
            resistance: config.unit_ablation_resistance,
            role_resistance_milli: config.unit_role_resistance_milli,
        },
        body,
        dents: default(),
        segment_dents: default(),
        seg_gone: vec![],
        allied: Some(true),
        config,
    }
}

#[test]
fn only_explicit_studio_surface_enables_the_polypore() {
    let unit = fixture();
    assert_eq!(unit.revision.kind, RangeUnitKind::Base);
    let map = living_veins(Faction::Terrans, Faction::Mycelium).unwrap();
    let mut def = map.unit_body(0).unwrap().clone();
    assert!(selected(&def, &unit.body));
    assert!(!selected(&def, &voxel::unit::command_base()));
    def.surface = None;
    assert!(!selected(&def, &unit.body), "same palette, ordinary body");
    let shelves = Shelf::discover(&unit.body);
    assert_eq!(shelves.len(), 3);
    assert!(shelves[0].radius.x > shelves[1].radius.x * 1.4);
    assert!(shelves[0].centre.y > shelves[1].centre.y);
    assert!(shelves[1].centre.distance(shelves[2].centre) > 20.);
}

fn check_faces(shell: &Shell, body: &UnitBody) {
    for v in &shell.knots {
        assert!(v.point.distance(v.origin) <= 0.4451);
        if v.cut || v.origin.y == 0. {
            assert_eq!(v.point, v.origin);
        }
    }
    for f in &shell.faces {
        let [a, b, c, d] = f.corners.map(|i| shell.knots[i].point);
        for cross in [(b - a).cross(c - a), (c - a).cross(d - a)] {
            assert!(
                cross.dot(f.normal) > 0.,
                "inverted or degenerate face at {a:?}"
            );
        }
        let centre = f
            .corners
            .into_iter()
            .map(|i| shell.knots[i].origin)
            .sum::<Vec3>()
            * 0.25;
        let owner = (centre - f.normal * 0.5).floor().as_ivec3();
        let air = (centre + f.normal * 0.5).floor().as_ivec3();
        assert!(present(body, owner) && !present(body, air));
    }
}

#[test]
fn tissue_welds_and_has_one_outward_quad_per_live_boundary() {
    let unit = fixture();
    let b = &unit.body;
    let mut skin = Shell::extract(&unit, b);
    let face_count = skin.faces.len();
    assert_eq!(face_count, 14284);
    skin.sculpt(&Shelf::discover(b), Vec3::ONE, Vec3::ZERO);
    check_faces(&skin, b);
    let buffers = skin.split(b);
    assert!(buffers[0..4].iter().all(|buf| !buf.is_empty()));
    assert!(buffers[4].is_empty());
    assert_eq!(
        buffers.iter().map(|b| b.idx.len()).sum::<usize>(),
        face_count * 6
    );
    assert!(buffers.iter().map(|b| b.pos.len()).sum::<usize>() < 2 * face_count);
    for buf in &buffers {
        assert_eq!(buf.pos.len(), buf.nrm.len());
        assert_eq!(buf.pos.len(), buf.tan.len());
        assert_eq!(buf.pos.len(), buf.uv.len());
        for (n, t) in buf.nrm.iter().zip(&buf.tan) {
            let tangent = Vec3::new(t[0], t[1], t[2]);
            assert!((tangent.length() - 1.).abs() < 0.001);
            assert!(tangent.dot(Vec3::from(*n)).abs() < 0.001);
        }
        assert_eq!(buf.pos.len(), buf.col.len());
        assert!(buf
            .nrm
            .iter()
            .all(|&n| (Vec3::from(n).length() - 1.).abs() < 0.001));
    }
    // Pivot on the floor, with Studio's 200 mm pitch in decimetres.
    let max_y = buffers
        .iter()
        .flat_map(|b| &b.pos)
        .map(|p| p[1])
        .fold(0f32, f32::max);
    assert!((105.0..107.0).contains(&max_y));
}

#[test]
fn through_cut_dent_and_restore_keep_the_same_shelf_centres() {
    let mut unit = fixture();
    let pristine = unit.body.clone();
    let growth = Growth::default();
    let intact = growth.build(&unit, &pristine);
    assert_eq!(intact.len(), 4);
    assert!(intact
        .iter()
        .all(|p| p.segment.is_none() && !p.turret && !p.intact));
    let centres = growth.0.get().unwrap().as_ptr();
    let mut removed = 0;
    for y in 0..usize::from(unit.body.vol.ny) {
        if unit.body.remove(15, y, 29) {
            removed += 1;
        }
    }
    assert!(removed > 5);
    let mut cut = Shell::extract(&unit, &pristine);
    assert!(cut.faces.iter().any(|f| f.wound));
    let foot = Vec3::new(31.5, 0., 24.5);
    cut.sculpt(growth.0.get().unwrap(), Vec3::ONE, foot);
    check_faces(&cut, &unit.body);
    // The entire column stays open. No triangle can cover the shot's centre.
    for f in &cut.faces {
        let q = f.corners.map(|i| cut.knots[i].point);
        assert!(
            q.iter().all(|p| p.x < 15.5)
                || q.iter().all(|p| p.x > 15.5)
                || q.iter().all(|p| p.z < 29.5)
                || q.iter().all(|p| p.z > 29.5)
        );
    }
    assert_eq!(growth.build(&unit, &pristine).len(), 5);
    unit.body = pristine.clone();
    let cell = cells(&pristine).max_by_key(|p| p[1]).unwrap();
    let work = sim_core::blast::unit_work(&pristine, cell, &unit.config);
    unit.dents.insert(cell.map(|n| n as u8), work);
    let mut hit = Shell::extract(&unit, &pristine);
    hit.sculpt(growth.0.get().unwrap(), Vec3::ONE, foot);
    assert!(hit.knots.iter().any(|v| v.dent > 0.9));
    check_faces(&hit, &unit.body);
    unit.dents.clear();
    assert_eq!(growth.build(&unit, &pristine).len(), intact.len());
    assert_eq!(centres, growth.0.get().unwrap().as_ptr());
}

#[test]
fn palette_is_bounded_opaque_and_dies_without_luminous_tissue() {
    let mut assets = Assets::<StandardMaterial>::default();
    let mut palette = Materials::default();
    let mut images = Assets::<Image>::default();
    let live = CHANNELS.map(|c| palette.get(c, false, &mut assets, Some(&mut images)));
    let dead = palette.get(CAP, true, &mut assets, Some(&mut images));
    for (c, h) in CHANNELS.into_iter().zip(&live) {
        assert_eq!(&palette.get(c, false, &mut assets, Some(&mut images)), h);
        assert_eq!(palette.burned_for(h).as_ref(), Some(&dead));
        let m = assets.get(h).unwrap();
        assert_eq!(m.metallic, 0.);
        assert_eq!(m.occlusion_texture, m.metallic_roughness_texture);
        let map = images.get(m.normal_map_texture.as_ref().unwrap()).unwrap();
        assert_eq!(map.texture_descriptor.mip_level_count, 7);
        assert_eq!(m.alpha_mode, AlphaMode::Opaque);
    }
    assert!(assets.get(&live[1]).unwrap().diffuse_transmission > 0.3);
    assert_eq!(assets.get(&dead).unwrap().emissive, LinearRgba::BLACK);
    assert_eq!(assets.len(), 6);
    assert_eq!(images.len(), 2);
}
