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
    for shelf in &shelves {
        let lo = shelf.outline.iter().copied().fold(f32::INFINITY, f32::min);
        let hi = shelf.outline.iter().copied().fold(0f32, f32::max);
        assert!(lo >= 0.72 && hi <= 1.42 && hi - lo > 0.03);
        let pi = std::f32::consts::PI;
        assert!((shelf.reach(-pi) - shelf.reach(pi)).abs() < 1e-5);
    }
}

fn check_faces(shell: &Shell, body: &UnitBody) {
    for v in &shell.knots {
        assert!(v.point.distance(v.origin) <= 0.4451);
        assert!(v.tint.is_finite() && v.tint.min_element() >= 0. && v.tint.max_element() <= 1.);
        if v.origin.y == 0. {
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
        if f.wound {
            // A face stays inside the convex hull of its unique live owner.
            // Check every moved corner, including shared lips and concavities.
            for p in [a, b, c, d] {
                let inside = p - owner.as_vec3();
                assert!(inside.min_element() >= 0. && inside.max_element() <= 1.);
            }
        }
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
        let thin = c == GILL || c == LIP;
        assert_eq!(transmitted(Surface::Finish(c)), thin);
        assert_eq!(m.thickness > 0., thin);
        assert!(m.thickness * (voxel::unit::WORLD_MM as f32) < 200.);
        assert_eq!(m.occlusion_texture, m.metallic_roughness_texture);
        let map = images.get(m.normal_map_texture.as_ref().unwrap()).unwrap();
        assert_eq!(map.texture_descriptor.mip_level_count, 8);
        assert_eq!(map.texture_descriptor.size.width, 128);
        assert!((0.60..=0.96).contains(&m.perceptual_roughness));
        assert_eq!(m.alpha_mode, AlphaMode::Opaque);
    }
    assert!(assets.get(&live[1]).unwrap().diffuse_transmission > 0.3);
    let cap = assets.get(&live[0]).unwrap();
    let stem = assets.get(&live[2]).unwrap();
    let lip = assets.get(&live[3]).unwrap();
    assert!(lip.perceptual_roughness < cap.perceptual_roughness);
    assert!(stem.perceptual_roughness > cap.perceptual_roughness);
    assert!(lip.emissive.red < 0.02);
    assert_eq!(assets.get(&dead).unwrap().emissive, LinearRgba::BLACK);
    assert!(!transmitted(Surface::Cut));
    assert_eq!(assets.get(&dead).unwrap().diffuse_transmission, 0.);
    assert_eq!(assets.len(), 6);
    assert_eq!(images.len(), 2);
}

#[test]
fn polypore_winding_guard_handles_an_inverted_diagonal_inside_the_shift_limit() {
    // Both triangles keep their voxel. A shift of 0.43 is already enough
    // to turn one triangle inside out when three corners move independently.
    let base = Vec3::splat(5.);
    let shift = Vec3::new(0.304, -0.304, 0.);
    let mut shell = Shell::default();
    for (offset, delta) in [
        (Vec3::ZERO, shift),
        (Vec3::X, -shift),
        (Vec3::X + Vec3::Y, shift),
        (Vec3::Y, Vec3::ZERO),
    ] {
        let origin = base + offset;
        shell.knots.push(Knot { origin, point: origin + delta, ..default() });
    }
    shell.faces.push(Face {
        corners: [0, 1, 2, 3], normal: Vec3::Z, wound: false, core: false,
    });
    let areas = |s: &Shell| {
        let [a, b, c, d] = s.faces[0].corners.map(|i| s.knots[i].point);
        [(b - a).cross(c - a).z, (c - a).cross(d - a).z]
    };
    assert!(areas(&shell)[0] < 0.);
    shell.protect_faces();
    assert!(areas(&shell).into_iter().all(|area| area > 0.035));
    assert_eq!(shell.knots[3].point, shell.knots[3].origin);
}

#[test]
fn polypore_nap_wraps_and_has_no_repeated_quadrants() {
    let mut differences = 0.;
    for i in 0..64 {
        let p = Vec2::new(i as f32 * 0.015625 - 0.4, -0.37);
        let (a, ao, rough) = nap(p);
        assert!((0.60..=1.).contains(&ao) && (0.71..=1.).contains(&rough));
        for shift in [Vec2::X, -Vec2::Y, Vec2::ONE] {
            let (b, r, g) = nap(p + shift);
            assert!((a - b).abs() + (ao - r).abs() + (rough - g).abs() < 0.0003);
        }
        differences += (a - nap(p + Vec2::X * 0.5).0).abs();
    }
    assert!(differences > 1.);
    let maps = pores();
    for map in &maps {
        assert_eq!(map.mips, 8);
        assert_eq!(map.rgba.len(), 4 * (128 * 128 * 4 - 1) / 3);
    }
    assert!(maps[0].rgba.chunks_exact(4).all(|pixel| pixel[2] > 210));
    assert!(maps[1].rgba.chunks_exact(4).all(|pixel| pixel[2] == 0));
}

#[test]
fn polypore_dry_centre_cool_band_and_pale_front_survive_distance() {
    let luma = |v: Vec3| v.dot(Vec3::new(0.2126, 0.7152, 0.0722));
    let shade = growth_band(0.78);
    let honey = growth_band(0.665);
    let rim = growth_band(1.03);
    assert!(shade.z > shade.x && honey.x > 4. * honey.z);
    assert!(luma(honey) > 3. * luma(shade) && luma(rim) > luma(honey));
    let mut base = 0.;
    let mut upper = 0.;
    for y in [0., 18.] {
        for i in 0..32 {
            let (s, c) = (std::f32::consts::TAU * i as f32 / 32.).sin_cos();
            let p = Vec3::new(9. * c, y, 9. * s);
            let mut knot = Knot { point: p, origin: p, pigment: Vec3::X, ..default() };
            knot.dress(&[], Vec3::ONE, Vec3::ZERO);
            if y == 0. { base += luma(knot.tint); } else { upper += luma(knot.tint); }
        }
    }
    assert!(upper > base * 1.7 && base > 0.);
}


#[test]
fn polypore_fracture_never_creeps_into_missing_material() {
    // Every 2x2x2 neighbourhood including opposing cuts and loose chips.
    let q = IVec3::splat(3);
    for mask in 1u16..255 {
        let owns = |p: IVec3| {
            let c = q - p;
            mask & (1 << (c.x + c.y * 2 + c.z * 4)) != 0
        };
        let mut knot = Knot { cut: true, point: q.as_vec3(), origin: q.as_vec3(), ..default() };
        knot.fray(&owns);
        assert!(knot.point.distance(knot.origin) < 0.445);
        for i in 0..8 {
            let owner = q - IVec3::new(i & 1, (i >> 1) & 1, i >> 2);
            if owns(owner) {
                let d = knot.point - owner.as_vec3();
                assert!(d.min_element() >= 0. && d.max_element() <= 1., "{mask} {d:?}");
            }
        }
    }
}

#[test]
fn polypore_loose_chips_share_tissue_frame_and_exposed_faces_with_wreck() {
    use sim_core::{
        burst::chunk::{Chunk, Shape},
        damage::{Frame, V3},
    };
    let unit = fixture();
    let template = &unit.body;
    let growth = Growth::default();
    let pitch = f32::from(template.mm) / voxel::unit::WORLD_MM as f32;
    // Two actual overhang fragments, retained as a sparse list and a full
    // detached body. Check a non-axis-aligned physical frame as well.
    for chips in [vec![[10u8, 15, 26]], vec![[8, 16, 26], [9, 16, 26], [10, 16, 26]]] {
        let mut body = template.clone();
        body.vol.cols.fill(0);
        let mut shape = Shape::default();
        for &c in &chips {
            let [x,y,z] = c.map(usize::from);
            assert!(template.vol.get(x,y,z));
            assert_eq!(template.finish_at(x, y, z), if x == 8 { FINISH_SMOKED } else { FINISH_ENERGY });
            body.vol.set(x,y,z,true);
            shape.add(c,0);
        }
        let frame = Frame::new(template, V3::ZERO, 731, V3::UP);
        let chip = Chunk::new(0,1,chips.clone(),[frame;2],shape.clone());
        let wreck = Chunk::from_body(0,1,Arc::new(body),[frame;2],shape);
        let draw = |c| growth.detached(template,c,[1.;3],&unit.config);
        let surfaces = draw(&chip);
        let other = draw(&wreck);
        assert_eq!(surfaces.len(),other.len());
        let (basis, offset) = render::model::section_frames(&chip)[0];
        assert_eq!((basis, offset), render::model::section_frames(&wreck)[0]);
        let mut count = 0;
        let mut scar_indices = 0;
        let mut curved = false;
        for ((k,b),(other_key,w)) in surfaces.iter().zip(&other) {
            assert_eq!(k, other_key);
            let &Surface::Finish(ch) = k else { panic!("wrong surface") };
            assert!(CHANNELS.contains(&ch));
            assert_eq!(b.pos,w.pos);
            assert_eq!(b.idx,w.idx);
            assert_eq!(b.col,w.col);
            assert_eq!(b.nrm, w.nrm);
            assert_eq!(b.tan, w.tan);
            assert_eq!(b.uv, w.uv);
            assert_eq!(b.pos.len(), b.nrm.len());
            assert_eq!(b.pos.len(), b.tan.len());
            count += b.idx.len();
            if ch == SCAR {
                scar_indices += b.idx.len();
            }
            for ((&p,&n),&t) in b.pos.iter().zip(&b.nrm).zip(&b.tan) {
                let at = basis.transpose() * Vec3::from(p) / pitch;
                assert!(at.x.abs() < 0.5 * chips.len() as f32 + 0.45);
                assert!(at.y.abs().max(at.z.abs()) < 0.95);
                let normal = basis.transpose() * Vec3::from(n);
                assert!((normal.length()-1.).abs() < 0.001);
                let tangent = basis.transpose() * Vec3::new(t[0], t[1], t[2]);
                assert!((tangent.length() - 1.).abs() < 0.001);
                assert!(normal.dot(tangent).abs() < 0.001);
                assert_eq!(t[3].abs(), 1.);
                if ch == SCAR {
                    curved |= normal.abs().max_element() < 0.98;
                    if chips.len() == 1 {
                        // The only lost neighbour was above this cell.
                        // Each real corner must roll towards its own side,
                        // not share a single tilted normal across the face.
                        assert!(at.y > 0. && at.y < 0.5 && normal.y > 0.);
                        assert!(at.x * normal.x + at.z * normal.z > 0.035);
                    }
                }
            }
        }
        assert_eq!(scar_indices, if chips.len() == 1 { 6 } else { 54 });
        assert!(curved, "no curved scar in {chips:?}");
        assert_eq!(count,(4*chips.len()+2)*6);
    }
}

#[test]
fn polypore_chip_lip_keeps_its_local_rind_on_all_six_sides() {
    // A minimal two-cell bridge. Only the centre remains after the cut.
    // No shelves, finish selection or frame transform can hide the error.
    let c = IVec3::splat(2);
    for direction in SIDES {
        let mut template = UnitBody::new_scaled(5, 5, 5, 1, 200);
        for cell in [c, c + direction] {
            let [x, y, z] = cell.to_array().map(|v| v as usize);
            template.set(x, y, z, Part::Armour);
        }
        let mut shell = Shell::from_cells(
            &template,
            std::iter::once([2, 2, 2]),
            c,
            IVec3::ONE,
            |p| p == c,
            |_| 0.,
        );
        shell.sculpt(&[], Vec3::ONE, Vec3::ZERO);
        assert_eq!(shell.faces.iter().filter(|f| f.wound).count(), 1);
        let cut = shell.faces.iter().find(|f| f.wound).unwrap();
        let axis = direction.as_vec3();
        assert_eq!(cut.normal, axis);
        let centre = c.as_vec3() + Vec3::splat(0.5);
        for i in cut.corners {
            let v = &shell.knots[i];
            let d = v.point - centre;
            let outward = d - axis * d.dot(axis);
            let normal = v.scar_normal(axis);
            assert!(d.abs().max_element() < 0.5);
            assert!(d.dot(axis) > 0.);
            assert!((normal.length() - 1.).abs() < 1e-4);
            assert!(normal.dot(axis) > 0.);
            assert!(normal.dot(outward) > 0.035, "{direction:?} {normal:?} {d:?}");
        }
    }
}

#[test]
fn polypore_cut_shares_pigment_and_keeps_outward_triangles_at_both_diagonals() {
    use std::collections::HashMap;
    let mut unit = fixture();
    let original = unit.body.clone();
    // A rounded bite crossing root, stem and underside, away from the core.
    for [x, y, z] in cells(&original) {
        let p = Vec3::new(x as f32, y as f32, z as f32);
        if p.distance_squared(Vec3::new(24., 7., 12.)) < 64. {
            unit.body.remove(x, y, z);
        }
    }
    let mut shell = Shell::extract(&unit, &original);
    shell.sculpt(&Shelf::discover(&original), Vec3::ONE, foot(&original));
    check_faces(&shell, &unit.body);
    let mut alternate = 0;
    let mut total = 0;
    let mut smooth = 0;
    for face in &shell.faces {
        let [a, b, c, d] = face.corners.map(|i| shell.knots[i].point);
        if face.use_bd(&shell.knots) {
            assert!((c - b).cross(d - b).dot(face.normal) > 0.035);
            assert!((d - b).cross(a - b).dot(face.normal) > 0.035);
            alternate += 1;
        }
        if face.wound {
            for i in face.corners {
                let v = &shell.knots[i];
                let n = v.scar_normal(face.normal);
                assert!(n.is_finite() && (n.length() - 1.).abs() < 1e-4);
                assert!(n.dot(face.normal) > 0.);
                if n == v.fracture {
                    smooth += 1;
                }
                total += 1;
            }
        }
    }
    let budget = shell.faces.len();
    assert!(alternate > budget/8 && alternate < budget);
    assert!(total > 128 && smooth > total/2);
    let buffers = shell.split(&unit.body);
    assert_eq!(buffers.iter().map(|b| b.idx.len()).sum::<usize>(), 6*budget);
    let mut rind = HashMap::new();
    for b in &buffers[..4] {
        for (p, c) in b.pos.iter().zip(&b.col) {
            rind.insert(p.map(f32::to_bits), *c);
        }
    }
    let mut welded = 0;
    for (i, p) in buffers[4].pos.iter().enumerate() {
        let tangent = Vec3::from_slice(&buffers[4].tan[i][..3]);
        let normal = Vec3::from(buffers[4].nrm[i]);
        assert!(tangent.dot(normal).abs() < 0.001);
        if let Some(c) = rind.get(&p.map(f32::to_bits)) {
            assert_eq!(*c, buffers[4].col[i]);
            welded += 1;
        }
    }
    assert!(welded > 16);
}

#[test]
fn polypore_detail_tracks_the_recess_in_the_same_two_tiles() {
    let maps = pores();
    let base = 128 * 128 * 4;
    let mut cavities = 0;
    let mut crests = 0;
    let mut relief = 0;
    for (n, orm) in maps[0].rgba[..base].chunks_exact(4)
        .zip(maps[1].rgba[..base].chunks_exact(4))
    {
        assert!(orm[0] >= 154 && orm[1] >= 182);
        if orm[0] < 181 {
            cavities += 1;
        }
        if orm[0] > 239 {
            crests += 1;
        }
        if n[2] < 248 {
            relief += 1;
        }
    }
    assert!(cavities > 64 && crests > 256 && relief > 256);
}

#[test]
fn polypore_margin_distinguishes_inward_stem_from_exposed_shelf() {
    for r in [0.96, 1.] {
        assert_eq!(Shelf::attachment(r, 0., -1.), 0.);
        assert_eq!(Shelf::attachment(r, 0., 1.), 1.);
        assert_eq!(Shelf::attachment(r, 1., 1.), 0.);
    }
    assert_eq!(Shelf::attachment(1.26, 0., 1.), 0.);
    assert_eq!(Shelf::attachment(0., 0., 0.), 1.);
    assert_eq!(Shelf::attachment(0.42, 0.91, -1.), 1.);
    for i in 0..100 {
        let r = i as f32 / 64.;
        let front = Shelf::attachment(r, 0., 1.);
        let back = Shelf::attachment(r, 0., -1.);
        assert!(0. <= back && back <= front && front <= 1.);
    }
}

#[test]
fn polypore_rim_assignment_follows_a_rotated_asymmetric_contact() {
    let shelf = Shelf {
        centre: Vec3::splat(40.),
        radius: Vec3::new(12., 6., 8.),
        outline: [1.; SECTORS],
    };
    let shelves = [shelf];
    let weight = |normal: Vec3| {
        let p = shelves[0].centre + Vec3::Z * shelves[0].radius.z;
        let mut knot = Knot { point: p, origin: p, normal, pigment: Vec3::X, ..default() };
        knot.dress(&shelves, Vec3::ONE, Vec3::ZERO);
        assert!(knot.point.distance(p) <= 0.4451 && knot.tint.is_finite());
        knot.weight
    };
    assert_eq!(weight(-Vec3::Z), Vec3::ZERO);
    assert!(weight(Vec3::Z).z > 0.47);
}

#[test]
fn polypore_triangle_fans_limit_stairs_after_growth_bands() {
    let unit = fixture();
    let body = &unit.body;
    let mut skin = Shell::extract(&unit, body);
    skin.sculpt(&Shelf::discover(body), Vec3::ONE, foot(body));
    check_faces(&skin, body);

    // Use emitted diagonals and geometric normals. Interpolated lighting
    // cannot improve this score. Exclude edges shared by three or more faces.
    let mut edges = BTreeMap::<(usize, usize), Vec<Vec3>>::new();
    for [i, j, k] in skin.skin_triangles() {
        let [a, b, c] = [i, j, k].map(|id| skin.knots[id].point);
        let normal = (b - a).cross(c - a).normalize();
        for (x, y) in [(i, j), (j, k), (k, i)] {
            edges.entry((x.min(y), x.max(y))).or_default().push(normal);
        }
    }
    let (mut sampled, mut sharp) = (0usize, 0usize);
    for adjacent in edges.values() {
        if let [a, b] = adjacent.as_slice() {
            sampled += 1;
            sharp += usize::from(a.dot(*b) < 0.5);
        }
    }
    eprintln!("Studio Polypore: {sharp}/{sampled} free triangle joins over 60 degrees");
    assert!(sampled > 36_000, "the score must include the full intact rind");
    assert!(sharp * 1000 < sampled * 35, "{sharp} sharp joins among {sampled}");
}

#[test]
fn polypore_fairing_pins_cuts_supports_and_dents() {
    let mut unit = fixture();
    let pristine = unit.body.clone();
    for y in 0..usize::from(unit.body.vol.ny) {
        unit.body.remove(15, y, 29);
    }
    let cell = cells(&unit.body).max_by_key(|p| p[1]).unwrap();
    unit.dents.insert(cell.map(|x| x as u8), 1);
    let mut skin = Shell::extract(&unit, &pristine);
    skin.sculpt(&Shelf::discover(&pristine), Vec3::ONE, foot(&pristine));
    assert!(skin.knots.iter().any(|v| v.cut));
    assert!(skin.knots.iter().any(|v| v.dent > 0.));
    assert!(skin.knots.iter().any(|v| v.origin.y == 0.));

    // Isolate one additional solver step, including the shared scratch
    // lifetime of the original cut fans. Anchors are bit-exact.
    let before: Vec<_> = skin.knots.iter().map(|v| v.point).collect();
    let mut fans = vec![Vec3::ZERO; before.len()];
    let mut motion = vec![Vec3::X; before.len()];
    skin.fair_skin(&mut fans, &mut motion);
    let mut moved = 0;
    for (i, v) in skin.knots.iter().enumerate() {
        if v.cut || v.origin.y == 0. || v.dent > 0. {
            assert_eq!(v.point, before[i]);
        }
        if v.cut {
            assert_eq!(motion[i], Vec3::X);
        }
        assert!(v.point.distance(before[i]) <= 0.0801);
        if v.point.distance(before[i]) > 0.001 {
            moved += 1;
        }
    }
    assert!(moved > 100);
    skin.protect_faces();
    check_faces(&skin, &unit.body);
}
