//! Collect the same visible, opaque shells and bank rocks as the camera.
//! Screen frustum culling would defeat reflections just outside the image.
use super::{model_atlas::ShellBase, GasInput, Witness};
use bevy::{
    camera::primitives::Aabb,
    prelude::*,
    render::renderer::{RenderAdapterInfo, RenderDevice},
};
use render::gas::water_rays as rays;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};

#[derive(Component)]
pub(super) struct BankRock(pub Vec3);

struct Patch {
    corners: Arc<Vec<[f32; 4]>>,
    lo: Vec3,
    hi: Vec3,
}

impl Patch {
    fn new(corners: &Arc<Vec<[f32; 4]>>) -> Self {
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = -lo;
        for q in corners.iter() {
            let at = Vec4::from(*q).truncate();
            lo = lo.min(at);
            hi = hi.max(at);
        }
        Self {
            corners: corners.clone(),
            lo,
            hi,
        }
    }
    fn near(&self, pos: Vec3, radius: f32) -> bool {
        let d = (self.lo - pos).max(pos - self.hi).max(Vec3::ZERO);
        d.length_squared() <= (rays::REACH + radius + 2.).powi(2)
    }
}

#[derive(Default)]
pub(super) struct Cache {
    regions: BTreeMap<[u32; 3], Patch>,
    shapes: HashMap<AssetId<Mesh>, Option<Arc<rays::Surface>>>,
}

pub(super) fn publish(
    device: Res<RenderDevice>,
    adapter: Res<RenderAdapterInfo>,
    mut gas: ResMut<GasInput>,
    mut cache: Local<Cache>,
    meshes: Res<Assets<Mesh>>,
    materials: Res<Assets<StandardMaterial>>,
    mut events: MessageReader<AssetEvent<Mesh>>,
    query: Query<
        (
            Entity,
            &Mesh3d,
            &GlobalTransform,
            &InheritedVisibility,
            Option<&Aabb>,
            Option<&MeshMaterial3d<StandardMaterial>>,
            Option<&ShellBase>,
            Option<&Witness>,
            Option<&BankRock>,
        ),
        Or<(With<Witness>, With<BankRock>)>,
    >,
) {
    if gas.params.world_quality.w < 0.5
        || gas.params.look.y != 0.
        || gas.water_regions.is_empty()
        || !rays::supported(&device, &adapter)
    {
        cache.regions.clear();
        cache.shapes.clear();
        gas.water_objects.set(Vec::new());
        return;
    }
    for event in events.read() {
        if let AssetEvent::Modified { id } | AssetEvent::Removed { id } = event {
            cache.shapes.remove(id);
        }
    }
    cache
        .regions
        .retain(|key, _| gas.water_regions.contains_key(key));
    for (key, points) in gas.water_regions.iter() {
        if !cache
            .regions
            .get(key)
            .is_some_and(|p| Arc::ptr_eq(&p.corners, points))
        {
            cache.regions.insert(*key, Patch::new(points));
        }
    }
    let mut visible = Vec::new();
    for (entity, mesh, pose, inherited, bounds, material, shell, witness, rock) in &query {
        if !inherited.get() {
            continue;
        }
        let Some(material) = material
            .or_else(|| shell.map(|v| &v.0))
            .and_then(|m| materials.get(m.0.id()))
        else {
            continue;
        };
        if material.alpha_mode != AlphaMode::Opaque {
            continue;
        }
        let (centre, radius) = if let Some(a) = bounds {
            let m = pose.affine();
            let e = m.matrix3.abs() * a.half_extents;
            (m.transform_point3a(a.center).into(), e.length())
        } else {
            (pose.translation(), 128.)
        };
        if !cache.regions.values().any(|p| p.near(centre, radius)) {
            continue;
        }
        let c = material.base_color.to_linear();
        let mut tint = Vec3::new(c.red, c.green, c.blue);
        // Use the last mip of the same rock albedo as the forward pass.
        if let Some(rock) = rock {
            tint *= rock.0;
        }
        visible.push((
            witness.map_or(usize::MAX, |w| w.0),
            entity.to_bits(),
            mesh.0.id(),
            pose,
            tint,
        ));
    }
    // A view change must not reorder the TLAS. Revisit only changed resources.
    visible.sort_unstable_by_key(|&(unit, entity, ..)| (unit, entity));
    let mut used = HashSet::new();
    let mut faces = 0;
    let mut list = Vec::with_capacity(visible.len().min(rays::MAX_INSTANCES));
    for (_, _, id, pose, tint) in visible {
        if list.len() >= rays::MAX_INSTANCES {
            break;
        }
        let Some(source) = meshes.get(id) else {
            continue;
        };
        if !cache.shapes.contains_key(&id) {
            let Some(cap) = rays::Surface::face_capacity(source) else {
                continue;
            };
            if cap > rays::MAX_FACES - faces {
                continue;
            }
        }
        let Some(surface) = cache
            .shapes
            .entry(id)
            .or_insert_with(|| rays::Surface::read(source))
            .as_ref()
        else {
            // Cache unsupported vertex layouts until a mesh event arrives.
            used.insert(id);
            continue;
        };
        if !used.contains(&id) && faces + surface.len() > rays::MAX_FACES {
            continue;
        }
        if let Some(obj) = rays::Object::new(surface.clone(), pose, tint) {
            if used.insert(id) {
                faces += surface.len();
            }
            list.push(obj);
        }
    }
    cache.shapes.retain(|id, _| used.contains(id));
    gas.water_objects.set(list);
}
