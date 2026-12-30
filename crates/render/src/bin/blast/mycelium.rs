//! Colony presentation only. Growth, resource transfer, cutting, restoration
//! and routing are completely owned by the published simulation projection.
use super::*;
use bevy::camera::{primitives::Aabb, visibility::NoAutoAabb};
use sim_core::blast::colony::ColonyView;
use super::reflectors::Secondary;

#[path = "mycelium/canopy.rs"]
mod canopy;
#[path = "mycelium/form.rs"]
mod form;
#[path = "mycelium/veins.rs"]
mod veins;
#[path = "mycelium/ray_proxy.rs"]
pub(super) mod ray_proxy;
#[path = "mycelium/transport.rs"]
mod transport;
#[path = "mycelium/tissue.rs"]
pub(super) mod tissue;
use tissue::Living;

use form::{Skin, IVORY, HONEY, BARK, UMBER, GOLD, LIGHT};
type Cell = [i32; 3];

pub fn install(app: &mut App) {
    tissue::plugin(app);
    app.init_resource::<DisplayState>().add_systems(Update, sync.after(advance));
}

#[derive(Resource, Default)]
struct DisplayState(Option<Colony>);

#[derive(Default)]
struct Batch {
    key: Option<u64>,
    live: Option<(Entity, Handle<Mesh>)>,
}

impl Batch {
    fn clear(&mut self, commands: &mut Commands, meshes: &mut Assets<Mesh>) {
        if let Some((entity, mesh)) = self.live.take() {
            commands.entity(entity).try_despawn();
            meshes.remove(mesh.id());
        }
        self.key = None;
    }

    fn publish(&mut self, skin: Skin, material: &Handle<Living>,
               secondary: Option<Secondary>, commands: &mut Commands, meshes: &mut Assets<Mesh>) {
        if skin.xyz.is_empty() {
            self.clear(commands, meshes);
            return;
        }
        let (mesh, bounds) = skin.finish();
        if let Some((entity, handle)) = &self.live {
            if let Some(mut old) = meshes.get_mut(handle) {
                *old = mesh;
                commands.entity(*entity).insert(bounds);
                return;
            }
            commands.entity(*entity).try_despawn();
        }
        let handle = meshes.add(mesh);
        let entity = commands.spawn((
            Mesh3d(handle.clone()), MeshMaterial3d(material.clone()),
            Transform::IDENTITY, Visibility::Inherited, bounds, NoAutoAabb,
        )).id();
        if let Some(role) = secondary { commands.entity(entity).insert(role); }
        self.live = Some((entity, handle));
    }
}

struct Tissue {
    dry: Handle<Living>,
    fibre: Handle<Living>,
    cuticle: Handle<Living>,
    nectar: Handle<Living>,
}

impl Tissue {
    fn new(materials: &mut Assets<Living>) -> Self {
        // Diffuse transmission is a thin-surface approximation to backlight.
        // The depth buffer remains authoritative through overlapping gills.
        let mut add = |rough, transmission, reflectance, emissive, wetness, relief| {
            materials.add(tissue::material(StandardMaterial {
                base_color: Color::WHITE,
                perceptual_roughness: rough,
                metallic: 0.,
                diffuse_transmission: transmission,
                reflectance,
                emissive,
                ..default()
            }, wetness, relief))
        };
        Self {
            dry: add(0.68, 0.125, 0.37, LinearRgba::BLACK, 0.12, 0.045),
            fibre: add(0.48, 0.10, 0.43, LinearRgba::BLACK, 0.44, 0.095),
            cuticle: add(0.39, 0.17, 0.44, LinearRgba::rgb(0.115, 0.073, 0.004), 0.67, 0.054),
            // Sap remains inside the lit tissue. A tiny moving load should
            // retain its material colour instead of blooming into a spark.
            nectar: add(0.38, 0.12, 0.45, LinearRgba::rgb(0.31, 0.154, 0.014), 0.90, 0.013),
        }
    }

    fn clear(self, materials: &mut Assets<Living>) {
        for handle in [self.dry, self.fibre, self.cuticle, self.nectar] {
            materials.remove(handle.id());
        }
    }
}

struct Colony {
    generation: u64,
    root: Cell,
    tick: Option<u32>,
    fraction: f32,
    tissue: Tissue,
    fruit: Batch,
    veins: Batch,
    patches: Vec<Batch>,
    canopy: canopy::Cache,
    plan_rays: bool,
    contacts: Batch,
    active: Batch,
    stream: transport::Stream,
}

impl Colony {
    fn new(generation: u64, root: Cell, materials: &mut Assets<Living>) -> Self {
        Self {
            generation, root, tick: None, fraction: -1., tissue: Tissue::new(materials),
            fruit: Batch::default(), veins: Batch::default(), patches: Vec::new(),
            canopy: canopy::Cache::default(),
            plan_rays: render::gas::water_rays::requested(),
            contacts: Batch::default(), active: Batch::default(), stream: default(),
        }
    }

    fn clear(mut self, commands: &mut Commands, meshes: &mut Assets<Mesh>,
             materials: &mut Assets<Living>) {
        for batch in [&mut self.fruit, &mut self.veins, &mut self.contacts, &mut self.active] {
            batch.clear(commands, meshes);
        }
        for patch in &mut self.patches {
            patch.clear(commands, meshes);
        }
        self.stream.clear(commands, meshes);
        self.tissue.clear(materials);
    }

    fn snapshot(&mut self, view: &ColonyView, world: &voxel::World,
                water: &sim_core::blast::water::Water, commands: &mut Commands, meshes: &mut Assets<Mesh>) {
        let rooted = view.nodes.first().is_some_and(|n| n.live && n.at == view.root);
        if rooted && self.fruit.live.is_none() {
            let (dry, wet) = form::fruit(veins::pos(view.root));
            self.fruit.publish(dry, &self.tissue.dry, Some(Secondary::Fruit), commands, meshes);
            self.veins.publish(wet, &self.tissue.cuticle, Some(Secondary::Fruit), commands, meshes);
        } else if !rooted && self.fruit.live.is_some() {
            self.fruit.clear(commands, meshes);
            self.veins.clear(commands, meshes);
        }

        let count = view.nodes.len().div_ceil(veins::PATCH);
        while self.patches.len() > count {
            self.patches.pop().unwrap().clear(commands, meshes);
        }
        self.patches.resize_with(count, Batch::default);
        self.canopy.prepare(view);
        for (page, batch) in self.patches.iter_mut().enumerate() {
            let previous = batch.live.as_ref().and_then(|(_, mesh)| meshes.get(mesh));
            let Some((skin, plan)) = self.canopy.draw(view, page, previous, self.plan_rays) else {
                continue;
            };
            batch.publish(skin, &self.tissue.fibre, Some(Secondary::Network), commands, meshes);
            // The plan and source mesh have exactly the same lifetime.
            // Batch::clear despawns both on cuts, rewind and generation changes.
            if let (Some(plan), Some((entity, _))) = (plan, &batch.live) {
                commands.entity(*entity).insert(plan);
            }
            // A publication stamp for the diagnostic. The exact dependency
            // comparison belongs to the cache, never to a tick or a hash.
            #[cfg(test)]
            { batch.key = Some(u64::from(view.tick)); }
        }

        let key = veins::active_signature(view);
        if self.active.key != Some(key) {
            let (wet, light) = veins::active(view, |cell| margin_support(world, water, cell));
            self.contacts.publish(wet, &self.tissue.cuticle, Some(Secondary::Contact), commands, meshes);
            self.active.publish(light, &self.tissue.nectar, None, commands, meshes);
            self.active.key = Some(key);
        }
        let adjacent = self.tick.is_some_and(|t| t.wrapping_add(1) == view.tick);
        self.stream.prepare(view, adjacent, commands);
        self.tick = Some(view.tick);
        self.fraction = -1.;
    }
}

// Match the local support plane without consulting material type, ore
// knowledge or targets. Test bounds before sampling even at the map rim.
fn margin_support(world: &voxel::World, water: &sim_core::blast::water::Water, at: Cell) -> bool {
    let [x, y, z] = at.map(|u| u as u32);
    y > 0 && world.inside(x, y, z) && !world.on_frame(x, y, z)
        && world.solid(x, y-1, z) && !world.solid(x, y, z)
        && (water.is_empty() || water.amount([x, y, z]) == 0)
}

#[test]
fn mycelium_search_support_rejects_water_ledge_cliff_and_rim() {
    struct Shelf;
    impl voxel::Generator for Shelf {
        fn material(&self, x: u32, y: u32, _: u32) -> u16 {
            let height = match x { 8 => 2, 9 => 18, _ => 4 };
            if y < height { 2 } else { 0 }
        }
    }
    let w = voxel::World::new(32, 32, 32, 128, Box::new(Shelf));
    let mut water = sim_core::blast::water::Water::new();
    assert!(margin_support(&w, &water, [7,4,5]));
    assert!(water.edit_volume([7,4,5], true));
    assert!(!margin_support(&w, &water, [7,4,5]));
    assert!(margin_support(&w, &water, [6,4,5]));
    for x in [-1, 0, 8, 9, 31, 32] {
        assert!(!margin_support(&w, &water, [x,4,5]));
    }
    assert!(!margin_support(&w, &water, [9,32,5]));
}

fn sync(
    mut commands: Commands,
    scene: Res<Scene>,
    menu: Option<Res<frontend::Menu>>,
    mut state: ResMut<DisplayState>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<Living>>,
) {
    let view = scene.sim.colony_view()
        .filter(|v| !v.nodes.is_empty() && !menu.as_ref().is_some_and(|m| m.shown()));
    let invalid = state.0.as_ref().is_some_and(|c| {
        c.generation != scene.generation || view.is_none_or(|v| {
            v.root != c.root || c.tick.is_some_and(|t| t > v.tick)
        })
    });
    if invalid {
        if let Some(old) = state.0.take() {
            old.clear(&mut commands, &mut meshes, &mut materials);
        }
    }
    let Some(view) = view else { return };
    let fraction = if scene.paused { 1. } else { scene.visual_fraction() };
    let colony = state.0.get_or_insert_with(|| Colony::new(scene.generation, view.root, &mut materials));
    if colony.tick != Some(view.tick) {
        colony.snapshot(view, &scene.sim.world, &scene.sim.water, &mut commands, &mut meshes);
    }
    if colony.fraction != fraction {
        colony.stream.display(view.tick, fraction, &mut commands, &mut meshes, &colony.tissue);
        colony.fraction = fraction;
    }
}

#[cfg(test)]
#[path = "mycelium/probe.rs"]
mod probe;
