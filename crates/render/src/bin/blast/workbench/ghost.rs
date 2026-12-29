//! Cached translucent template meshes. Only transform, visibility and material
//! change under the mouse; neither the world nor the unit mesh is rebuilt.
use super::*;

#[derive(Component)]
pub enum Ghost {
    Unit(RangeUnitKind),
    UnitCopy(RangeUnitKind, usize),
    Block(usize),
    Shield(usize),
}
#[derive(Resource)]
pub struct Colours([Handle<StandardMaterial>; 2]);
#[derive(Resource, Default)]
pub struct Templates(
    pub Vec<(RangeUnitKind, std::sync::Arc<MeshBuf>)>,
    Vec<(RangeUnitKind, Vec3, Vec3)>,
    Vec<(RangeUnitKind,Handle<Mesh>)>,
);
impl Templates {
    pub fn mesh(&self,kind:RangeUnitKind)->Option<Handle<Mesh>> {self.2.iter().find(|(k,_)|*k==kind).map(|(_,mesh)|mesh.clone())}
    pub fn bounds(&self, kind: RangeUnitKind) -> (Vec3, Vec3) {
        self.1
            .iter()
            .find(|(k, _, _)| *k == kind)
            .map_or((Vec3::ZERO, Vec3::ZERO), |(_, lo, hi)| (*lo, *hi))
    }
}

#[cfg(test)]
fn template(body: &voxel::UnitBody) -> MeshBuf {
    placement_surface(body, None, None)
}

/// Placement, thumbnails and tactical cards use the same rest transforms as
/// the live model. Bounds and placement validation stay in simulation space.
fn placement_surface(
    body: &voxel::UnitBody,
    kind: Option<RangeUnitKind>,
    model: Option<&render::model::polygon::Pack>,
) -> MeshBuf {
    use render::model::polygon;
    let mut out = MeshBuf::default();
    let mut add = |b: &voxel::UnitBody, centre, pos: Vec3, rot: Quat, segment: Option<usize>| {
        let mut parts = std::array::from_fn(|_| MeshBuf::default());
        let mut pbr_buf = MeshBuf::default();
        let present = |[x,y,z]:[u8;3]| b.vol.get(x.into(),y.into(),z.into());
        if let Some(pack) = model {
            if pack.is_pbr() {
                pack.draw_pbr(
                    segment,
                    centre,
                    [1.; 3],
                    &mut pbr_buf,
                    &mut parts[look::Finish::Steel as usize],
                    present,
                    |_| 0.,
                    None,
                );
            } else {
                pack.draw(segment,centre,[1.;3],&mut parts,present,|_|0.,polygon::View::Mesh);
            }
        } else {
            render::model::body_to_mesh(
                b,[1.;3],1.,(0, usize::MAX),0.,centre,&mut parts,
            );
            if let Some(k) = kind {
                polygon::series::draw(k,b,segment,false,centre,[1.;3],&mut parts,present,|_|0.,None);
                if segment.is_none() && b.turret_y>0 && b.turret_y<b.vol.ny {
                    polygon::series::draw(k,b,segment,true,centre,[1.;3],&mut parts,present,|_|0.,None);
                }
            }
        }
        let scale = b.mm as f32 / voxel::unit::WORLD_MM as f32;
        for part in parts.into_iter().chain(std::iter::once(pbr_buf)) {
            if part.idx.is_empty() {
                continue;
            }
            let start = out.pos.len() as u32;
            out.idx.extend(part.idx.iter().map(|i| i + start));
            out.pos.extend(
                part.pos
                    .iter()
                    .map(|p| (pos + rot * (Vec3::from(*p) * scale)).to_array()),
            );
            out.nrm
                .extend(part.nrm.iter().map(|n| (rot * Vec3::from(*n)).to_array()));
        }
    };
    add(
        body,
        render::model::root_centre(body),
        Vec3::ZERO,
        Quat::IDENTITY,
        None,
    );
    let frames = render::model::segment_frames(body, 1.0 / voxel::unit::WORLD_MM as f32);
    for (i,(s, f)) in body.segments.iter().zip(frames).enumerate() {
        add(
            &s.body,
            render::model::pivot_centre(&s.attach),
            f.pos,
            f.rot,
            Some(i),
        );
    }
    out.col = vec![[1.0; 4]; out.pos.len()];
    out
}

/// The map may contain thousands of blocks while the cursor shows just
/// one group. Allocate on demand and release oversized selections.
#[derive(Resource)]
pub struct BlockPool {
    mesh: Handle<Mesh>,
    slots: Vec<Entity>,
}

impl BlockPool {
    fn resize(&mut self, commands: &mut Commands, colour: &Handle<StandardMaterial>, need: usize) {
        if self.slots.len() > need.saturating_mul(2).max(8) {
            for entity in self.slots.drain(need..) {
                commands.entity(entity).despawn();
            }
        }
        for i in self.slots.len()..need {
            let entity = commands.spawn((
                Mesh3d(self.mesh.clone()),
                MeshMaterial3d(colour.clone()),
                Transform::default(),
                Visibility::Hidden,
                RenderLayers::layer(1),
                Ghost::Block(i),
            )).id();
            self.slots.push(entity);
        }
    }
}

pub fn setup(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
) {
    let colours = Colours(
        [
            Color::srgba(0.16, 1.0, 0.32, 0.32),
            Color::srgba(1.0, 0.12, 0.08, 0.38),
        ]
        .map(|base_color| {
            materials.add(StandardMaterial {
                base_color,
                unlit: true,
                alpha_mode: AlphaMode::Blend,
                ..default()
            })
        }),
    );
    let mut templates = Templates::default();
    for kind in RangeUnitKind::ALL {
        let unit = sim_core::blast::RangeUnit::of_kind(kind, [0; 3]);
        let model = unit.authored_template().and_then(render::model::polygon::bound);
        let geometry = std::sync::Arc::new(placement_surface(&unit.body,Some(kind),model));
        let handle = meshes.add(mesh(&geometry));
        templates.2.push((kind,handle.clone()));
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = Vec3::splat(f32::NEG_INFINITY);
        for p in &geometry.pos {
            lo = lo.min(Vec3::from(*p));
            hi = hi.max(Vec3::from(*p));
        }
        templates.1.push((kind, lo, hi));
        templates.0.push((kind, geometry));
        for slot in 0..4 {
            commands.spawn((
                Mesh3d(handle.clone()),
                MeshMaterial3d(colours.0[0].clone()),
                Transform::default(),
                Visibility::Hidden,
                RenderLayers::layer(1),
                if slot == 0 {
                    Ghost::Unit(kind)
                } else {
                    Ghost::UnitCopy(kind, slot)
                },
            ));
        }
    }
    commands.insert_resource(templates);
    commands.insert_resource(BlockPool {
        mesh: meshes.add(Cuboid::new(1.0, 1.0, 1.0)),
        slots: Vec::new(),
    });
    let sphere = meshes.add(Sphere::new(1.0));
    for i in 0..4 {
        commands.spawn((
            Mesh3d(sphere.clone()),
            MeshMaterial3d(colours.0[0].clone()),
            Transform::default(),
            Visibility::Hidden,
            RenderLayers::layer(1),
            Ghost::Shield(i),
        ));
    }
    commands.insert_resource(colours);
    #[cfg(feature = "foundry")]
    {
        let _ = render::model::polygon::foundry::release_staged_pbr_ktx2();
    }
}

pub fn update(
    mut commands: Commands,
    mut pool: Option<ResMut<BlockPool>>,
    edit: Res<Workshop>,
    laboratory: Option<Res<laboratory::Laboratory>>,
    colours: Option<Res<Colours>>,
    catalog: Option<Res<construction::Catalog>>,
    mut ghosts: Query<(
        &Ghost,
        &mut Transform,
        &mut Visibility,
        &mut MeshMaterial3d<StandardMaterial>,
    )>,
) {
    let Some(colours) = colours else { return };
    let preview = edit
        .preview
        .as_ref()
        .filter(|_| edit.editing && edit.hover.is_some());
    let blocks = preview
        .and_then(|p| match p.selected {
            Selection::Block(i) => Some(if edit.tool == Tool::Select {
                group(edit.layout.as_ref().unwrap(), i)
            } else {
                vec![i]
            }),
            _ => None,
        })
        .unwrap_or_default();
    if let Some(pool) = pool.as_deref_mut() {
        let need = laboratory.as_ref().filter(|l| l.active())
            .map_or(blocks.len(), |l| l.preview_blocks());
        if need > pool.slots.len() || pool.slots.len() > need.saturating_mul(2).max(8) {
            pool.resize(&mut commands, &colours.0[0], need);
        }
    }
    for (ghost, mut transform, mut visible, mut material) in &mut ghosts {
        if let Some(lab) = laboratory.as_ref().filter(|l| l.active()) {
            if let Some((pose, invalid)) = lab.ghost_pose(ghost) {
                if *transform != pose {
                    *transform = pose;
                }
                let colour = &colours.0[usize::from(invalid)];
                if material.0 != *colour {
                    material.0 = colour.clone();
                }
                if *visible != Visibility::Visible {
                    *visible = Visibility::Visible;
                }
            } else if *visible != Visibility::Hidden {
                *visible = Visibility::Hidden;
            }
            continue;
        }
        if catalog.as_ref().is_some_and(|c| c.placing()) {
            let pose = match ghost { Ghost::Unit(kind) => catalog.as_ref().and_then(|c| c.ghost(*kind)), _ => None };
            if let Some((pose, invalid)) = pose {
                *transform = pose;
                material.0 = colours.0[usize::from(invalid)].clone();
                *visible = Visibility::Visible;
            } else { *visible = Visibility::Hidden; }
            continue;
        }
        let Some(p) = preview else {
            if *visible != Visibility::Hidden {
                *visible = Visibility::Hidden;
            }
            continue;
        };
        let pose = match (ghost, p.selected) {
            (Ghost::Unit(kind), Selection::Unit(i)) if *kind == p.next.units[i].kind => Some(
                Transform::from_translation(Vec3::from(p.next.units[i].at.map(|v| v as f32)))
                    .with_rotation(Quat::from_rotation_y(
                        -(p.next.unit_yaw(i) as f32) * std::f32::consts::FRAC_PI_2,
                    )),
            ),
            (Ghost::Block(slot), Selection::Block(_)) => blocks.get(*slot).map(|i| {
                let b = &p.next.blocks[*i];
                let lo = Vec3::from(b.min.map(|v| v as f32));
                let hi = Vec3::from(b.max.map(|v| v as f32));
                Transform::from_translation((lo + hi) * 0.5).with_scale(hi - lo)
            }),
            _ => None,
        };
        if let Some(pose) = pose {
            if *transform != pose {
                *transform = pose;
            }
            let colour = &colours.0[usize::from(p.issue.is_some())];
            if &material.0 != colour {
                *material = MeshMaterial3d(colour.clone());
            }
            if *visible != Visibility::Visible {
                *visible = Visibility::Visible;
            }
        } else if *visible != Visibility::Hidden {
            *visible = Visibility::Hidden;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ghost_pool_tracks_the_selected_group_instead_of_the_whole_map() {
        let mut app = App::new();
        let mut pool = BlockPool { mesh: Handle::default(), slots: Vec::new() };
        let mut resize = |need| {
            pool.resize(&mut app.world_mut().commands(), &Handle::default(), need);
            app.world_mut().flush();
            let world = app.world_mut();
            let mut ids: Vec<_> = world.query::<&Ghost>().iter(world).map(|g| match g {
                Ghost::Block(i) => *i,
                _ => unreachable!(),
            }).collect();
            ids.sort_unstable();
            assert_eq!(ids, (0..pool.slots.len()).collect::<Vec<_>>());
            ids.len()
        };
        assert_eq!(resize(0), 0);
        assert_eq!(resize(1), 1);
        assert_eq!(resize(72), 72);
        assert_eq!(resize(64), 72);
        assert_eq!(resize(2), 2);
        assert_eq!(resize(0), 2);
    }

    #[test]
    fn ghost_follows_checked_colour_and_hides_outside_placement() {
        let layout =
            RangeLayout::from_ron(include_str!("../../../../../../data/range-cover.ron")).unwrap();
        let mut edit = Workshop::new(Some(layout), true);
        edit.tool = Tool::Strider;
        edit.hover = Some([448, 16, 384]);
        edit.preview([448, 16, 384], 60);
        let mut materials = Assets::<StandardMaterial>::default();
        let green = materials.add(StandardMaterial::default());
        let red = materials.add(StandardMaterial::default());
        let mut app = App::new();
        app.insert_resource(edit)
            .insert_resource(Colours([green.clone(), red.clone()]))
            .add_systems(Update, update);
        let entity = app
            .world_mut()
            .spawn((
                Ghost::Unit(RangeUnitKind::Strider),
                Transform::default(),
                Visibility::Hidden,
                MeshMaterial3d(green.clone()),
            ))
            .id();
        app.update();
        assert_eq!(
            app.world().get::<Visibility>(entity),
            Some(&Visibility::Visible)
        );
        assert_eq!(
            app.world().get::<Transform>(entity).unwrap().translation,
            Vec3::new(448.0, 16.0, 384.0)
        );
        assert_eq!(
            app.world()
                .get::<MeshMaterial3d<StandardMaterial>>(entity)
                .unwrap()
                .0,
            green
        );
        app.world_mut()
            .resource_mut::<Workshop>()
            .preview([400, 16, 336], 60);
        app.update();
        assert_eq!(
            app.world()
                .get::<MeshMaterial3d<StandardMaterial>>(entity)
                .unwrap()
                .0,
            red
        );
        app.world_mut().resource_mut::<Workshop>().hover = None;
        app.update();
        assert_eq!(
            app.world().get::<Visibility>(entity),
            Some(&Visibility::Hidden)
        );
    }
    #[test]
    fn template_preview_keeps_root_and_articulated_geometry() {
        for body in [voxel::unit::tank(), voxel::unit::strider()] {
            let mut root_body = body.clone();
            root_body.segments.clear();
            let root = template(&root_body);
            let full = template(&body);
            assert!(full.idx.len() > root.idx.len());
            assert_eq!(full.pos.len(), full.nrm.len());
            assert_eq!(full.pos.len(), full.col.len());
            assert!(full.idx.iter().all(|i| (*i as usize) < full.pos.len()));
            assert!(full.pos.iter().flatten().all(|v| v.is_finite()));
        }
    }

    #[cfg(feature = "foundry")]
    #[test]
    fn fleet_ghost_and_card_use_the_full_rigid_shell() {
        for kind in RangeUnitKind::ALL.into_iter().filter(|k| k.fleet_tank()) {
            let unit = sim_core::blast::RangeUnit::of_kind(kind, [0; 3]);
            let pack = render::model::polygon::bound(unit.authored_template().unwrap()).unwrap();
            let ghost = placement_surface(&unit.body, Some(kind), Some(pack));
            assert!(!ghost.idx.is_empty(), "{kind:?}");
            assert_eq!(ghost.pos.len(), ghost.nrm.len());
            assert!(ghost.pos.iter().flatten().all(|v| v.is_finite()));
            assert!(ghost.idx.iter().all(|&i| (i as usize) < ghost.pos.len()));
        }
    }

    #[test]
    fn placement_surface_emits_geometry_for_vxm2_pbr_pack() {
        // Minimal valid 16x16 QOI blob (1 RGBA pixel + 255 RUN pixels).
        let mut qoi_blob = Vec::new();
        qoi_blob.extend_from_slice(b"qoif");
        qoi_blob.extend_from_slice(&16u32.to_be_bytes());
        qoi_blob.extend_from_slice(&16u32.to_be_bytes());
        qoi_blob.extend_from_slice(&[4, 0, 0xFF, 160, 170, 180, 255]);
        qoi_blob.extend_from_slice(&[0xC0 | 61; 4]);
        qoi_blob.push(0xC0 | 6);
        qoi_blob.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);

        // Minimal 1-frame 2x2x1 VXM2 pack with 2 indexed triangles.
        let mut raw = Vec::new();
        raw.extend_from_slice(b"VXM2");
        raw.extend_from_slice(&[1, 0]); // version, flags
        raw.extend_from_slice(&200u16.to_le_bytes()); // mm
        raw.extend_from_slice(&[0, 1]); // turret_y=0, frame_count=1
        raw.extend_from_slice(&0.0f32.to_le_bytes()); // emissive_strength
        raw.extend_from_slice(&1.0f32.to_le_bytes()); // roughness_scale
        raw.extend_from_slice(&1.0f32.to_le_bytes()); // metallic_scale
        raw.push(4);
        raw.extend_from_slice(b"Test");
        raw.push(4);
        raw.extend_from_slice(b"TST1");
        // albedo required, other 3 optional (len=0)
        raw.extend_from_slice(&(qoi_blob.len() as u32).to_le_bytes());
        raw.extend_from_slice(&qoi_blob);
        for _ in 0..3 {
            raw.extend_from_slice(&0u32.to_le_bytes());
        }
        // Frame 0: 2x2x1, 4 cells
        raw.extend_from_slice(&[2u8, 2, 1]);
        raw.extend_from_slice(&4u16.to_le_bytes());
        for i in 0..4u32 {
            raw.extend_from_slice(&i.to_le_bytes());
            raw.push((1u8 << 4) | 1u8);
        }
        // 4 vertices
        raw.extend_from_slice(&4u32.to_le_bytes());
        for (pos, uv) in [
            ([0.0f32, 1.0, 0.0], [0.0f32, 0.0]),
            ([0.0, 0.0, 0.0], [1.0, 0.0]),
            ([1.0, 1.0, 0.0], [1.0, 1.0]),
            ([0.0, 2.0, 0.0], [0.0, 1.0]),
        ] {
            for f in pos { raw.extend_from_slice(&f.to_le_bytes()); }
            for f in [0.0f32, 0.0, 1.0] { raw.extend_from_slice(&f.to_le_bytes()); }
            for f in uv { raw.extend_from_slice(&f.to_le_bytes()); }
            for f in [1.0f32, 0.0, 0.0, 1.0] { raw.extend_from_slice(&f.to_le_bytes()); }
        }
        // 2 triangles
        raw.extend_from_slice(&2u32.to_le_bytes());
        for (v, owner) in [([0u32, 1, 2], 0u16), ([0u32, 2, 3], 2u16)] {
            for vi in v { raw.extend_from_slice(&vi.to_le_bytes()); }
            raw.extend_from_slice(&owner.to_le_bytes());
            raw.extend_from_slice(&[0u8, 0u8]);
        }

        let pack = render::model::polygon::Pack::parse(raw.into_boxed_slice())
            .expect("valid VXM2 pack");
        assert!(pack.is_pbr());

        let mut body = voxel::UnitBody::new_scaled(2, 2, 1, 1, 200);
        for y in 0..2 {
            for x in 0..2 {
                body.vol.set(x, y, 0, true);
            }
        }
        let surface = placement_surface(&body, None, Some(&pack));
        assert_eq!(surface.idx.len(), 6, "ghost must emit VXM2 PBR triangles");
        assert_eq!(surface.pos.len(), 4, "ghost must preserve indexed VXM2 vertices");
        assert_eq!(surface.pos.len(), surface.nrm.len());
        assert_eq!(surface.pos.len(), surface.col.len());
    }

    #[cfg(feature = "foundry")]
    #[test]
    fn ghost_setup_releases_staged_pbr_ktx2_leaving_zero_resident_bytes() {
        let mut app = App::new();
        app.init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .add_systems(
                Startup,
                |mut commands: Commands,
                 mut meshes: ResMut<Assets<Mesh>>,
                 mut materials: ResMut<Assets<StandardMaterial>>| {
                    setup(&mut commands, &mut meshes, &mut materials);
                },
            );
        app.update();
        assert_eq!(render::model::polygon::foundry::staged_pbr_ktx2_bytes(), 0);
        assert_eq!(
            render::model::polygon::foundry::permanent_pack_ktx2_bytes(),
            0
        );
    }
}
