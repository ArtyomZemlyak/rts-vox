//! Read-only view of actual matter; no lifetime, random velocity or gravity here.
use super::*;
use render::model::pbr_cut::Surface as MaterialSurface;
use render::model::polygon::series::rolling;
use bevy::platform::collections::HashMap;
use std::collections::BTreeMap;
#[path = "fragments/batches.rs"]
pub(super) mod batches;
#[path = "fragments/dense.rs"]
mod dense;
#[path = "fragments/history.rs"]
pub(super) mod history;
#[path = "fragments/instancer.rs"]
pub(super) mod instancer;
#[cfg(test)]
#[path = "fragments/instancer_tests.rs"]
mod instancer_tests;
#[cfg(test)]
#[path = "fragments/lifecycle_tests.rs"]
pub(super) mod lifecycle_tests;
#[path = "fragments/picking.rs"]
pub(super) mod picking;
#[path = "fragments/slots.rs"]
mod slots;
#[derive(Component)]
pub struct Piece(u64, u64, bool);
#[derive(Component)]
pub struct Surface;
fn retained_mesh(buf: &render::geom::MeshBuf) -> Mesh {
    let mut m = super::mesh(buf); m.asset_usage |= RenderAssetUsages::MAIN_WORLD; m
}
#[derive(Default)]
pub struct Cache {
    generation: Option<u64>,
    meshes: BTreeMap<(render::model::FragmentMeshKey, u8, u8), Handle<Mesh>>,
    materials: BTreeMap<u16, Handle<StandardMaterial>>,
    metric_materials: BTreeMap<[u8; 3], Handle<StandardMaterial>>,
    chunks: BTreeMap<u64, Vec<Handle<Mesh>>>,
    slots: dense::Slots,
    tissue: witness::holdfast::Materials,
    growth: witness::holdfast::Cache,
    batches: batches::Batches,
    instancer: instancer::Instancer,
}
pub(super) fn section_kind(
    chunk: &sim_core::burst::chunk::Chunk,
    current: modding::range::RangeUnitKind,
) -> modding::range::RangeUnitKind {
    use modding::range::RangeUnitKind::*;
    match chunk.prior_kil() {
        1 => KilFactoryT1,
        2 => KilFactoryT2,
        3 => KilFactoryT3,
        _ => current,
    }
}
#[cfg(feature = "foundry")]
fn kil_tier(kind: modding::range::RangeUnitKind) -> Option<u8> {
    use modding::range::RangeUnitKind::*;
    match kind {
        KilFactoryT1 => Some(1),
        KilFactoryT2 => Some(2),
        KilFactoryT3 => Some(3),
        KilFactoryT4 => Some(4),
        _ => None,
    }
}

fn prior_authored<'a>(
    unit: &'a sim_core::blast::RangeUnit,
    prior_kil: u8,
) -> Option<&'a std::sync::Arc<voxel::unit::UnitBody>> {
    let body = unit.authored_template()?;
    #[cfg(feature = "foundry")]
    if prior_kil != 0
        && kil_tier(unit.kind).is_some_and(|current| prior_kil < current)
        && sim_core::blast::foundry::kind_of(body) == Some(unit.kind)
    {
        let kind = match prior_kil {
            1 => modding::range::RangeUnitKind::KilFactoryT1,
            2 => modding::range::RangeUnitKind::KilFactoryT2,
            3 => modding::range::RangeUnitKind::KilFactoryT3,
            _ => unit.kind,
        };
        return sim_core::blast::foundry::template(kind);
    }
    #[cfg(not(feature = "foundry"))]
    let _ = prior_kil;
    Some(body)
}

pub(super) fn section_authored<'a>(
    unit: &'a sim_core::blast::RangeUnit,
    chunk: &sim_core::burst::chunk::Chunk,
) -> Option<&'a std::sync::Arc<voxel::unit::UnitBody>> {
    prior_authored(unit, chunk.prior_kil())
}

fn section_picture(
    sim: &sim_core::blast::BlastRange,
    chunk: &sim_core::burst::chunk::Chunk,
) -> Option<&'static render::model::polygon::Pack> {
    let id = usize::from(chunk.template);
    #[cfg(feature = "foundry")]
    if chunk.prior_kil() != 0 {
        let unit = sim.units.get(id)?;
        if let Some(current) = unit.authored_template() {
            if sim_core::blast::foundry::kind_of(current) == Some(unit.kind) {
                let prior = section_authored(unit, chunk)?;
                return render::model::polygon::bound(prior);
            }
        }
    }
    unit_names::picture(sim, id)
}

// A delayed replacement still shows the previous geometry. The inspector
// must query the mode of the displayed section, not the global F3 request.
#[derive(Component)]
pub struct PolygonSection(pub u64);

fn organic(sim: &sim_core::blast::BlastRange, chunk: &sim_core::burst::chunk::Chunk) -> bool {
    chunk.segment.is_none() && chunk.prior_kil() == 0
        && witness::holdfast::supports(sim, usize::from(chunk.template))
}

fn section_geometry(
    scene: &Scene,
    chunk: &sim_core::burst::chunk::Chunk,
    stock: &voxel::unit::UnitBody,
    tint: [f32; 3],
    polygonal: bool,
    atlas: bool,
    growth: Option<&mut witness::holdfast::Cache>,
) -> Vec<(MaterialSurface, MeshBuf)> {
    use render::model::{SectionArt, SectionModel};
    let id = usize::from(chunk.template);
    let Some(unit) = scene.sim.units.get(id) else { return Vec::new() };
    let picture = section_picture(&scene.sim, chunk);
    if polygonal && picture.is_none() && organic(&scene.sim, chunk) {
        return witness::holdfast::section(&scene.sim, chunk, tint, growth);
    }
    let local;
    let (source, art) = if let Some(body) = section_authored(unit, chunk) {
        let is_prior = unit
            .authored_template()
            .is_some_and(|cur| !std::sync::Arc::ptr_eq(cur, body));
        let art = if is_prior {
            SectionArt::Plain
        } else {
            scene.sim.layout.as_ref()
                .and_then(|l| l.unit_body(id))
                .filter(|b| b.voxels.is_some() && !polygonal)
                .map_or(SectionArt::Plain, |b| SectionArt::Raster(&b.micro))
        };
        let art = if let (Some(seg), SectionArt::Raster(micro)) = (chunk.segment, &art) {
            local = render::model::segment_micro(body,usize::from(seg),micro);
            SectionArt::Raster(&local)
        } else {art};
        (body.as_ref(), art)
    } else {
        let kind = section_kind(chunk, unit.kind);
        // A rebuilt train may carry more lanes than the stock example. A
        // preserved wreck retains its own layout even after a later refit.
        let source = rolling::original(
            kind, chunk.body.as_deref().unwrap_or(&unit.body),
        ).unwrap_or(stock);
        (source, if polygonal { SectionArt::Equipped(kind) } else { SectionArt::Stock(kind) })
    };
    let model = picture.map(|pack| SectionModel {
        pack, view: render::model::polygon::View::select(polygonal, atlas),
        charred: !unit.status.alive,
    });
    render::model::range_section_geometry(source, chunk, tint, art, &scene.sim.config, model)
}

#[cfg(test)]
mod prior_kil_tests {
    use super::*;

    #[test]
    fn prior_kil_resolves_registered_template_and_pack() {
        use modding::range::RangeUnitKind::{Base, KilFactoryT1, KilFactoryT2, KilFactoryT3};
        let t1 = sim_core::blast::RangeUnit::of_kind(KilFactoryT1, [0, 0, 0]);
        let t2 = sim_core::blast::RangeUnit::of_kind(KilFactoryT2, [0, 0, 0]);
        let t3 = sim_core::blast::RangeUnit::of_kind(KilFactoryT3, [0, 0, 0]);
        let base = sim_core::blast::RangeUnit::of_kind(Base, [0, 0, 0]);
        #[cfg(feature = "foundry")]
        {
            let t1_arc = t1.authored_template().expect("foundry T1 template");
            let t2_arc = t2.authored_template().expect("foundry T2 template");
            let t3_arc = t3.authored_template().expect("foundry T3 template");
            let base_arc = base.authored_template().expect("foundry Base template");
            let prior1 = prior_authored(&t3, 1).expect("prior T1 template");
            let prior2 = prior_authored(&t3, 2).expect("prior T2 template");
            assert!(std::sync::Arc::ptr_eq(prior1, t1_arc));
            assert!(std::sync::Arc::ptr_eq(prior2, t2_arc));
            assert!(std::sync::Arc::ptr_eq(prior_authored(&t3, 0).unwrap(), t3_arc));
            assert!(std::sync::Arc::ptr_eq(prior_authored(&t3, 3).unwrap(), t3_arc));
            assert!(std::sync::Arc::ptr_eq(prior_authored(&base, 1).unwrap(), base_arc));
            if let (Some(t1_pack), Some(t3_pack)) = (
                render::model::polygon::bound(t1_arc),
                render::model::polygon::bound(t3_arc),
            ) {
                let prior_pack = render::model::polygon::bound(prior1).expect("prior T1 pack");
                assert!(std::ptr::eq(prior_pack, t1_pack));
                assert!(!std::ptr::eq(prior_pack, t3_pack));
            }
        }
        #[cfg(not(feature = "foundry"))]
        {
            let _ = (t1, t2, base);
            assert!(t3.authored_template().is_none());
            assert!(prior_authored(&t3, 1).is_none());
        }
    }
}
/// The cube colour of a range material, shared with falling bodies.
pub fn material_colour(material: u16) -> [f32; 4] {
    look::to_linear(match material {
        1 | 8 => [0.25, 0.20, 0.13],
        10 => [0.64, 0.48, 0.27],
        12 => [0.18, 0.38, 0.30],
        17 => [0.64, 0.34, 0.16],
        18 => [0.28, 0.38, 0.48],
        19 => [0.16, 0.56, 0.40],
        2 => [0.42, 0.40, 0.34],
        3 => [0.29, 0.32, 0.33],
        13 => [1.0, 0.33, 0.055],
        14 => [1.0, 0.45, 0.11],
        16 => [0.95, 0.70, 0.22],
        // Calibrated to WKM3 `FoliageCards` (`~[0.055, 0.080, 0.032]` linear) and
        // `Bark014` (`~[0.125, 0.082, 0.048]` linear) so crushed-forest debris matches living pines.
        4 => [0.260, 0.312, 0.197],
        5 => [0.388, 0.318, 0.244],
        7 => [0.23, 0.25, 0.12],
        _ => [0.33, 0.33, 0.29],
    })
}

/// Use the actual stem under a broken bough even across cell boundaries.
pub fn woodland_foliage_tone(map: Option<&modding::range::RangeLayout>, x: i32, z: i32) -> u8 {
    use modding::range::TreeSite;
    let (u, v) = if map.is_some_and(|m| m.scattered_forest) && x >= 0 && z >= 0 {
        TreeSite::covering(x as u32, z as u32, |i,j| {
            let s = TreeSite::in_cell(map, i, j)?;
            Some((s.x, s.z, (s.x as i32, s.z as i32)))
        }).unwrap_or((x, z))
    } else {
        let (tx, tz, _) = super::range_woods::stock_pine(x.div_euclid(28), z.div_euclid(28));
        if x.abs_diff(tx) <= 11 && z.abs_diff(tz) <= 11 { (tx, tz) } else { (x, z) }
    };
    render::world_props::pack::foliage_tone_index(u, v) as u8
}

pub fn tinted_foliage_colour(tone: u8) -> [f32; 4] {
    let mut base = material_colour(4);
    use render::world_props::pack::FOLIAGE_TONE_TINTS;
    let tint = FOLIAGE_TONE_TINTS[usize::from(tone) % FOLIAGE_TONE_TINTS.len()];
    base[0] *= tint[0];
    base[1] *= tint[1];
    base[2] *= tint[2];
    base
}

pub fn pos(v: [fx::Fx; 3]) -> Vec3 {
    Vec3::from(v.map(|a| a.to_f64_lossy() as f32))
}
fn piece_mesh(shape: u64, side: u8, colour: [f32; 4]) -> Mesh {
    retained_mesh(&render::model::fragment_to_mesh(shape, side, colour))
}
pub(super) fn variant_mesh_buf(variant: u8, colour: [f32; 4]) -> render::geom::MeshBuf {
    match variant {
        1..=16 => render::model::rubble_pile_to_mesh(variant - 1, colour),
        17..=24 => render::model::foliage_tuft_to_mesh(variant - 17, 1.95, colour),
        25..=32 => render::model::wood_splinter_to_mesh(variant - 25, 1.95, colour),
        33..=40 => render::model::foliage_tuft_to_mesh(variant - 33, 0.56, colour),
        41..=48 => render::model::wood_splinter_to_mesh(variant - 41, 0.56, colour),
        49..=56 => render::model::foliage_tuft_to_mesh(variant - 49, 1.05, colour),
        57..=64 => render::model::wood_splinter_to_mesh(variant - 57, 1.05, colour),
        65..=70 => render::model::debris_shard_to_mesh(variant - 65, colour),
        _ => render::model::rubble_pile_to_mesh(0, colour),
    }
}
fn loose_mesh_buf(
    f: &sim_core::burst::Fragment, variant: u8, colour: [f32; 4],
) -> render::geom::MeshBuf {
    use render::model::clod::{clod_span, clod_to_mesh, FIRST_CLOD};
    if variant >= FIRST_CLOD {
        if let Some(span) = clod_span(f.shape, f.side) {
            return clod_to_mesh(span, variant - FIRST_CLOD, colour);
        }
    } else if variant != 0 {
        return variant_mesh_buf(variant, colour);
    }
    render::model::fragment_to_mesh(f.shape, f.side, colour)
}

fn rubble_variant(f: &sim_core::burst::Fragment) -> u8 {
    if f.chunk.is_some() {
        return 0;
    }
    let mut hash = f.id.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    hash = (hash ^ (hash >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let h = hash ^ (hash >> 27);
    if f.paint.is_none() && matches!(f.material, 4 | 5) {
        let is_wood = f.material == 5;
        let sub = (h & 7) as u8;
        return match f.side {
            4 if f.shape == u64::MAX => (if is_wood { 25 } else { 17 }) + sub,
            1 => (if is_wood { 41 } else { 33 }) + sub,
            2 => (if is_wood { 57 } else { 49 }) + sub,
            _ => 0,
        };
    }
    if f.paint.is_none()
        && f.side == 4
        && f.shape == u64::MAX
        && matches!(f.material, 1 | 2 | 6 | 7 | 8)
    {
        // Stable per-piece variety, with just sixteen shared meshes per material.
        return 1 + (h & 15) as u8;
    }
    if f.paint.is_none() && matches!(f.material, 1 | 6 | 7 | 8)
        && render::model::clod::clod_span(f.shape, f.side).is_some()
    {
        use render::model::clod::{CLOD_FORMS, FIRST_CLOD};
        return FIRST_CLOD + (h % u64::from(CLOD_FORMS)) as u8;
    }
    // Single-voxel non-foliage/non-wood debris (concrete, earth, rock, armor steel,
    // painted hull chips, molten slag shrapnel): 6 deterministic chipped irregular shards.
    if f.shape.count_ones() == 1 && (f.paint.is_some() || !matches!(f.material, 4 | 5)) {
        return 65 + (h % u64::from(render::model::DEBRIS_SHARD_VARIANTS)) as u8;
    }
    0
}
pub(super) fn piece_colour_with_tone(
    f: &sim_core::burst::Fragment,
    foliage_tone: u8,
) -> [f32; 4] {
    if matches!(f.material, 13 | 14 | 16) { return material_colour(f.material); }
    if let Some(p) = f.paint {
        let part = match p[2] {
            1 => voxel::Part::Core,
            2 => voxel::Part::Engine,
            3 => voxel::Part::Weapon,
            4 => voxel::Part::Sensor,
            _ => voxel::Part::Armour,
        };
        look::to_linear(look::finish_srgb(
            look::finish_of(p[1], part),
            [0.22, 0.32, 0.27],
        ))
    } else if f.material == 4 {
        tinted_foliage_colour(foliage_tone)
    } else {
        material_colour(f.material)
    }
}
fn piece_material(
    mat: u16,
    cached: &mut BTreeMap<u16, Handle<StandardMaterial>>,
    materials: &mut Assets<StandardMaterial>,
) -> Handle<StandardMaterial> {
    cached
        .entry(mat)
        .or_insert_with(|| {
            materials.add(StandardMaterial {
                emissive: if matches!(mat, 13 | 14 | 16) { LinearRgba::rgb(2.0, 0.3, 0.025) } else { LinearRgba::BLACK },
                metallic: if mat == 3 { 0.65 } else { 0.0 },
                perceptual_roughness: if mat == 3 { 0.63 } else { 0.95 },
                ..default()
            })
        })
        .clone()
}
// Handoff has a separate bounded reserve. The previous hull disappears in
// the same tick, often *after* scores of small pieces in the physical array.
// Never let those pieces consume the budget for its replacement.
const MAX_PBR_BYTES_PER_FRAME: usize = 6 * 1024 * 1024;
const MAX_HEAVY_SECTIONS_PER_FRAME: usize = 4;
const MAX_SECTION_BUILD_TIME_US: u64 = 1_500;

// A rail cut is generated from the live selected cells. There is no
// pre-sliced VXM2 triangle list to count. Reserve a full frame for a
// detached body or the exposed face budget for a chip, then charge the
// actual shell and cut buffers before admitting any further uploads.
fn rail_reservation(cells: usize, whole_body: bool) -> usize {
    if whole_body {
        MAX_PBR_BYTES_PER_FRAME
    } else {
        cells.max(1).saturating_mul(rolling::MAX_CAP_BYTES_PER_CELL)
            .min(MAX_PBR_BYTES_PER_FRAME)
    }
}

fn rail_upload_bytes(surfaces: &[(MaterialSurface, MeshBuf)]) -> usize {
    surfaces.iter().map(|(_, b)| b.pos.len() * 64 + b.idx.len() * 4).sum()
}

#[derive(Default)]
struct SectionBudget {
    pbr_bytes: usize,
    work: usize,
    transfers: usize,
    cells: usize,
    swap_work: usize,
    sections_built: usize,
    heavy_sections_built: usize,
    build_us: u64,
}

impl SectionBudget {
    // A user switching F3 on an existing wreck should see its pieces
    // change with the badge, even when the main section is last in the array.
    // Account for small sections with the same minimum work as a cold
    // mesh. An unrelated piece-count ceiling would leave the last wheel
    // or foot in the previous view despite unused capacity.
    fn swap(&mut self, cells: usize) -> bool {
        let work = cells.max(64);
        if work > u16::MAX as usize - self.swap_work {
            return false;
        }
        self.swap_work += work;
        true
    }

    fn admit(&mut self, work: usize, handoff: Option<usize>) -> bool {
        if let Some(n) = handoff {
            // At least one rig, up to 13 groups and one u16 cell index space.
            if self.transfers < 13 && self.cells + n <= u16::MAX as usize {
                self.transfers += 1;
                self.cells += n;
                return true;
            }
        }
        if self.work + work > 1024 {
            return false;
        }
        self.work += work;
        true
    }

    /// Cap per-frame synchronous `section_geometry()` / PBR mesh uploads so
    /// massive flagship explosions drain smoothly across frames instead of
    /// spiking `fragments_ms`. Always admits the first section (`sections_built == 0`)
    /// so no single oversized wreck can ever starve.
    fn exceeds_frame_cap(
        &self,
        bytes: usize,
        heavy: bool,
        is_switch: bool,
        time_budget_us: Option<u64>,
    ) -> bool {
        if self.sections_built == 0 {
            return false;
        }
        if bytes > 0 && self.pbr_bytes > 0 && self.pbr_bytes + bytes > MAX_PBR_BYTES_PER_FRAME {
            return true;
        }
        if heavy && !is_switch && self.heavy_sections_built >= MAX_HEAVY_SECTIONS_PER_FRAME {
            return true;
        }
        time_budget_us.is_some_and(|limit| self.build_us >= limit)
    }

    fn record_section_build(&mut self, bytes: usize, heavy: bool, elapsed: std::time::Duration) {
        self.pbr_bytes += bytes;
        self.sections_built += 1;
        if heavy {
            self.heavy_sections_built += 1;
        }
        self.build_us = self.build_us.saturating_add(elapsed.as_micros() as u64);
    }
}

#[test]
fn view_swap_covers_the_fine_wreck_once_and_does_not_consume_birth_work() {
    let mut budget = SectionBudget::default();
    for _ in 0..135 { assert!(budget.swap(100)); }
    assert!(budget.swap(50022 - 13500));
    assert!(!budget.swap(50022));
    let remaining = (u16::MAX as usize - 50022) / 64;
    for _ in 0..remaining { assert!(budget.swap(1)); }
    assert!(!budget.swap(1));
    assert!(budget.admit(512, Some(50022)));
    assert!(budget.admit(512, None));
    assert!(budget.admit(512, None));
    assert!(!budget.admit(64, None));
}

#[test]
fn mixed_section_swap_keeps_the_last_rigid_group_in_the_same_frame() {
    let mut budget = SectionBudget::default();
    // A conservative upper bound for the three simultaneous wrecks.
    for _ in 0..279 { assert!(budget.swap(1)); }
    for cells in [5871, 10432, 6896] { assert!(budget.swap(cells)); }
    assert!(!budget.swap(u16::MAX as usize));
}

#[cfg(test)]
#[test]
fn handoff_survives_saturated_panel_work_without_an_unbounded_burst() {
    for rig in [
        vec![4262, 402, 438, 419, 438],
        vec![3544, 5894],
        vec![3408, 288, 133, 98, 288, 133, 98, 288, 133, 98, 288, 133, 98],
    ] {
        let mut budget = SectionBudget::default();
        for _ in 0..16 { assert!(budget.admit(64, None)); }
        assert!(!budget.admit(64, None));
        for n in rig { assert!(budget.admit(n.min(512), Some(n))); }
        assert!(!budget.admit(512, Some(65535)));
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw(
    mut commands: Commands,
    scene: Res<Scene>,
    visual: Res<moving::Visual>,
    art: Res<WitnessArt>,
    mut cache: Local<Cache>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut old: Query<(Entity, &Piece, &mut Transform)>,
    gpu_input: Option<ResMut<render::fragment_gpu::FragmentGpuInput>>,
    batching: Option<Res<batches::Enabled>>,
    lab: Option<Res<laboratory::Laboratory>>,
    batch_entities: Query<Entity, With<batches::RestingBatch>>,
    mut metric_log: Local<Option<(u64,u8,u32)>>,
    geometry: Option<Res<PolygonModels>>,
    pbr_assets: (Option<Res<model_atlas::Atlas>>, Option<ResMut<model_atlas::PbrMaterialBank>>, Option<ResMut<Assets<Image>>>),
    mut feedback: Option<ResMut<ModelFeedback>>,
) {
    let (atlas, mut pbr_mats, mut images) = pbr_assets;
    let use_models = geometry.is_some_and(|g| g.0);
    let mode = lab.as_ref().map_or(0, |l| l.metric_mode());
    let diagnostic = mode > 0;
    let fragments = &scene.sim.matter.debris.fragments;
    let alpha = scene.visual_fraction();
    let mut section_budget = SectionBudget::default();

    let restored = cache.generation.replace(scene.generation) != Some(scene.generation);
    if restored { cache.growth.clear(); }
    let use_gpu = gpu_input.is_some();
    if let Some(mut gpu) = gpu_input {
        for e in &batch_entities {
            commands.entity(e).despawn();
        }
        let Cache {
            instancer,
            slots,
            chunks,
            ..
        } = &mut *cache;
        let chunk_indices =
            instancer.sync_with_change(&scene, scene.paused && scene.is_changed(), mode, alpha, &mut gpu);
        slots.align_indices(fragments, chunk_indices);
        for slot in slots.retired.drain(..) {
            if old.contains(slot.entity) {
                commands.entity(slot.entity).despawn();
            }
            chunks.remove(&slot.id);
        }
        slots.prepare_indices(
            fragments,
            chunk_indices,
            &scene.sim.units,
            &visual.fragments,
            alpha,
            |entity| old.as_readonly().contains(entity),
        );
    } else {
        let Cache {
            batches,
            materials: cached,
            slots,
            ..
        } = &mut *cache;
        let mut update = || {
            batches.update(
                batching.is_some(),
                mode,
                &scene,
                &visual,
                &mut commands,
                &mut meshes,
                &mut materials,
                cached,
                |e| batch_entities.contains(e),
            );
        };
        let mut align = || slots.align(fragments);
        if let Some(pool) =
            bevy::tasks::ComputeTaskPool::try_get().filter(|_| fragments.len() >= 2048)
        {
            pool.scope(|scope| {
                scope.spawn(async move { align() });
                update();
            });
        } else {
            update();
            align();
        }
        {
            let Cache { slots, chunks, .. } = &mut *cache;
            for slot in slots.retired.drain(..) {
                if old.contains(slot.entity) {
                    commands.entity(slot.entity).despawn();
                }
                chunks.remove(&slot.id);
            }
        }
        let Cache { slots, batches, .. } = &mut *cache;
        slots.prepare(
            fragments,
            &scene.sim.units,
            &visual.fragments,
            alpha,
            &batches.flags,
            |entity| old.as_readonly().contains(entity),
            bevy::tasks::ComputeTaskPool::try_get().map(|pool| &**pool),
        );
    }

    // Workers touch only their render slots and read-only physics/queries.
    // Asset and entity changes keep the original physical fragment order.
    let Cache {
        slots,
        chunks,
        meshes: cached_meshes,
        materials: cached_materials,
        metric_materials,
        instancer,
        tissue,
        growth,
        ..
    } = &mut *cache;
    for (entry_idx, entry) in slots.entries.iter_mut().enumerate() {
        let f = if use_gpu {
            &fragments[instancer.chunk_indices()[entry_idx]]
        } else {
            &fragments[entry_idx]
        };
        // The aligned entry follows the same fragment ID through deferred
        // uploads, metric materials and F3 reskins. Never reheat saved debris.
        let heat = if f.chunk.is_some() {
            if restored { entry.born = Some(u32::MAX); }
            let born = *entry.born.get_or_insert(scene.sim.tick);
            model_atlas::heat_bucket(Some(born), scene.sim.tick)
        } else { None };
        // Grid ownership survives a voxel-mode birth or a switch from 3D.
        // On unchanged voxel frames keep the fast path without repolling
        // registrations for all debris.
        let binding = f.chunk.as_ref()
            .filter(|_| use_models || matches!(entry.prepared, dense::Prepared::Replace(..))
                || entry.slot.as_ref().is_some_and(|s| s.appearance.as_ref().is_some_and(|a| a.polygonal)));
        let picture = binding.and_then(|c| section_picture(&scene.sim, c));
        let equipped = binding.is_some_and(|chunk| {
            let Some(unit) = scene.sim.units.get(usize::from(chunk.template)) else { return false };
            section_authored(unit, chunk).is_none()
                && render::model::polygon::series::available(section_kind(chunk, unit.kind))
        });
        let fungal = picture.is_none() && binding.is_some_and(|chunk| organic(&scene.sim, chunk));
        let polygonal = use_models && (picture.is_some() || equipped || fungal);
        let colour_key = diagnostic.then(|| laboratory::metric_quantize(laboratory::fragment_metric_colour(f, &scene.sim, mode)));
        let diagnostic_material = colour_key.map(|key| laboratory::fragment_metric_material(key, metric_materials, &mut materials));
        // A view change must not wait behind physical section mesh work. These
        // meshes belong to this section: swap only their colour arrays and keep
        // positions/indices, clipping source and the real paint for restoration.
        if let Some(slot) = entry.slot.as_mut().filter(|slot| old.contains(slot.entity)) {
            if let Some(appearance) = &mut slot.appearance {
                // Power off detached parts even when their replacement mesh
                // waits for budget. Keep diagnostic material restoration cold too.
                if matches!(entry.prepared, dense::Prepared::Replace((_, true), _)) && !slot.key.1 {
                    for (&child, original) in slot.children.iter().zip(&mut appearance.materials) {
                        let burned = if fungal && appearance.polygonal {
                            tissue.burned_for(original)
                        } else {
                            pbr_mats.as_deref().and_then(|bank| bank.burned_for(original))
                        };
                        if let Some(burned) = burned {
                            *original = burned;
                            if !diagnostic {
                                commands.entity(child).insert(MeshMaterial3d(original.clone()));
                            }
                        }
                    }
                }
                if let Some(bank) = pbr_mats.as_deref().filter(|_| appearance.polygonal) {
                    for (&child, original) in slot.children.iter().zip(&mut appearance.materials) {
                        if let Some(next) = bank.cooling(original, heat) {
                            *original = next;
                            if !diagnostic {
                                commands.entity(child).insert(MeshMaterial3d(original.clone()));
                            }
                        }
                    }
                }
                if slot.diagnostic != diagnostic {
                    if diagnostic {
                        for handle in chunks.get(&f.id).into_iter().flatten() {
                            if let Some(mut mesh) = meshes.get_mut(handle) {
                                if let Some(bevy::mesh::VertexAttributeValues::Float32x4(col)) = mesh.attribute_mut(Mesh::ATTRIBUTE_COLOR) {
                                    let original = std::mem::replace(col, vec![[1.0; 4]; col.len()]);
                                    appearance.colours.push((handle.clone(), original));
                                }
                            }
                        }
                    } else {
                        for (handle, original) in appearance.colours.drain(..) {
                            if let Some(mut mesh) = meshes.get_mut(&handle) { mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, original); }
                        }
                    }
                }
                if slot.diagnostic != diagnostic || slot.colour != colour_key {
                    for (&child, original) in slot.children.iter().zip(&appearance.materials) {
                        commands.entity(child).insert(MeshMaterial3d(diagnostic_material.as_ref().unwrap_or(original).clone()));
                    }
                    slot.diagnostic = diagnostic;
                    slot.colour = colour_key;
                }
            }
        }
        let mut reskin = None;
        let mut switch = false;
        if let Some(slot) = &entry.slot {
            switch = slot.appearance.as_ref().is_some_and(|a| a.polygonal != polygonal);
            if (slot.diagnostic != diagnostic || switch)
                && matches!(entry.prepared, dense::Prepared::Existing(_)) {
                // Entry::prepare already sampled this tick. Preserve both the
                // interpolated pose and its history across a mesh-only swap.
                reskin = Some(slot.sampled_pose());
                entry.prepared = dense::Prepared::Replace(slot.key, dense::transform(f));
            }
        }
        let (piece_key, current) = match entry.prepared {
            dense::Prepared::Existing(next) => {
                let slot = entry.slot.as_mut().unwrap();
                if slot.colour != colour_key {
                    if let Some(mat) = &diagnostic_material {
                        if slot.children.is_empty() { commands.entity(slot.entity).insert(MeshMaterial3d(mat.clone())); }
                        for &child in &slot.children { commands.entity(child).insert(MeshMaterial3d(mat.clone())); }
                    }
                    slot.colour = colour_key;
                }
                if let Some(transform) = next {
                    if let Ok((_, p, mut tr)) = old.get_mut(slot.entity) {
                        debug_assert_eq!((p.0, p.1, p.2), (f.id, slot.key.0, slot.key.1));
                        tr.set_if_neq(transform);
                    }
                }
                continue;
            }
            dense::Prepared::Batched => {
                if let Some(slot) = entry.slot.take() {
                    if old.contains(slot.entity) {
                        commands.entity(slot.entity).despawn();
                    }
                    chunks.remove(&f.id);
                }
                continue;
            }
            dense::Prepared::Replace(key, current) => (key, current),
        };
        // A resting exact join rebases the centre while retaining every world
        // cell. Interpolating from the old owner's centre would move the whole
        // new shape sideways for one tick after its donors disappeared.
        let previous = (!f.resting)
            .then(|| visual.fragments.get(&f.id).copied())
            .flatten();
        let transform = reskin.map_or_else(
            || slots::interpolate(current, previous, alpha),
            |(shown, _)| shown,
        );
        let mesh_work = f.chunk.as_ref().map_or(0, |c| {
            if c.body.is_some() {
                512
            } else {
                c.cells.len().clamp(64, 512)
            }
        });
        // A pending charred/rebuilt section keeps its current mesh and follows
        // physics until the bounded mesh builder can replace it atomically.
        let handoff = f.chunk.as_ref().zip(picture).and_then(|(c, pack)| {
            ((entry.slot.is_none() || switch) && pack.carries_rigid(c.segment, c.cells.len()))
                .then_some(c.cells.len())
        });
        // Charge the worst-case upload (three 64-byte vertices and three
        // u32 indices) plus a per-frame section count and live wall-clock cap.
        // Always permit the first oversized mesh so it cannot starve.
        let bytes = f.chunk.as_ref().zip(picture).filter(|(_, p)| polygonal && p.is_pbr())
            .map_or(0, |(c, p)| p.pbr_section_bytes(
                c.segment, &c.cells, c.body.as_deref(),
            ));
        let rail = f.chunk.as_ref().filter(|c| {
            polygonal && equipped && picture.is_none()
                && scene.sim.units.get(usize::from(c.template))
                    .is_some_and(|unit| section_kind(c, unit.kind).rail_car())
        });
        let reserve = rail.map_or(bytes, |c| rail_reservation(c.cells.len(), c.body.is_some()));
        let heavy_section = reserve > 0 || handoff.is_some();
        let time_budget_us = (!scene.paused && scene.out.is_none())
            .then_some(MAX_SECTION_BUILD_TIME_US);
        let deferred = f.chunk.is_some()
            && section_budget.exceeds_frame_cap(reserve, heavy_section, switch, time_budget_us);
        let swapping = !deferred && switch && f.chunk.as_ref().is_some_and(|c| section_budget.swap(c.cells.len()));
        if deferred || (!swapping && f.chunk.is_some() && !section_budget.admit(mesh_work, handoff)) {
            if switch {
                if let Some(status) = feedback.as_deref_mut().filter(|s| s.target.is_some()) {
                    status.waiting_sections = true;
                }
            }
            if let Some(slot) = &entry.slot {
                if let Ok((_, _, mut tr)) = old.get_mut(slot.entity) {
                    tr.set_if_neq(transform);
                }
            }
            continue;
        }
        if let Some(slot) = entry.slot.take() {
            let entity = slot.entity;
            if old.contains(entity) {
                commands.entity(entity).despawn();
            }
            chunks.remove(&f.id);
        }
        if let Some(chunk) = &f.chunk {
            let Some(unit) = scene.sim.units.get(usize::from(chunk.template)) else { continue };
            let build_start = std::time::Instant::now();
            let dead = !unit.status.alive;
            let kind = section_kind(chunk, unit.kind);
            let template = &art.pristine[kind.index()];
            let tint = witness::body_tint(
                scene
                    .sim
                    .battle_mode()
                    .then(|| scene.sim.allied(chunk.template as usize)),
                chunk.template as usize,
            );
            let mut handles = Vec::new();
            let mut children = Vec::new();
            let mut uploaded = bytes;
            let mut appearance = slots::Appearance { polygonal, colours: Vec::new(), materials: Vec::new() };
            let entity = commands
                .spawn((
                    Piece(f.id, chunk.hash(), dead),
                    transform,
                    Visibility::default(),
                ))
                .with_children(|parent| {
                    // Keep the paint and damage per finish, then issue one
                    // surface for this independently moving section.
                    let is_pbr_pic = picture.is_some_and(|p| p.is_pbr());
                    let batch = atlas.as_deref().filter(|_| polygonal && picture.is_some() && !is_pbr_pic);
                    let mut surfaces = section_geometry(
                        &scene, chunk, template, tint, polygonal, batch.is_some(), Some(&mut *growth),
                    );
                    if rail.is_some() {
                        uploaded = rail_upload_bytes(&surfaces);
                    }
                    if dead {
                        for (finish, buf) in &mut surfaces {
                            match *finish {
                                MaterialSurface::Shell(_) => wreck::charred_pbr(buf),
                                MaterialSurface::Finish(k) => wreck::charred(buf, k),
                                MaterialSurface::Energy(_) | MaterialSurface::Cut => {}
                            }
                        }
                    }
                    if batch.is_some() && surfaces.len() > 1 {
                        let mut merged = model_atlas::buffer(surfaces.iter().map(|(_,b)| b));
                        for (_, buf) in &mut surfaces {
                            model_atlas::append(&mut merged, buf);
                        }
                        surfaces.clear();
                        surfaces.push((MaterialSurface::Finish(0), merged));
                    }
                    for (finish, mut buf) in surfaces {
                        let original = diagnostic.then(|| {
                            std::mem::replace(&mut buf.col, vec![[1.0; 4]; buf.pos.len()])
                        });
                        let is_pbr_surf = !matches!(finish, MaterialSurface::Finish(_));
                        let handle = if is_pbr_surf {
                            let mut mesh = model_atlas::into_pbr_mesh(buf);
                            mesh.asset_usage |= RenderAssetUsages::MAIN_WORLD;
                            meshes.add(mesh)
                        } else if batch.is_some() {
                            let mut mesh = model_atlas::into_mesh(buf);
                            mesh.asset_usage |= RenderAssetUsages::MAIN_WORLD;
                            meshes.add(mesh)
                        } else {
                            meshes.add(retained_mesh(&buf))
                        };
                        if let Some(original) = original { appearance.colours.push((handle.clone(), original)); }
                        handles.push(handle.clone());
                        let original_material = if polygonal && fungal {
                            let MaterialSurface::Finish(k) = finish else { unreachable!() };
                            tissue.get(k, dead, &mut materials, images.as_deref_mut())
                        } else if is_pbr_surf {
                            pbr_mats
                                .as_deref_mut()
                                .zip(images.as_deref_mut())
                                .and_then(|(bank, imgs)| bank.surface_at(finish, model_atlas::PbrState::detached(dead), heat, imgs, &mut materials))
                                .unwrap_or_else(|| {
                                    if dead {
                                        art.burned_materials[look::Finish::Plate as usize].clone()
                                    } else {
                                        art.materials[look::Finish::Plate as usize].clone()
                                    }
                                })
                        } else if let Some(atlas) = batch {
                            if dead { atlas.burned.clone() } else { atlas.clean.clone() }
                        } else {
                            let MaterialSurface::Finish(k) = finish else { unreachable!() };
                            let bank = if dead { &art.burned_materials } else { &art.materials };
                            bank[k].clone()
                        };
                        // Keep the canonical state handle for cooling and metric restore.
                        // sync_armor resolves the final visible shell after these swaps.
                        appearance.materials.push(original_material.clone());
                        let mut child = parent.spawn((
                            Surface,
                            Mesh3d(handle),
                            MeshMaterial3d(diagnostic_material.as_ref().unwrap_or(&original_material).clone()),
                            Transform::default(),
                        ));
                        if polygonal && fungal && !dead && witness::holdfast::transmitted(finish) {
                            child.insert(bevy::light::TransmittedShadowReceiver);
                        }
                        if f.mass_g == 0 { child.insert(super::reflectors::Massless); }
                        children.push(child.id());
                    }
                })
                .id();
            let mut slot = slots::Slot::new(entity, piece_key, f, current, transform);
            if let Some((_, previous_rotation)) = reskin {
                slot.resume_rotation(previous_rotation);
            }
            slot.diagnostic = diagnostic; slot.colour = colour_key; slot.children = children;
            slot.appearance = Some(Box::new(appearance));
            entry.slot = Some(slot);
            if polygonal {
                commands.entity(entity).insert(PolygonSection(f.id));
            }
            if picture.is_some() || equipped || fungal {
                commands.entity(entity).insert(model_grid::Section(f.id));
            }
            chunks.insert(f.id, handles);
            section_budget.record_section_build(uploaded, heavy_section, build_start.elapsed());
            continue;
        }
        let variant = rubble_variant(f);
        let tone_key = if !diagnostic && f.material == 4 && f.paint.is_none() {
            woodland_foliage_tone(scene.sim.layout.as_ref(), f.position.x.to_int_trunc(), f.position.z.to_int_trunc())
        } else {
            0
        };
        let colour = if diagnostic { [1.0; 4] } else { piece_colour_with_tone(f, tone_key) };
        let key = (
            (f.material, f.shape, f.side, f.paint),
            variant | if diagnostic { 128 } else { 0 },
            tone_key,
        );
        let mesh = cached_meshes
            .entry(key)
            .or_insert_with(|| {
                meshes.add(if variant == 0 {
                    piece_mesh(f.shape, f.side, colour)
                } else {
                    let mut buf = loose_mesh_buf(f, variant, colour);
                    if diagnostic {
                        buf.col.fill([1.0; 4]);
                    }
                    retained_mesh(&buf)
                })
            })
            .clone();
        let material = diagnostic_material.unwrap_or_else(|| piece_material(f.material, cached_materials, &mut materials));
        let entity = commands
            .spawn((
                Piece(f.id, 0, false),
                Surface,
                Mesh3d(mesh),
                MeshMaterial3d(material),
                transform,
            ))
            .id();
        if f.mass_g == 0 { commands.entity(entity).insert(super::reflectors::Massless); }
        let mut slot = slots::Slot::new(entity, piece_key, f, current, transform);
        slot.diagnostic = diagnostic; slot.colour = colour_key;
        entry.slot = Some(slot);
    }
    let key=(scene.generation,mode,scene.sim.tick/5);
    if scene.out.is_some() && mode>0 && *metric_log!=Some(key) {
        let individual=slots.entries.iter().filter(|entry|entry.slot.as_ref().is_some_and(|slot|slot.diagnostic)).count();
        let batched=if use_gpu { instancer.live_count() } else { cache.batches.flags.iter().filter(|&&v|v).count() };
        println!("METRIC_COVERAGE tick={} mode={mode} paused={} total={} individual={individual} batched={batched} pending={} units={} terrain_global=true",scene.sim.tick,scene.paused,fragments.len(),fragments.len().saturating_sub(individual+batched),scene.sim.units.len());
        *metric_log=Some(key);
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn irregular_rubble_has_closed_faces_fixed_bounds_and_the_same_triangle_budget() {
        let mut variants = Vec::new();
        for variant in 0..16 {
            let buf = render::model::rubble_pile_to_mesh(variant, [0.3, 0.2, 0.1, 1.0]);
            assert_eq!(buf.idx.len(), 44 * 3);
            assert!(!variants.contains(&buf.pos), "duplicate rubble variant");
            variants.push(buf.pos.clone());
            let mut low = Vec3::splat(f32::INFINITY);
            let mut high = Vec3::splat(f32::NEG_INFINITY);
            let mut edges = BTreeMap::new();
            for p in &buf.pos {
                low = low.min(Vec3::from(*p));
                high = high.max(Vec3::from(*p));
            }
            assert!((low - Vec3::splat(-1.99)).abs().max_element() < 0.0001);
            assert!((high - Vec3::splat(1.99)).abs().max_element() < 0.0001);
            for triangle in buf.idx.chunks_exact(3) {
                let p = [triangle[0], triangle[1], triangle[2]]
                    .map(|i| Vec3::from(buf.pos[i as usize]));
                let cross = (p[1] - p[0]).cross(p[2] - p[0]);
                assert!(cross.is_finite() && cross.length_squared() > 0.00001);
                let normal = Vec3::from(buf.nrm[triangle[0] as usize]);
                assert!(cross.normalize().dot(normal) > 0.999);
                for [a, b] in [[0, 1], [1, 2], [2, 0]] {
                    let a = p[a].to_array().map(f32::to_bits);
                    let b = p[b].to_array().map(f32::to_bits);
                    let (key, direction) = if a < b { ((a, b), 1) } else { ((b, a), -1) };
                    let entry = edges.entry(key).or_insert((0, 0));
                    entry.0 += 1;
                    entry.1 += direction;
                }
            }
            assert!(edges
                .values()
                .all(|&(count, direction)| count == 2 && direction == 0));
        }
    }
    #[test]
    fn rubble_variants_are_bounded_stable_and_leave_unit_fragments_intact() {
        let mut f = sim_core::burst::Fragment {
            id: 0,
            position: phys_v3_zero(),
            velocity: phys_v3_zero(),
            material: 1,
            paint: None,
            mm: 100,
            basis: [phys_v3(1, 0, 0), phys_v3(0, 1, 0), phys_v3(0, 0, 1)],
            mass_g: 1,
            count: 64,
            shape: u64::MAX,
            side: 4,
            chunk: None,
            held: 0,
            resting: true,
        };
        let mut seen = std::collections::BTreeSet::new();
        for id in 0..4096 {
            f.id = id;
            let variant = rubble_variant(&f);
            assert!((1..=16).contains(&variant));
            seen.insert(variant);
            f.count = 4096;
            assert_eq!(rubble_variant(&f), variant);
            f.resting = false;
            assert_eq!(rubble_variant(&f), variant);
            f.resting = true;
        }
        assert_eq!(seen.len(), 16);
        f.paint = Some([1, 0, 0]);
        assert_eq!(rubble_variant(&f), 0);
        f.paint = None;
        f.material = 3;
        assert_eq!(rubble_variant(&f), 0);
        f.material = 1;
        f.shape = 15;
        assert_eq!(rubble_variant(&f), 0);
    }
    #[test]
    fn solid_piles_and_single_voxels_have_cubic_surfaces() {
        let mesh = piece_mesh(u64::MAX, 4, [1.0; 4]);
        assert_eq!(mesh.indices().unwrap().len() / 3, 12);
        // Sixty-four independent cubes used to submit 768 triangles.
        let buf = render::model::fragment_to_mesh(u64::MAX, 4, [1.0; 4]);
        for tri in buf.idx.chunks_exact(3) {
            let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| Vec3::from(buf.pos[i as usize]));
            let normal = Vec3::from(buf.nrm[tri[0] as usize]);
            assert!((b - a).cross(c - a).dot(normal) > 0.0);
            let centre = (a + b + c) / 3.0;
            assert!(centre.dot(normal) > 1.0, "an internal face survived");
        }
        let shard = piece_mesh(1, 1, [1.0; 4]);
        assert_eq!(shard.indices().unwrap().len() / 3, 12);
        let normals = shard
            .attribute(Mesh::ATTRIBUTE_NORMAL)
            .unwrap()
            .as_float3()
            .unwrap();
        assert!(normals
            .iter()
            .all(|n| n.iter().filter(|v| v.abs() > 0.001).count() == 1));
    }
    #[test]
    fn saturated_pile_mesh_matches_physical_bounds() {
        for (shape, side, count) in [(1, 2, 1), (u64::MAX, 4, 64), (u64::MAX, 4, 4096)] {
            for mm in [100, 200] {
                let f = sim_core::burst::Fragment {
                    id: 1,
                    position: phys_v3_zero(),
                    velocity: phys_v3_zero(),
                    material: 3,
                    paint: None,
                    mm,
                    basis: [phys_v3(1, 0, 0), phys_v3(0, 1, 0), phys_v3(0, 0, 1)],
                    mass_g: 1,
                    count,
                    shape,
                    side,
                    chunk: None,
                    held: 0,
                    resting: true,
                };
                let mesh = piece_mesh(shape, side, [1.0; 4]);
                let points = mesh
                    .attribute(Mesh::ATTRIBUTE_POSITION)
                    .unwrap()
                    .as_float3()
                    .unwrap();
                let mut lo = Vec3::splat(f32::INFINITY);
                let mut hi = Vec3::splat(f32::NEG_INFINITY);
                for p in points {
                    let p = Vec3::from(*p) * render::model::fragment_scale(&f);
                    lo = lo.min(p);
                    hi = hi.max(p);
                }
                let (low, high) = f.bounds();
                let v = |p: [fx::Fx; 3]| Vec3::from(p.map(|v| v.to_f64_lossy() as f32));
                assert!((lo - v(low)).abs().max_element() < 0.0001, "count={count}");
                assert!((hi - v(high)).abs().max_element() < 0.0001, "count={count}");
            }
        }
    }
    fn phys_v3(x: i32, y: i32, z: i32) -> sim_core::damage::V3 {
        sim_core::damage::V3::new(
            fx::Fx::from_int(x),
            fx::Fx::from_int(y),
            fx::Fx::from_int(z),
        )
    }
    fn phys_v3_zero() -> sim_core::damage::V3 {
        phys_v3(0, 0, 0)
    }

    #[test]
    fn rail_shell_fragments_reserve_early_and_charge_both_pbr_buffers() {
        let mut shell = MeshBuf::default();
        shell.pos.resize(3, [0.; 3]);
        shell.idx.extend([0, 1, 2]);
        let mut cut = MeshBuf::default();
        cut.pos.resize(20, [0.; 3]);
        cut.idx.resize(30, 0);
        let surfaces = [(MaterialSurface::Shell(rolling::ATLAS), shell), (MaterialSurface::Cut, cut)];
        let uploaded = rail_upload_bytes(&surfaces);
        assert_eq!(uploaded, 204 + 5 * 280);
        let mut budget = SectionBudget::default();
        let body = rail_reservation(0, true);
        let chip = rail_reservation(1, false);
        assert!(!budget.exceeds_frame_cap(body, true, true, None));
        assert!(chip > uploaded && chip < body);
        budget.record_section_build(uploaded, true, std::time::Duration::ZERO);
        assert!(budget.exceeds_frame_cap(body, true, true, None));
        assert!(!budget.exceeds_frame_cap(chip, true, true, None));
    }

    #[test]
    fn section_budget_caps_pbr_bytes_count_and_live_build_time_without_starving_first_mesh() {
        use std::time::Duration;
        // 1. Oversized first PBR mesh is admitted; second mesh exceeding 6 MB defers cleanly.
        let mut budget = SectionBudget::default();
        assert!(!budget.exceeds_frame_cap(
            10 * 1024 * 1024,
            true,
            false,
            Some(MAX_SECTION_BUILD_TIME_US),
        ));
        budget.record_section_build(10 * 1024 * 1024, true, Duration::from_micros(400));
        assert!(budget.exceeds_frame_cap(
            1024 * 1024,
            true,
            false,
            Some(MAX_SECTION_BUILD_TIME_US),
        ));
        assert!(budget.exceeds_frame_cap(
            1024 * 1024,
            true,
            true,
            Some(MAX_SECTION_BUILD_TIME_US),
        ));

        // 2. Heavy/handoff non-swap builds are capped at MAX_HEAVY_SECTIONS_PER_FRAME.
        let mut count_budget = SectionBudget::default();
        for _ in 0..MAX_HEAVY_SECTIONS_PER_FRAME {
            assert!(!count_budget.exceeds_frame_cap(0, true, false, None));
            count_budget.record_section_build(0, true, Duration::from_micros(50));
        }
        assert!(count_budget.exceeds_frame_cap(0, true, false, None));
        // F3 view swaps remain unblocked by the non-swap heavy ceiling when bytes/time allow.
        assert!(!count_budget.exceeds_frame_cap(0, true, true, None));
        // Small non-heavy panels continue using the work budget without hitting the heavy cap.
        assert!(!count_budget.exceeds_frame_cap(0, false, false, None));

        // 3. Live wall-clock time budget defers subsequent builds once exceeded.
        let mut time_budget = SectionBudget::default();
        assert!(!time_budget.exceeds_frame_cap(0, false, false, Some(MAX_SECTION_BUILD_TIME_US)));
        time_budget.record_section_build(
            0,
            false,
            Duration::from_micros(MAX_SECTION_BUILD_TIME_US + 100),
        );
        assert!(time_budget.exceeds_frame_cap(0, false, false, Some(MAX_SECTION_BUILD_TIME_US)));
        // Deterministic offline/paused mode (`None`) ignores wall-clock jitter.
        assert!(!time_budget.exceeds_frame_cap(0, false, false, None));
    }
}
