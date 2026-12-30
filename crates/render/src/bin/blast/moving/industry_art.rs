use super::*;
use modding::range_frontier::Faction;

pub(in super::super) struct Art {
    cutter: Handle<Mesh>,
    mill: Handle<Mesh>,
    yoke: Handle<Mesh>,
    bed: Handle<Mesh>,
    housing: Handle<Mesh>,
    vane: Handle<Mesh>,
    coil: Handle<Mesh>,
    hot: Handle<StandardMaterial>,
}

fn block(size: [f32; 3], at: [f32; 3], finish: Finish) -> Mesh {
    panel(size.into(), at.into(), finish)
}

// The underside is a bearing, not a cargo unit. A pair of transverse
// nacelles leaves the toothed cutter visible between the skids.
fn cutter() -> Mesh {
    let mut body = block([18., 9., 14.], [0., 3., 0.], Finish::Slate);
    join(
        &mut body,
        block([12., 4., 10.], [0., 9., 0.], Finish::Enamel),
    );
    join(&mut body, block([32., 4., 7.], [0., 4., 0.], Finish::Steel));
    for side in [-1., 1.] {
        let x = side * 15.;
        join(&mut body, block([8., 7., 24.], [x, 4., 0.], Finish::Ivory));
        join(&mut body, block([6., 1.5, 11.], [x, 8., 0.], Finish::Gun));
        for z in [-8., 8.] {
            join(&mut body, block([6., 3., 6.], [x, -1., z], Finish::Gun));
        }
    }
    body
}

fn mill() -> Mesh {
    let mut drum = block([10., 12., 10.], [0., 6., 0.], Finish::Steel);
    for i in 0..6 {
        let angle = i as f32 * std::f32::consts::TAU / 6.;
        join(
            &mut drum,
            block(
                [6., 6., 5.],
                [7., 3., 0.],
                if i % 2 == 0 {
                    Finish::Gun
                } else {
                    Finish::Copper
                },
            )
            .rotated_by(Quat::from_rotation_y(angle)),
        );
    }
    drum
}

// A sliding press straddles two guideways clear of the roof landing pads.
fn press() -> (Mesh, Mesh) {
    let mut bed = block([120., 3., 48.], [0., 1., 0.], Finish::Gun);
    let mut yoke = block([18., 10., 55.], [0., 27., 0.], Finish::Enamel);
    join(
        &mut yoke,
        block([12., 17., 16.], [0., 14., 0.], Finish::Steel),
    );
    join(
        &mut yoke,
        block([16., 6., 20.], [0., 9., 0.], Finish::Slate),
    );
    for side in [-1., 1.] {
        let z = side * 21.;
        join(&mut bed, block([120., 5., 6.], [0., 4., z], Finish::Alloy));
        join(
            &mut yoke,
            block([12., 18., 8.], [0., 15., z], Finish::Slate),
        );
        join(&mut yoke, block([24., 5., 10.], [0., 9., z], Finish::Ivory));
        join(
            &mut yoke,
            block([10., 3., 12.], [0., 33., z * 0.66], Finish::Gun),
        );
    }
    for x in -3..=3 {
        join(
            &mut bed,
            block([9., 3., 27.], [x as f32 * 16., 4., 0.], Finish::Steel),
        );
    }
    (bed, yoke)
}

// Paired banks expose a short section of copper heat exchanger between
// ceramic shell halves. Only the recessed core gets an emissive material.
fn coupler() -> (Mesh, Mesh, Mesh) {
    let mut housing = block([90., 10., 48.], [0., 4., 0.], Finish::Gun);
    let mut vane = block([73., 5., 20.], [0., 0., -10.], Finish::Ivory);
    let mut coil = block([66., 2., 13.], [0., 10., 0.], Finish::Copper);
    for side in [-1., 1.] {
        join(
            &mut housing,
            block([9., 17., 42.], [side * 42., 8., 0.], Finish::Smoked),
        );
        join(
            &mut housing,
            block([76., 15., 6.], [0., 7., side * 21.], Finish::Steel),
        );
        join(
            &mut vane,
            block([17., 3., 17.], [side * 25., 3.5, -11.], Finish::Smoked),
        );
    }
    for x in -2..=2 {
        join(
            &mut housing,
            block([7., 3., 31.], [x as f32 * 13., 10., 0.], Finish::Copper),
        );
        join(
            &mut coil,
            block([6., 2., 22.], [x as f32 * 13., 12., 0.], Finish::Alloy),
        );
    }
    join(
        &mut vane,
        block([62., 3., 4.], [0., 3., -2.], Finish::Copper),
    );
    (housing, vane, coil)
}

impl Art {
    pub(in super::super) fn new(
        meshes: &mut Assets<Mesh>,
        materials: &mut Assets<StandardMaterial>,
    ) -> Self {
        let (bed, yoke) = press();
        let (housing, vane, coil) = coupler();
        Self {
            cutter: meshes.add(cutter()),
            mill: meshes.add(mill()),
            yoke: meshes.add(yoke),
            bed: meshes.add(bed),
            housing: meshes.add(housing),
            vane: meshes.add(vane),
            coil: meshes.add(coil),
            hot: materials.add(StandardMaterial {
                emissive: LinearRgba::new(0.16, 1.35, 1.05, 1.),
                metallic: 0.28,
                perceptual_roughness: 0.39,
                ..default()
            }),
        }
    }

    pub(in super::super) fn spawn(
        &self,
        commands: &mut Commands,
        metal: &Handle<StandardMaterial>,
        unit: usize,
        faction: Faction,
    ) {
        let mut spawn = |mesh: &Handle<Mesh>, part, material: &Handle<StandardMaterial>| {
            commands.spawn((
                Mesh3d(mesh.clone()),
                MeshMaterial3d(material.clone()),
                Transform::default(),
                Visibility::Hidden,
                Fitting::Industry { unit, part },
            ));
        };
        if faction.replicates() {
            spawn(&self.cutter, Part::Cutter, metal);
            spawn(&self.mill, Part::Mill, metal);
            spawn(&self.bed, Part::Bed, metal);
            spawn(&self.yoke, Part::Press, metal);
        } else if faction == Faction::Aliens {
            for bay in [20, 60] {
                spawn(&self.housing, Part::Housing(bay), metal);
                spawn(&self.coil, Part::Coil(bay), &self.hot);
                for side in [-1., 1.] {
                    spawn(&self.vane, Part::Vane(bay, side), metal);
                }
            }
        }
    }
}
