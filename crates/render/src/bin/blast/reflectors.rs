//! Collect visible shells, solid structures, bank rocks and alpha-tested tree crowns.
//! Screen frustum culling would defeat reflections just outside the image.
use super::{model_atlas::ShellBase, world_bindings::StoneSource, GasInput, Witness};
use bevy::{
    camera::primitives::Aabb,
    prelude::*,
    render::renderer::{RenderAdapterInfo, RenderDevice},
};
use render::gas::water_rays as rays;
use super::mycelium::ray_proxy::Plan;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};

#[derive(Component)]
pub(super) struct BankRock(pub Vec3);

/// Independent opaque geometry with no unit owner. Overlays and planning
/// guides never receive this marker, even if they reuse the same mesh builder.
#[derive(Component)]
pub(super) struct Structure;

/// A tree keeps its role when the renderer swaps its mesh or removes
/// Plant during felling. Never infer a trunk from the material alone.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TreePart {
    Needles,
    Broadleaf,
    Timber,
    Stump,
}

pub(super) fn collect_trees() -> bool {
    rays::requested()
}

// Proof-only raster runs need roles but never need CPU ray buffers.
pub(super) fn tag_trees() -> bool {
    collect_trees() || forest_proof::enabled()
}

fn water_wood(part: Option<&TreePart>) -> bool {
    matches!(part, Some(TreePart::Timber | TreePart::Stump))
}

/// Physical detail admitted only after the mandatory scene fits.
/// Do not use this on preview meshes, indicators, or moving light sprites.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Secondary {
    Fruit,
    RailHead,
    RailBed,
    Contact,
    Network,
    // Share only the remainder with Network, after actors, rails and contacts.
    Fringe,
}

/// Keep zero-mass effects out even if they reuse a debris drawing component.
#[derive(Component)]
pub(super) struct Massless;

type Eligible = (
    Without<Massless>,
    Or<(
        With<Witness>,
        With<BankRock>,
        With<Structure>,
        With<super::world_bindings::WorldProp>,
        With<super::range_woods::CrownPage>,
        With<super::fragments::Surface>,
        With<Secondary>,
    )>,
);

const DETAIL_FACES: usize = 196_608;
const DETAIL_BYTES: usize = 6 * 1024 * 1024;
const DETAIL_INSTANCES: usize = 256;
const TRACK_FACES: usize = 65_536;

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

#[path = "reflectors/paint.rs"]
mod paint;
#[path = "reflectors/forest_proof.rs"]
pub(super) mod forest_proof;

type ShapeKey = (AssetId<Mesh>, paint::Recipe);

#[derive(Default)]
pub(super) struct Cache {
    paint: paint::Paint,
    forest: forest_proof::Watch,
    blocked: Option<&'static str>,
    seen: bool,
    structures_seen: bool,
    accepted_tracks: usize,
    crowns_seen: bool,
    overview_seen: bool,
    detail_limited: Option<bool>,
    regions: BTreeMap<[u32; 3], Patch>,
    shapes: HashMap<ShapeKey, Option<Arc<rays::Surface>>>,
    // Only the first rejected mandatory mesh needs a retry hint. Never
    // keep its decoded buffers alive outside the accepted scene budget.
    rejected: Option<(ShapeKey, usize, usize)>,
}

type Candidate<'a> = (usize, u64, ShapeKey, &'a GlobalTransform, Vec3);
type Detail<'a> = (Secondary, Candidate<'a>, Option<&'a Plan>);

// One unit of pressure corresponds to a full instance's share of the pool.
// Repeated geometry is charged once, just as it is in the actual ray scene.
#[derive(Default)]
struct Spend {
    count: usize,
    faces: usize,
    bytes: usize,
}

impl Spend {
    fn pressure(&self) -> usize {
        (self.count * (DETAIL_BYTES / DETAIL_INSTANCES))
            .max(self.faces * (DETAIL_BYTES / DETAIL_FACES))
            .max(self.bytes)
    }
}

impl Cache {
    fn invalidate_mesh(&mut self, id: AssetId<Mesh>) {
        if self.rejected.is_some_and(|(key, _, _)| key.0 == id) {
            self.rejected = None;
        }
        self.shapes.retain(|key, _| key.0 != id);
    }

    // A colony can publish dozens of pages in one frame. Evict all
    // paint variants of all changed assets with a single shapes scan.
    // Always consume the reader, including events after a duplicate.
    fn invalidate_meshes(&mut self, mut ids: impl Iterator<Item = AssetId<Mesh>>) {
        let Some(first) = ids.next() else { return };
        let Some(second) = ids.next() else {
            self.invalidate_mesh(first);
            return;
        };
        if self.shapes.is_empty() && self.rejected.is_none() {
            ids.for_each(drop);
            return;
        }
        let mut dirty = HashSet::from([first, second]);
        dirty.extend(ids);
        if self.rejected.is_some_and(|(key, _, _)| dirty.contains(&key.0)) {
            self.rejected = None;
        }
        self.shapes.retain(|key, _| !dirty.contains(&key.0));
    }

    // All or nothing. In particular a late rock must never be dropped
    // while still reflecting a hull that it hides. Count unique geometries
    // once, but charge one instance even for a repeated mesh.
    fn assemble(
        &mut self,
        meshes: &Assets<Mesh>,
        visible: &[Candidate<'_>],
        detail: &[Detail<'_>],
        budget: usize,
        byte_budget: usize,
        used: &mut HashSet<ShapeKey>,
    ) -> Result<Vec<rays::Object>, &'static str> {
        if visible.len() > rays::MAX_INSTANCES {
            return Err("instance_limit");
        }
        let mut free = budget.min(rays::MAX_SCENE_FACES);
        let mut bytes = byte_budget.min(rays::MAX_SCENE_BYTES);
        let mut list = Vec::with_capacity(visible.len());
        for &(_, _, id, pose, tint) in visible {
            let source = meshes.get(id.0).ok_or("missing_mesh")?;
            let paint = &self.paint;
            if !self.shapes.contains_key(&id) {
                // The draw count bounds one source mesh, not the BLAS.
                // Degenerate and completely transparent triangles disappear
                // during conversion. Charge the same count on cold and warm views.
                rays::Surface::face_capacity(source).ok_or("unsupported_mesh")?;
                if let Some((_, faces, size)) = self.rejected.filter(|r| r.0 == id) {
                    if faces > free { return Err("face_limit"); }
                    if size > bytes { return Err("input_bytes"); }
                    self.rejected = None;
                }
            }
            let surface = self
                .shapes
                .entry(id)
                .or_insert_with(|| id.1.read(source, paint))
                .as_ref();
            let Some(surface) = surface else {
                used.insert(id);
                return Err("invalid_mesh");
            };
            if !used.contains(&id) {
                let faces = surface.len();
                let size = surface.payload_bytes();
                if faces > free || size > bytes {
                    self.rejected = Some((id, faces, size));
                    return Err(if faces > free { "face_limit" } else { "input_bytes" });
                }
                free -= faces;
                bytes -= size;
                used.insert(id);
            }
            if surface.is_empty() {
                continue;
            }
            let obj = rays::Object::new(surface.clone(), pose, tint).ok_or("invalid_instance")?;
            list.push(obj);
        }
        // Always fit units, physical wrecks, masked terrain and all existing
        // blockers first. Never truncate a BLAS to reach a triangle budget.
        // Only new, optional detail can be rejected independently.
        free = free.min(DETAIL_FACES);
        self.accepted_tracks = 0;
        bytes = bytes.min(DETAIL_BYTES);
        let before = (list.len(), free, bytes);
        let mut rail = TRACK_FACES;
        let mut fringe = Spend::default();
        let mut network = Spend::default();
        let limit = rays::MAX_INSTANCES.min(list.len() + DETAIL_INSTANCES);
        let first = detail.partition_point(|(kind, ..)| *kind < Secondary::Network);
        let ordinary = detail.partition_point(|(kind, ..)| *kind < Secondary::Fringe);
        let mut priority = detail[..first].iter();
        let mut pages = detail[first..ordinary].iter();
        let mut exterior = detail[ordinary..].iter();
        let mut accepted = Vec::with_capacity(detail.len().min(limit - list.len()));
        while list.len() + accepted.len() < limit {
            // Give Network the first slot and roughly three quarters of the
            // remainder under contention. Whole pages only. A rejection or
            // exhausted queue cannot strand the other queue's free space.
            let next = priority.next().or_else(|| {
                if network.pressure() <= 3 * fringe.pressure() {
                    pages.next().or_else(|| exterior.next())
                } else {
                    exterior.next().or_else(|| pages.next())
                }
            });
            let Some(&(kind, (_, entity, key, pose, tint), plan)) = next else { break };
            let Some(mesh) = meshes.get(key.0) else { continue };
            let track = matches!(kind, Secondary::RailBed | Secondary::RailHead);
            let allowance = if track { free.min(rail) } else { free };
            let fresh = !used.contains(&key);
            if fresh {
                let Some(n) = plan.map(Plan::faces).or_else(|| rays::Surface::face_capacity(mesh)) else { continue };
                // The weld discards the index stream when it would exceed
                // three separate positions. Allow an extra mask row for
                // exterior sheets. Keep the previous opaque preflight.
                let worst = if kind == Secondary::Fringe { 3 * 12 + 16 } else { 3 * 12 + 3 * 4 + 8 };
                if n > allowance || n * worst > bytes { continue; }
            }
            let paint = &self.paint;
            let Some(surface) = self.shapes.entry(key)
                .or_insert_with(|| match plan {
                    Some(plan) => key.1.read(&plan.build(mesh)?, paint),
                    None => key.1.read(mesh, paint),
                }).as_ref() else { continue };
            if fresh && (surface.len() > allowance || surface.payload_bytes() > bytes) {
                continue;
            }
            let Some(object) = rays::Object::new(surface.clone(), pose, tint) else { continue };
            let unique = used.insert(key);
            if unique {
                free -= surface.len();
                bytes -= surface.payload_bytes();
                if track { rail -= surface.len(); }
            }
            if matches!(kind, Secondary::Network | Secondary::Fringe) {
                let spent = if kind == Secondary::Network { &mut network } else { &mut fringe };
                spent.count += 1;
                if unique {
                    spent.faces += surface.len();
                    spent.bytes += surface.payload_bytes();
                }
            }
            accepted.push(((kind, entity), object));
            self.accepted_tracks += usize::from(track);
        }
        // Admission follows view priority. Keep TLAS order deterministic
        // when a moving eye still sees the same set of physical pages.
        accepted.sort_unstable_by_key(|e| e.0);
        list.extend(accepted.into_iter().map(|(_, object)| object));
        // The ordinary secondary diagnostic excludes exterior pages.
        if ordinary == 0 {
            self.detail_limited = None;
        } else {
            let accepted = list.len() - before.0 - fringe.count;
            let limited = accepted < ordinary;
            if self.detail_limited != Some(limited) {
                println!(
                    "RT_WATER secondary candidates={} accepted={accepted} triangles={} input_bytes={}",
                    ordinary, before.1 - free - fringe.faces, before.2 - bytes - fringe.bytes,
                );
                self.detail_limited = Some(limited);
            }
        }
        Ok(list)
    }

    #[cfg(test)]
    fn complete(
        &mut self,
        meshes: &Assets<Mesh>,
        visible: &[Candidate<'_>],
        budget: usize,
    ) -> Vec<rays::Object> {
        self.complete_with_detail(meshes, visible, &[], budget)
    }

    fn complete_with_detail(
        &mut self,
        meshes: &Assets<Mesh>,
        visible: &[Candidate<'_>],
        detail: &[Detail<'_>],
        budget: usize,
    ) -> Vec<rays::Object> {
        // Release stale references even if the remaining set is over budget.
        // Keep the accepted prefix cached so that an overloaded bank never
        // regenerates its triangle arrays on every render frame.
        let mut keep = HashSet::new();
        let data = self.assemble(meshes, visible, detail, budget, rays::MAX_SCENE_BYTES, &mut keep);
        self.shapes.retain(|id, _| keep.contains(id));
        match data {
            Ok(list) => {
                self.blocked = None;
                list
            }
            Err(reason) => {
                if self.blocked != Some(reason) {
                    println!(
                        "RT_WATER fallback reason={reason} visible={}",
                        visible.len()
                    );
                    self.blocked = Some(reason);
                }
                Vec::new()
            }
        }
    }
}

/// A primary can see a secondary up to 18 + 9.6 metres away, which can
/// itself see a shadow caster another 24 m distant. Water has a 60 m leg.
/// Expand the actual frustum in world units so offscreen blockers stay live.
fn in_view(pose: &GlobalTransform, projection: &Projection, centre: Vec3, radius: f32) -> bool {
    in_expanded_view(pose, projection, centre, radius, rays::REACH + 2.)
}

fn in_expanded_view(
    pose: &GlobalTransform,
    projection: &Projection,
    centre: Vec3,
    radius: f32,
    reach: f32,
) -> bool {
    if !centre.is_finite() || !radius.is_finite() {
        return false;
    }
    let d = pose.rotation().inverse() * (centre - pose.translation());
    let margin = radius + reach;
    if d.z > margin {
        return false;
    }
    match projection {
        Projection::Orthographic(p) if p.area.width() > 0. && p.area.height() > 0. => {
            (d.truncate() - d.truncate().clamp(p.area.min, p.area.max)).length_squared()
                <= margin * margin
        }
        Projection::Perspective(p) => {
            let fy = (p.fov * 0.5).tan();
            let fx = fy * p.aspect_ratio;
            d.y.abs() <= -d.z * fy + margin * (1. + fy * fy).sqrt()
                && d.x.abs() <= -d.z * fx + margin * (1. + fx * fx).sqrt()
        }
        _ => true,
    }
}

pub(super) fn publish(
    device: Res<RenderDevice>,
    adapter: Res<RenderAdapterInfo>,
    mut gas: ResMut<GasInput>,
    mut cache: Local<Cache>,
    scene: Res<super::Scene>,
    views: Query<(&GlobalTransform, &Projection), With<super::GasCamera>>,
    meshes: Res<Assets<Mesh>>,
    images: Res<Assets<Image>>,
    mut pixels: MessageReader<AssetEvent<Image>>,
    materials: Res<Assets<StandardMaterial>>,
    foliage: Option<Res<Assets<super::grass::FoliageMaterial>>>,
    living: Option<Res<Assets<super::mycelium::tissue::Living>>>,
    mut events: MessageReader<AssetEvent<Mesh>>,
    query: Query<
        (
            Entity,
            &Mesh3d,
            &GlobalTransform,
            &InheritedVisibility,
            Option<&Aabb>,
            (
                Option<&MeshMaterial3d<StandardMaterial>>,
                Option<&ShellBase>,
                Option<&StoneSource>,
            ),
            Option<&Witness>,
            Option<&BankRock>,
            Has<Structure>,
            (Option<&bevy::mesh::MeshTag>, Option<&TreePart>),
            (
                Option<&MeshMaterial3d<super::grass::FoliageMaterial>>,
                Option<&MeshMaterial3d<super::mycelium::tissue::Living>>,
                Option<&Plan>,
                Option<&forest_proof::CrownSet>,
            ),
            Option<&Secondary>,
            Has<super::fragments::Surface>,
        ),
        Eligible,
    >,
) {
    if !rays::supported(&device, &adapter) {
        gas.water_objects.set(Vec::new());
        return;
    }
    let watch = (!cache.seen).then(std::time::Instant::now);
    let opaque = render::gas::path_lighting::requested() && gas.params.world_quality.x > 0.5;
    let eye = views.single().ok();
    // Render-only assets leave the CPU after extraction. Keep the small
    // albedo mip even when no pond is currently present in the view.
    for event in pixels.read() {
        if let AssetEvent::Modified { id } | AssetEvent::Removed { id } = event {
            cache.paint.evict(*id);
            if cache.rejected.is_some_and(|(key, _, _)| key.1.maps.contains(&Some(*id))) {
                cache.rejected = None;
            }
            cache
                .shapes
                .retain(|key, _| !key.1.maps.contains(&Some(*id)));
        }
    }
    if images.is_changed() || materials.is_changed() {
        cache.paint.collect(&images, &materials, foliage.as_deref());
    }
    if gas.params.look.y != 0.
        || !gas.terrain_valid
        || (!opaque && (gas.params.world_quality.w < 0.5 || gas.water_regions.is_empty()))
    {
        cache.blocked = None;
        cache.seen = false;
        cache.structures_seen = false;
        cache.crowns_seen = false;
        cache.overview_seen = false;
        cache.regions.clear();
        cache.shapes.clear();
        cache.rejected = None;
        gas.water_objects_pending = false;
        gas.water_objects.set(Vec::new());
        return;
    }
    cache.invalidate_meshes(events.read().filter_map(|event| match event {
        AssetEvent::Modified { id } | AssetEvent::Removed { id } => Some(*id),
        _ => None,
    }));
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
    let mut proof = cache.forest.begin(&scene, eye);
    let mut visible = Vec::new();
    let mut detail = Vec::new();
    let mut rock_count = 0usize;
    let mut structures = 0usize;
    let mut crowns = 0usize;
    let mut groups = 0usize;
    for (
        entity,
        mesh,
        pose,
        inherited,
        bounds,
        sources,
        witness,
        rock,
        structure,
        (tag, tree),
        (page, tissue, plan, trees),
        secondary,
        fragment,
    ) in &query
    {
        if let Some(frame) = &mut proof {
            frame.observe(tree, inherited.get());
        }
        if !inherited.get() {
            continue;
        }
        let (base, repeat) = paint::source(&materials, sources, secondary);
        let Some(material) = base
            .or_else(|| Some(&foliage.as_ref()?.get(page?.0.id())?.base))
            .or_else(|| Some(&living.as_ref()?.get(tissue?.0.id())?.base))
        else {
            continue;
        };
        // A crown has a separate opaque trunk. Do not treat blended glass
        // or arbitrary masked grass as solid billboards in the ray scene.
        let crown = (page.is_some()
            || tag.is_some_and(|t| t.0 == super::world_bindings::CROWN_TAG))
            && matches!(material.alpha_mode, AlphaMode::Mask(_))
            && material.base_color_texture.is_some();
        let exterior = secondary == Some(&Secondary::Fringe);
        if (exterior && !crown)
            || (material.alpha_mode != AlphaMode::Opaque && !crown)
            || (secondary.is_some() && material.unlit)
        {
            continue;
        }
        let (centre, radius) = if let Some(a) = bounds {
            let m = pose.affine();
            let e = m.matrix3.abs() * a.half_extents;
            (m.transform_point3a(a.center).into(), e.length())
        } else {
            (pose.translation(), 128.)
        };
        if opaque {
            if eye.is_some_and(|(pose, projection)| !in_view(pose, projection, centre, radius)) {
                continue;
            }
        } else if (witness.is_none() && rock.is_none() && !structure && !crown
            && !water_wood(tree) && !fragment && secondary.is_none())
            || !cache.regions.values().any(|p| p.near(centre, radius))
        {
            continue;
        }
        let c = material.base_color.to_linear();
        let mut tint = Vec3::new(c.red, c.green, c.blue);
        // Use the last mip of the same rock albedo as the forward pass.
        if let Some(rock) = rock {
            tint *= rock.0;
            rock_count += 1;
        }
        crowns += usize::from(crown && page.is_none());
        groups += usize::from(page.is_some() && !exterior);
        let mut recipe = paint::Recipe::from_material(material, &cache.paint, rock.is_some());
        recipe.repeat = repeat;
        recipe.granite = sources.2.is_some();
        let candidate = (
            witness.map_or(usize::MAX, |w| w.0),
            entity.to_bits(),
            (mesh.0.id(), recipe),
            pose,
            tint,
        );
        if let Some(frame) = &mut proof {
            frame.candidate(candidate.2, tree, page.is_some(), secondary.copied(), eye, centre, radius,
                trees.map_or(0, forest_proof::CrownSet::len));
        }
        if let Some(&priority) = secondary.filter(|_| witness.is_none() && !fragment) {
            let mut candidate = candidate;
            // Only the two competing page types use coarse distance bands.
            // A visible page wins over a page in the off-screen ray margin.
            if matches!(priority, Secondary::Network | Secondary::Fringe) {
                if let Some((view, projection)) = eye {
                    let outside = !in_expanded_view(view, projection, centre, radius, 0.);
                    let distance = (view.translation().distance(centre) - radius).max(0.);
                    candidate.0 = (usize::from(outside) << (usize::BITS - 1))
                        | (distance / 64.) as usize;
                }
            }
            let plan = plan.filter(|_| matches!(priority, Secondary::Network | Secondary::Contact));
            detail.push((priority, candidate, plan));
            continue;
        }
        structures += usize::from(structure);
        visible.push(candidate);
        if visible.len() > rays::MAX_INSTANCES {
            break;
        }
    }
    // A view change must not reorder the TLAS. Revisit only changed resources.
    visible.sort_unstable_by_key(|&(unit, entity, ..)| (unit, entity));
    detail.sort_unstable_by_key(|&(role, (band, entity, ..), _)| (role, band, entity));
    let list = cache.complete_with_detail(&meshes, &visible, &detail, rays::MAX_SCENE_FACES);
    if let Some(frame) = proof {
        frame.report(&cache, gas.window.origin, opaque, list.len());
    }
    if let Some(t0) = watch.filter(|_| !list.is_empty()) {
        let actors = visible
            .iter()
            .take_while(|entry| entry.0 != usize::MAX)
            .count();
        let painted = visible
            .iter()
            .filter(|entry| (entry.2).1.maps[0].is_some())
            .count();
        let orm = visible
            .iter()
            .filter(|entry| (entry.2).1.maps[1].is_some())
            .count();
        let glow = visible
            .iter()
            .filter(|entry| (entry.2).1.maps[2].is_some())
            .count();
        println!("RT_WATER geometry actors={actors} painted={painted} rocks={rock_count} others={} orm={orm} emissive={glow} first_collect_us={}",
            list.len().saturating_sub(actors+rock_count),t0.elapsed().as_micros());
        cache.seen = true;
    }
    structures += cache.accepted_tracks;
    if structures > 0 && !cache.structures_seen && !list.is_empty() && cache.blocked.is_none() {
        println!(
            "RT_WATER structural meshes={structures} instances={}",
            list.len()
        );
        cache.structures_seen = true;
    }
    if crowns + groups > 0 && !cache.crowns_seen && cache.blocked.is_none() {
        println!(
            "RT_WATER cutouts crowns={crowns} groups={groups} mask_cells=64 instances={}",
            list.len()
        );
        cache.crowns_seen = true;
    }
    // The strategic camera can see many repetitions of a single rock.
    // Report the first large gather separately from the unique BLAS count.
    if list.len() > 4096 && !cache.overview_seen {
        let actors = visible
            .iter()
            .take_while(|entry| entry.0 != usize::MAX)
            .count();
        let other = visible
            .len()
            .saturating_sub(actors + rock_count + crowns + groups);
        println!(
            "RT_WATER overview candidates={} rocks={rock_count} actors={actors} crowns={crowns} pages={groups} other={other} instances={}",
            visible.len(), list.len(),
        );
        cache.overview_seen = true;
    }
    gas.water_objects_pending = cache.blocked == Some("missing_mesh");
    if opaque && list.is_empty() && cache.blocked.is_none() {
        gas.water_objects.terrain_only();
    } else {
        gas.water_objects.set(list);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::{asset::RenderAssetUsages, render::render_resource::PrimitiveTopology};

    fn patch() -> Mesh {
        let mut m = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        m.insert_attribute(
            Mesh::ATTRIBUTE_POSITION,
            vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
        );
        m
    }

    #[test]
    fn water_wood_is_explicit_and_offscreen_band_uses_the_same_frustum() {
        assert!(water_wood(Some(&TreePart::Timber)));
        assert!(water_wood(Some(&TreePart::Stump)));
        assert!(!water_wood(Some(&TreePart::Needles)));
        assert!(!water_wood(Some(&TreePart::Broadleaf)));
        assert!(!water_wood(None));
        let camera = GlobalTransform::IDENTITY;
        let mut ortho = OrthographicProjection::default_3d();
        ortho.area = Rect::new(-50., -50., 50., 50.);
        let p = Projection::Orthographic(ortho);
        let side = Vec3::new(200., 0., -50.);
        assert!(!in_expanded_view(&camera, &p, side, 4., 0.));
        assert!(in_view(&camera, &p, side, 4.));
        assert!(!in_view(&camera, &p, side + Vec3::X * rays::REACH, 4.));
        let region = Patch::new(&Arc::new(vec![[0., 0., 0., 1.]]));
        assert!(region.near(side, 4.));
        assert!(!region.near(side + Vec3::X * rays::REACH, 4.));
    }

    #[test]
    fn masked_fringe_cannot_displace_water_blockers_or_the_first_network_page() {
        use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
        let mut cache = Cache::default();
        let mut images = Assets::default();
        let mut atlas = Image::new_uninit(
            Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            TextureDimension::D2, TextureFormat::Rgba8UnormSrgb, RenderAssetUsages::MAIN_WORLD,
        );
        atlas.data = Some(vec![80, 140, 80, 255]);
        let leaf = StandardMaterial {
            alpha_mode: AlphaMode::Mask(0.42),
            base_color_texture: Some(images.add(atlas)),
            ..default()
        };
        let mut materials = Assets::default();
        let _handle = materials.add(leaf.clone());
        cache.paint.collect(&images, &materials, None);
        let recipe = paint::Recipe::from_material(&leaf, &cache.paint, false);
        let mut meshes = Assets::default();
        let hull = meshes.add(patch());
        let root = meshes.add(patch());
        let mut card = patch();
        card.insert_attribute(Mesh::ATTRIBUTE_UV_0, vec![[0., 0.], [1., 0.], [0., 1.]]);
        let sheet = meshes.add(card);
        let pose = GlobalTransform::IDENTITY;
        let body = (0, 1, (hull.id(), paint::Recipe::default()), &pose, Vec3::ONE);
        let network = (usize::MAX, 2, (root.id(), paint::Recipe::default()), &pose, Vec3::ONE);
        let fringe = (usize::MAX, 3, (sheet.id(), recipe), &pose, Vec3::ONE);
        let extra = [(Secondary::Network, network, None), (Secondary::Fringe, fringe, None)];
        assert!(Secondary::Network < Secondary::Fringe);
        assert_eq!(cache.complete_with_detail(&meshes, &[body], &extra, 2).len(), 2);
        assert!(cache.shapes.contains_key(&network.2));
        assert!(!cache.shapes.contains_key(&fringe.2));
        assert_eq!(cache.complete_with_detail(&meshes, &[body], &extra, 3).len(), 3);
        let surface = cache.shapes[&fringe.2].as_ref().unwrap();
        assert_eq!(surface.payload_bytes(), 3 * 12 + 16);
        assert_eq!(cache.complete_with_detail(&meshes, &[body], &extra, 2).len(), 2);
        assert!(cache.blocked.is_none() && !cache.shapes.contains_key(&fringe.2));
        assert_eq!(cache.detail_limited, Some(false));
    }

    #[test]
    fn secondary_requires_opt_in_and_keeps_solid_fragment_surfaces() {
        use super::super::fragments::Surface;
        let mut world = World::new();
        let hull = world.spawn((Mesh3d::default(), Witness(0, Transform::IDENTITY, None, false))).id();
        let shell = world.spawn((Mesh3d::default(), Surface)).id();
        let structure = world.spawn((Mesh3d::default(), Structure)).id();
        let bed = world.spawn((Mesh3d::default(), Structure, Secondary::RailBed)).id();
        let fruit = world.spawn((Mesh3d::default(), Secondary::Fruit)).id();
        let root = world.spawn((Mesh3d::default(), Secondary::Network)).id();
        let contact = world.spawn((Mesh3d::default(), Secondary::Contact)).id();
        world.spawn((Mesh3d::default(), Surface, Massless));
        world.spawn((Mesh3d::default(), Secondary::Contact, Massless));
        world.spawn((Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default()));
        let mut query = world.query_filtered::<Entity, (With<Mesh3d>, Eligible)>();
        let selected: HashSet<_> = query.iter(&world).collect();
        assert_eq!(selected, HashSet::from([hull, shell, structure, bed, fruit, root, contact]));
    }

    #[test]
    fn secondary_cannot_evict_a_hull_and_shares_its_own_geometry() {
        let mut cache = Cache::default();
        let mut meshes = Assets::default();
        let hull = meshes.add(patch());
        let root = meshes.add(patch());
        let rail = meshes.add(patch());
        let pose = GlobalTransform::IDENTITY;
        let actor = (0, 1, (hull.id(), paint::Recipe::default()), &pose, Vec3::ONE);
        let plant = (usize::MAX, 2, (root.id(), paint::Recipe::default()), &pose, Vec3::ONE);
        let track = (usize::MAX, 3, (rail.id(), paint::Recipe::default()), &pose, Vec3::ONE);
        let extras = [
            (Secondary::Fruit, plant, None),
            (Secondary::Fruit, plant, None),
            (Secondary::RailHead, track, None),
        ];
        assert_eq!(cache.complete_with_detail(&meshes, &[actor], &extras, 1).len(), 1);
        assert!(cache.blocked.is_none());
        assert!(cache.shapes.contains_key(&actor.2));
        assert_eq!(cache.complete_with_detail(&meshes, &[actor], &extras, 2).len(), 3);
        assert_eq!(cache.accepted_tracks, 0);
        assert!(cache.shapes.contains_key(&plant.2));
        assert!(!cache.shapes.contains_key(&track.2));
        assert_eq!(cache.complete_with_detail(&meshes, &[actor], &extras, 3).len(), 4);
        assert_eq!(cache.accepted_tracks, 1);
        assert_eq!(cache.detail_limited, Some(false));
        let many = vec![(Secondary::Network, plant, None); DETAIL_INSTANCES + 1];
        assert_eq!(cache.complete_with_detail(&meshes, &[actor], &many, 2).len(), DETAIL_INSTANCES + 1);
        meshes.remove(root.id());
        assert_eq!(cache.complete_with_detail(&meshes, &[actor], &extras, 3).len(), 2);
        assert_eq!(cache.blocked, None);
        assert!(!cache.shapes.contains_key(&plant.2));
    }

    #[test]
    fn secondary_proxy_batch_invalidation_only_drops_changed_assets_and_their_retry() {
        use super::super::mycelium::ray_proxy::sample;
        let mut meshes = Assets::default();
        let handles = [1., 2., 3.].map(|x| meshes.add(sample(x).0));
        let [a, b, c] = handles.each_ref().map(|h| (h.id(), paint::Recipe::default()));
        let mut cache = Cache::default();
        for key in [a, b, c] {
            cache.shapes.insert(key, None);
        }
        cache.rejected = Some((b, 8, 64));
        cache.invalidate_meshes([a.0, a.0].into_iter());
        assert_eq!(cache.shapes.len(), 2);
        assert!(cache.rejected.is_some());
        cache.invalidate_meshes([a.0, a.0, b.0].into_iter());
        assert!(cache.rejected.is_none());
        assert_eq!(cache.shapes.len(), 1);
        assert!(cache.shapes.contains_key(&c));
        cache.invalidate_meshes(std::iter::empty());
        assert!(cache.shapes.contains_key(&c));
        cache.invalidate_meshes(std::iter::once(c.0));
        assert!(cache.shapes.is_empty());
    }

    #[test]
    fn secondary_proxy_is_lazy_and_invalidated_with_its_draw_mesh() {
        use super::super::mycelium::ray_proxy::sample;
        let mut cache = Cache::default();
        let mut meshes = Assets::default();
        let (source, plan) = sample(10.);
        let handle = meshes.add(source);
        let pose = GlobalTransform::IDENTITY;
        let key = (handle.id(), paint::Recipe::default());
        let page = (usize::MAX, 1, key, &pose, Vec3::ONE);
        let old = [(Secondary::Network, page, None)];
        let new = [(Secondary::Network, page, Some(&plan))];
        assert!(cache.complete_with_detail(&meshes, &[], &old, 8).is_empty());
        assert!(cache.complete_with_detail(&meshes, &[], &new, 7).is_empty());
        assert!(!cache.shapes.contains_key(&key));
        assert_eq!(cache.complete_with_detail(&meshes, &[], &new, 8).len(), 1);
        let first = cache.shapes[&key].clone().unwrap();
        assert_eq!(first.len(), 8);
        assert_eq!(cache.complete_with_detail(&meshes, &[], &new, 8).len(), 1);
        assert!(Arc::ptr_eq(&first, cache.shapes[&key].as_ref().unwrap()));
        *meshes.get_mut(&handle).unwrap() = sample(120.).0;
        cache.invalidate_mesh(handle.id());
        assert_eq!(cache.complete_with_detail(&meshes, &[], &new, 8).len(), 1);
        assert!(!Arc::ptr_eq(&first, cache.shapes[&key].as_ref().unwrap()));
        meshes.remove(handle.id());
        assert!(cache.complete_with_detail(&meshes, &[], &new, 8).is_empty());
        assert!(cache.shapes.is_empty());
    }

    #[test]
    fn secondary_network_and_fringe_share_the_remainder_without_reordering_the_tlas() {
        let mut cache = Cache::default();
        let mut meshes = Assets::default();
        let pose = GlobalTransform::IDENTITY;
        let handles = (0..8).map(|_| meshes.add(patch())).collect::<Vec<_>>();
        let candidate = |id: usize| (0, id as u64, (handles[id].id(), paint::Recipe::default()), &pose, Vec3::ONE);
        let mut details = vec![(Secondary::Contact, candidate(1), None)];
        for i in 2..6 { details.push((Secondary::Network, candidate(i), None)); }
        for i in 6..8 { details.push((Secondary::Fringe, candidate(i), None)); }
        let actor = [candidate(0)];
        assert_eq!(cache.complete_with_detail(&meshes, &actor, &details, 4).len(), 4);
        for i in [0, 1, 2, 6] { assert!(cache.shapes.contains_key(&candidate(i).2)); }
        assert_eq!(cache.detail_limited, Some(true));
        let mut scene = rays::Scene::default();
        scene.set(cache.complete_with_detail(&meshes, &actor, &details, 8));
        let previous = scene.clone();
        details.swap(1, 4);
        details.swap(5, 6);
        scene.set(cache.complete_with_detail(&meshes, &actor, &details, 8));
        assert!(previous.same_snapshot(&scene));
        assert_eq!(cache.detail_limited, Some(false));
        // The sole remaining queue may spend the entire residual budget.
        details.truncate(5);
        assert_eq!(cache.complete_with_detail(&meshes, &actor, &details, 6).len(), 6);
    }

    #[test]
    fn secondary_rail_limit_preserves_room_for_root_network() {
        let mut cache = Cache::default();
        let mut meshes = Assets::default();
        let mut long = patch();
        long.insert_indices(bevy::mesh::Indices::U32([0, 1, 2].repeat(TRACK_FACES + 1)));
        let rail = meshes.add(long);
        let root = meshes.add(patch());
        let pose = GlobalTransform::IDENTITY;
        let track = (usize::MAX, 1, (rail.id(), paint::Recipe::default()), &pose, Vec3::ONE);
        let plant = (usize::MAX, 2, (root.id(), paint::Recipe::default()), &pose, Vec3::ONE);
        let extra = [(Secondary::RailBed, track, None), (Secondary::Network, plant, None)];
        assert_eq!(cache.complete_with_detail(&meshes, &[], &extra, DETAIL_FACES).len(), 1);
        assert_eq!(cache.blocked, None);
        assert!(!cache.shapes.contains_key(&track.2));
        assert!(cache.shapes.contains_key(&plant.2));
    }

    #[test]
    fn overview_charges_compacted_faces_even_on_the_first_camera() {
        let mut meshes = Assets::default();
        let mut cliff = patch();
        cliff.insert_attribute(
            Mesh::ATTRIBUTE_POSITION,
            vec![
                [0., 0., 0.], [1., 0., 0.], [0., 1., 0.],
                [0., 0., 0.], [0., 0., 0.], [1., 0., 0.],
            ],
        );
        assert_eq!(rays::Surface::face_capacity(&cliff), Some(2));
        let mesh = meshes.add(cliff);
        let key = (mesh.id(), paint::Recipe::default());
        let pose = GlobalTransform::IDENTITY;
        let entry = (0, 0, key, &pose, Vec3::ONE);
        let mut cold = Cache::default();
        let mut warm = Cache::default();
        assert_eq!(warm.complete(&meshes, &[entry], 2).len(), 1);
        for cache in [&mut cold, &mut warm] {
            assert_eq!(cache.complete(&meshes, &[entry, entry], 1).len(), 2);
            assert_eq!(cache.shapes[&key].as_ref().unwrap().len(), 1);
            assert_eq!(cache.blocked, None);
        }
    }

    #[test]
    fn rejected_overview_keeps_only_cost_until_the_view_has_room() {
        let mut meshes = Assets::default();
        let shape = meshes.add(patch());
        let key = (shape.id(), paint::Recipe::default());
        let pose = GlobalTransform::IDENTITY;
        let entry = (0, 0, key, &pose, Vec3::ONE);
        let mut cache = Cache::default();
        let mut keep = HashSet::new();
        assert!(matches!(
            cache.assemble(&meshes, &[entry], &[], 1, 1, &mut keep),
            Err("input_bytes")
        ));
        cache.shapes.retain(|id, _| keep.contains(id));
        assert!(cache.shapes.is_empty());
        let (_, faces, bytes) = cache.rejected.unwrap();
        assert_eq!(faces, 1);
        assert!(bytes > 1);
        assert!(matches!(
            cache.assemble(&meshes, &[entry], &[], 1, bytes - 1, &mut keep),
            Err("input_bytes")
        ));
        // The second rejection did not decode the mesh into the cache.
        assert!(cache.shapes.is_empty());
        assert_eq!(cache.complete(&meshes, &[entry], 1).len(), 1);
        assert!(cache.rejected.is_none());
    }

    #[test]
    fn late_rock_blocks_the_whole_over_budget_scene_and_recovers() {
        let mut cache = Cache::default();
        let mut meshes = Assets::default();
        let hull = meshes.add(patch());
        let rock = meshes.add(patch());
        let pose = GlobalTransform::IDENTITY;
        let a = (
            0,
            0,
            (hull.id(), paint::Recipe::default()),
            &pose,
            Vec3::ONE,
        );
        let b = (
            usize::MAX,
            1,
            (rock.id(), paint::Recipe::default()),
            &pose,
            Vec3::ONE,
        );
        assert_eq!(cache.complete(&meshes, &[a, a], 1).len(), 2);
        let saved = cache.shapes[&(hull.id(), paint::Recipe::default())]
            .clone()
            .unwrap();
        assert!(cache.complete(&meshes, &[a, b], 1).is_empty());
        assert_eq!(cache.blocked, Some("face_limit"));
        assert!(!cache
            .shapes
            .contains_key(&(rock.id(), paint::Recipe::default())));
        assert_eq!(cache.complete(&meshes, &[a, b], 2).len(), 2);
        assert_eq!(cache.blocked, None);
        assert!(Arc::ptr_eq(
            &saved,
            cache.shapes[&(hull.id(), paint::Recipe::default())]
                .as_ref()
                .unwrap()
        ));
        // The cached path must also fail closed, regardless of sorting.
        assert!(cache.complete(&meshes, &[b, a], 1).is_empty());
        assert_eq!(cache.complete(&meshes, &[b], 1).len(), 1);
        assert!(!cache
            .shapes
            .contains_key(&(hull.id(), paint::Recipe::default())));
    }

    #[test]
    fn overview_has_room_for_survey_stones_and_keeps_one_blas_per_shape() {
        let mut cache = Cache::default();
        let mut meshes = Assets::default();
        let rock = meshes.add(patch());
        let pose = GlobalTransform::IDENTITY;
        let key = (rock.id(), paint::Recipe::default());
        let seen: Vec<_> = (0..12_000)
            .map(|id| (usize::MAX, id, key, &pose, Vec3::ONE))
            .collect();
        assert_eq!(cache.complete(&meshes, &seen, 1).len(), seen.len());
        assert_eq!(cache.shapes.len(), 1);
        assert!(cache.blocked.is_none());
        let first = cache.shapes[&key].clone().unwrap();
        assert_eq!(cache.complete(&meshes, &seen[..1], 1).len(), 1);
        assert!(Arc::ptr_eq(&first, cache.shapes[&key].as_ref().unwrap()));
        assert_eq!(cache.complete(&meshes, &seen, 1).len(), seen.len());
        assert!(Arc::ptr_eq(&first, cache.shapes[&key].as_ref().unwrap()));
    }

    #[test]
    fn too_many_or_malformed_instances_cannot_leave_ghosts() {
        let mut cache = Cache::default();
        let mut meshes = Assets::default();
        let obj = meshes.add(patch());
        let pose = GlobalTransform::IDENTITY;
        let entry = (0, 0, (obj.id(), paint::Recipe::default()), &pose, Vec3::ONE);
        assert_eq!(
            cache
                .complete(&meshes, &vec![entry; rays::MAX_INSTANCES], 1)
                .len(),
            rays::MAX_INSTANCES
        );
        assert!(cache
            .complete(&meshes, &vec![entry; rays::MAX_INSTANCES + 1], 1)
            .is_empty());
        assert_eq!(cache.blocked, Some("instance_limit"));
        let invalid = (0, 1, (obj.id(), paint::Recipe::default()), &pose, Vec3::NAN);
        assert!(cache.complete(&meshes, &[entry, invalid], 1).is_empty());
        assert_eq!(cache.blocked, Some("invalid_instance"));
        meshes.remove(obj.id());
        assert!(cache.complete(&meshes, &[entry], 1).is_empty());
        assert_eq!(cache.blocked, Some("missing_mesh"));
        assert!(cache.complete(&meshes, &[], 1).is_empty());
        assert!(cache.shapes.is_empty());
    }
}
