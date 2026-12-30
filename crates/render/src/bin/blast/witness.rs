//! Damage meshing runs off the frame thread; a bounded job per changed unit.
use super::*;
use render::model::polygon;
use render::model::polygon::series::rolling;
use render::model::pbr_cut::Surface;
use bevy::tasks::{block_on, poll_once, AsyncComputeTaskPool, Task};
pub(super) use sim_core::blast::read_model::geometry::Revision;
#[cfg(test)]
use sim_core::blast::read_model::geometry::View;
use sim_core::blast::read_model::geometry::{Cursor, Mesh as Snapshot, Sampling};
#[path = "witness/holdfast.rs"]
pub(super) mod holdfast;

pub(super) struct Pending {
    revision: Revision,
    publish: Option<(ModelKey, GroupMask, u64)>,
    task: Task<Vec<Built>>,
}
struct Built {
    mesh: Mesh,
    finish: Surface,
    local: Transform,
    segment: Option<usize>,
    turret: bool,
    intact: bool,
}
fn max_concurrent_mesh_jobs() -> usize {
    static LIMIT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *LIMIT.get_or_init(|| {
        std::thread::available_parallelism()
            .map(|n| (n.get() / 2).clamp(2, 6))
            .unwrap_or(2)
    })
}

pub(super) const TINT_BUCKETS: usize = 4;

pub(super) fn tint_bucket(allied: Option<bool>, id: usize) -> u8 {
    match allied {
        Some(true) => 0,
        Some(false) => 1,
        None if id == 0 => 2,
        None => 3,
    }
}

pub(super) fn tint_of_bucket(bucket: u8) -> [f32; 3] {
    match bucket {
        0 => [0.14, 0.30, 0.40],
        1 => [0.44, 0.17, 0.12],
        2 => [0.38, 0.34, 0.25],
        _ => [0.22, 0.32, 0.27],
    }
}

pub(super) fn body_tint(allied: Option<bool>, id: usize) -> [f32; 3] {
    tint_of_bucket(tint_bucket(allied, id))
}

#[derive(Clone, Debug)]
pub(super) struct CachedPart {
    pub(super) handle: Handle<Mesh>,
    pub(super) finish: Surface,
    pub(super) local: Transform,
    pub(super) segment: Option<usize>,
    pub(super) turret: bool,
}

// A mixed range can contain different models with the same tint and view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct ModelKey {
    pack: u8,
    view: usize,
    tint: usize,
}

impl ModelKey {
    fn new(pack: &render::model::polygon::Pack, polygonal: bool, atlas: bool, tint: u8) -> Self {
        Self {
            pack: pack.catalog_index(),
            view: if !polygonal { 0 } else if atlas { 2 } else { 1 },
            tint: usize::from(tint),
        }
    }

    fn is_polygonal(self) -> bool {
        self.view != 0
    }
}

// Root lower hull (bit 0), up to 255 moving segments (bits 1..=255), plus an
// independent `ROOT_TURRET_BIT` in `.1` when `template.turret_y != 0` so hull
// damage never invalidates untouched turrets/cannons (and vice versa).
// Segment 255 is reserved for the stock crawler cutter sentinel and stays out of range.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct GroupMask([u64; 4], u8);

impl GroupMask {
    const EMPTY: Self = Self([0; 4], 0);
    const MAX_SEGMENTS: usize = 255;
    const ROOT_TURRET_BIT: u8 = 1;

    fn slot(segment: Option<usize>) -> Option<(usize, u64)> {
        let bit = match segment {
            None => 0,
            Some(i) if i < Self::MAX_SEGMENTS => i + 1,
            _ => return None,
        };
        Some((bit / 64, 1u64 << (bit % 64)))
    }

    fn single(segment: Option<usize>) -> Self {
        let mut mask = Self::EMPTY;
        mask.insert(segment);
        mask
    }

    fn all_groups(segments: usize) -> Self {
        let mut mask = Self::single(None);
        for i in 0..segments.min(Self::MAX_SEGMENTS) {
            mask.insert(Some(i));
        }
        mask
    }

    fn all_groups_for(template: &voxel::unit::UnitBody) -> Self {
        let mut mask = Self::all_groups(template.segments.len());
        if template.turret_y != 0 {
            mask.insert_root_turret();
        }
        mask
    }

    fn is_empty(self) -> bool {
        self.0 == [0; 4] && self.1 == 0
    }

    fn contains(self, segment: Option<usize>) -> bool {
        Self::slot(segment).is_some_and(|(word, bit)| self.0[word] & bit != 0)
    }

    fn insert(&mut self, segment: Option<usize>) {
        if let Some((word, bit)) = Self::slot(segment) {
            self.0[word] |= bit;
        }
    }

    fn contains_root_turret(self) -> bool {
        self.1 & Self::ROOT_TURRET_BIT != 0
    }

    fn insert_root_turret(&mut self) {
        self.1 |= Self::ROOT_TURRET_BIT;
    }
}

impl std::ops::BitOr for GroupMask {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self {
        Self(
            [
                self.0[0] | rhs.0[0],
                self.0[1] | rhs.0[1],
                self.0[2] | rhs.0[2],
                self.0[3] | rhs.0[3],
            ],
            self.1 | rhs.1,
        )
    }
}

impl std::ops::BitOrAssign for GroupMask {
    fn bitor_assign(&mut self, rhs: Self) {
        for (dst, src) in self.0.iter_mut().zip(rhs.0) {
            *dst |= src;
        }
        self.1 |= rhs.1;
    }
}

impl std::ops::BitAnd for GroupMask {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self {
        Self(
            [
                self.0[0] & rhs.0[0],
                self.0[1] & rhs.0[1],
                self.0[2] & rhs.0[2],
                self.0[3] & rhs.0[3],
            ],
            self.1 & rhs.1,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct IntactPbrMeshKey {
    pack_index: u8,
    surface_kind: u8,
    segment: Option<usize>,
    turret: bool,
    dead: bool,
    team_tint_bits: [u32; 3],
}

impl IntactPbrMeshKey {
    fn for_surface(
        finish: Surface,
        segment: Option<usize>,
        turret: bool,
        dead: bool,
        team_tint: [f32; 3],
    ) -> Option<Self> {
        if dead {
            return None;
        }
        let (pack_index, surface_kind) = match finish {
            Surface::Shell(pack_index) => (pack_index, 0),
            Surface::Energy(pack_index) => (pack_index, 1),
            Surface::Finish(_) | Surface::Cut => return None,
        };
        Some(Self {
            pack_index,
            surface_kind,
            segment,
            turret,
            dead,
            team_tint_bits: team_tint.map(|v| if v == 0.0 { 0 } else { v.to_bits() }),
        })
    }
}

/// Shared intact `Handle<Mesh>` cache for undamaged `VXM2`/`VXM3` hero units so
/// identical intact hulls/turrets/shields share a single GPU mesh for Bevy
/// automatic instancing without duplicate intact uploads.
#[derive(Default)]
struct IntactPbrMeshCache {
    entries: std::collections::BTreeMap<IntactPbrMeshKey, Handle<Mesh>>,
}

impl IntactPbrMeshCache {
    fn get_or_insert(
        &mut self,
        key: IntactPbrMeshKey,
        mut mesh: Mesh,
        meshes: &mut Assets<Mesh>,
    ) -> Handle<Mesh> {
        if let Some(handle) = self.entries.get(&key) {
            if meshes.contains(handle) {
                return handle.clone();
            }
        }
        mesh.asset_usage |= RenderAssetUsages::MAIN_WORLD;
        let handle = meshes.add(mesh);
        self.entries.insert(key, handle.clone());
        handle
    }
}

#[derive(Default)]
struct ModelParts {
    epoch: u64,
    ready: GroupMask,
    parts: Vec<CachedPart>,
    crawler_tools_with_root: bool,
    foundry_cannons_with_root: bool,
    split_root_turret: bool,
}

impl ModelParts {
    #[cfg(test)]
    fn with_crawler_tools_with_root() -> Self {
        Self {
            crawler_tools_with_root: true,
            ..Self::default()
        }
    }

    fn clear(&mut self) {
        self.ready = GroupMask::EMPTY;
        self.parts.clear();
        self.epoch = self.epoch.wrapping_add(1);
    }

    fn configure_crawler_tools(&mut self, key: ModelKey, template: &voxel::unit::UnitBody) {
        self.set_crawler_tools_with_root(caches_foundry_crawler_tools(key, template));
        self.set_foundry_cannons_with_root(caches_foundry_cannons(key, template));
        self.set_split_root_turret(template.turret_y != 0);
    }

    fn set_crawler_tools_with_root(&mut self, enabled: bool) {
        if self.crawler_tools_with_root != enabled {
            self.clear();
            self.crawler_tools_with_root = enabled;
        }
    }

    fn set_foundry_cannons_with_root(&mut self, enabled: bool) {
        if self.foundry_cannons_with_root != enabled {
            self.clear();
            self.foundry_cannons_with_root = enabled;
        }
    }

    fn set_split_root_turret(&mut self, enabled: bool) {
        if self.split_root_turret != enabled {
            self.clear();
            self.split_root_turret = enabled;
        }
    }

    fn cache_group(&self, segment: Option<usize>) -> Option<usize> {
        cache_group_parts(
            segment,
            self.crawler_tools_with_root,
            self.foundry_cannons_with_root,
        )
    }

    fn part_in_mask(&self, mask: GroupMask, segment: Option<usize>, turret: bool) -> bool {
        let group = self.cache_group(segment);
        if self.split_root_turret && group.is_none() && turret {
            mask.contains_root_turret()
        } else {
            mask.contains(group)
        }
    }

    fn prepare(
        &mut self, meshes: &Assets<Mesh>, key: ModelKey, snapshot: &Snapshot,
        template: &voxel::unit::UnitBody,
    ) -> (GroupMask, Option<(ModelKey, GroupMask, u64)>) {
        self.validate(meshes);
        self.configure_crawler_tools(key, template);
        let reusable = reusable_groups(snapshot, template);
        (reusable & self.ready, (!reusable.is_empty()).then_some((key, reusable, self.epoch)))
    }

    fn validate(&mut self, meshes: &Assets<Mesh>) {
        if self.parts.iter().any(|p| !meshes.contains(&p.handle)) {
            self.clear();
        }
    }

    /// Keep a full pristine group when it first appears, even on a damaged
    /// checkpoint. Two simultaneous jobs can finish in either order. The
    /// first handle wins and other units reuse it without a second upload.
    /// Returns `None` if this slot was cleared or invalidated after the job
    /// started, so a partial build cannot mark `ready` with no parts behind it.
    #[cfg(test)]
    fn publish(
        &mut self,
        built: Vec<Built>,
        reusable: GroupMask,
        epoch: u64,
        meshes: &mut Assets<Mesh>,
    ) -> Option<Vec<Built>> {
        self.publish_with_pbr_cache(built, reusable, epoch, meshes, None)
    }

    fn publish_with_pbr_cache(
        &mut self,
        built: Vec<Built>,
        reusable: GroupMask,
        epoch: u64,
        meshes: &mut Assets<Mesh>,
        mut pbr_cache: Option<(&mut IntactPbrMeshCache, [f32; 3])>,
    ) -> Option<Vec<Built>> {
        if epoch != self.epoch {
            return None;
        }
        let mut unique = Vec::new();
        for mut part in built {
            if !self.part_in_mask(reusable, part.segment, part.turret) {
                unique.push(part);
            } else if !self.part_in_mask(self.ready, part.segment, part.turret) {
                let handle = if let Some((ref mut cache, tint)) = pbr_cache {
                    if let Some(key) = IntactPbrMeshKey::for_surface(
                        part.finish,
                        part.segment,
                        part.turret,
                        false,
                        tint,
                    ) {
                        cache.get_or_insert(key, part.mesh, meshes)
                    } else {
                        part.mesh.asset_usage |= RenderAssetUsages::MAIN_WORLD;
                        meshes.add(part.mesh)
                    }
                } else {
                    part.mesh.asset_usage |= RenderAssetUsages::MAIN_WORLD;
                    meshes.add(part.mesh)
                };
                self.parts.push(CachedPart {
                    handle,
                    finish: part.finish,
                    local: part.local,
                    segment: part.segment,
                    turret: part.turret,
                });
            }
        }
        self.ready |= reusable;
        Some(unique)
    }
}

pub(super) const FOUNDRY_CRAWLER_DRUM_SEG: usize = 255;
pub(super) const FOUNDRY_CRAWLER_MAST_SEG: usize = 254;
pub(super) const FOUNDRY_CRAWLER_BORE_SEG: usize = 253;
pub(super) const FOUNDRY_CANNON_1_SEG: usize = 252;
pub(super) const FOUNDRY_CANNON_0_SEG: usize = 251;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FoundryCrawlerPart {
    Hull,
    Drum,
    Mast,
    Bore,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FoundryCannonPart {
    Turret = 0,
    Cannon0 = 1,
    Cannon1 = 2,
}

#[cfg(test)]
fn cache_group(segment: Option<usize>, crawler_tools_with_root: bool) -> Option<usize> {
    cache_group_parts(segment, crawler_tools_with_root, false)
}

fn cache_group_parts(
    segment: Option<usize>,
    crawler_tools_with_root: bool,
    foundry_cannons_with_root: bool,
) -> Option<usize> {
    match segment {
        Some(FOUNDRY_CRAWLER_BORE_SEG..=FOUNDRY_CRAWLER_DRUM_SEG) if crawler_tools_with_root => {
            None
        }
        Some(FOUNDRY_CANNON_0_SEG..=FOUNDRY_CANNON_1_SEG) if foundry_cannons_with_root => None,
        other => other,
    }
}

pub(super) struct FoundryCrawlerTools {
    template: &'static std::sync::Arc<voxel::unit::UnitBody>,
    size: [u8; 3],
    owner: &'static voxel::topo::joints::Joints,
    drum_id: u8,
    mast_id: u8,
    bore_id: u8,
    drum_pivot: Vec3,
    bore_pivot: Vec3,
}

impl FoundryCrawlerTools {
    #[cfg(feature = "foundry")]
    fn build() -> Option<Self> {
        const DRUM_CENTER: [f32; 3] = [71.0, 6.5, 20.0];
        const BORE_CENTER: [f32; 3] = [44.0, 1.0, 20.0];
        let (template, plan, _) =
            sim_core::blast::foundry::export_joints(RangeUnitKind::Crawler)?;
        if !template.segments.is_empty() || template.turret_y != 0 {
            return None;
        }
        let (_, joints) = plan.iter().find(|(frame, _)| *frame == 0)?;
        if !joints.has_seams() {
            return None;
        }
        let names = joints.names();
        let drum_id = u8::try_from(names.iter().position(|name| name == "milling_head")?).ok()?;
        let mast_id = u8::try_from(names.iter().position(|name| name == "deep_bore_mast")?).ok()?;
        let bore_id = u8::try_from(names.iter().position(|name| name == "deep_bore_head")?).ok()?;
        if drum_id == mast_id || drum_id == bore_id || mast_id == bore_id {
            return None;
        }
        let vol = &template.vol;
        let size = [vol.nx, vol.ny, vol.nz];
        let (mut has_drum, mut has_mast, mut has_bore) = (false, false, false);
        for z in 0..vol.nz {
            for y in 0..vol.ny {
                for x in 0..vol.nx {
                    if !vol.get(usize::from(x), usize::from(y), usize::from(z)) {
                        continue;
                    }
                    let id = joints.owner([x, y, z]);
                    if id == drum_id {
                        has_drum = true;
                    } else if id == mast_id {
                        has_mast = true;
                    } else if id == bore_id {
                        has_bore = true;
                    }
                }
            }
        }
        if !has_drum || !has_mast || !has_bore {
            return None;
        }
        let root = render::model::root_centre(template);
        let scale = template.mm as f32 / voxel::unit::WORLD_MM as f32;
        let to_pivot = |center: [f32; 3]| {
            Vec3::new(
                (center[0] - root[0]) * scale,
                (center[1] - root[1]) * scale,
                (center[2] - root[2]) * scale,
            )
        };
        Some(Self {
            template,
            size,
            owner: joints,
            drum_id,
            mast_id,
            bore_id,
            drum_pivot: to_pivot(DRUM_CENTER),
            bore_pivot: to_pivot(BORE_CENTER),
        })
    }

    #[cfg(not(feature = "foundry"))]
    fn build() -> Option<Self> {
        None
    }

    pub(super) fn classify(&self, cell: [u8; 3]) -> FoundryCrawlerPart {
        if cell[0] >= self.size[0] || cell[1] >= self.size[1] || cell[2] >= self.size[2] {
            return FoundryCrawlerPart::Hull;
        }
        let owner = self.owner.owner(cell);
        if owner == self.drum_id {
            FoundryCrawlerPart::Drum
        } else if owner == self.mast_id {
            FoundryCrawlerPart::Mast
        } else if owner == self.bore_id {
            FoundryCrawlerPart::Bore
        } else {
            FoundryCrawlerPart::Hull
        }
    }

    pub(super) fn drum_pivot(&self) -> Vec3 {
        self.drum_pivot
    }

    pub(super) fn bore_pivot(&self) -> Vec3 {
        self.bore_pivot
    }
}

fn cached_foundry_crawler_tools() -> Option<&'static FoundryCrawlerTools> {
    static CACHE: std::sync::OnceLock<Option<FoundryCrawlerTools>> = std::sync::OnceLock::new();
    CACHE.get_or_init(FoundryCrawlerTools::build).as_ref()
}

pub(super) fn foundry_crawler_tools(
    template: &std::sync::Arc<voxel::unit::UnitBody>,
) -> Option<&'static FoundryCrawlerTools> {
    cached_foundry_crawler_tools().filter(|tools| std::sync::Arc::ptr_eq(template, tools.template))
}

fn foundry_crawler_tools_ref(
    template: &voxel::unit::UnitBody,
) -> Option<&'static FoundryCrawlerTools> {
    cached_foundry_crawler_tools()
        .filter(|tools| std::ptr::eq(template, std::sync::Arc::as_ptr(tools.template)))
}

fn caches_foundry_crawler_tools(key: ModelKey, template: &voxel::unit::UnitBody) -> bool {
    key.is_polygonal() && foundry_crawler_tools_ref(template).is_some()
}

fn select_foundry_crawler_tools(
    pristine: &voxel::unit::UnitBody,
    polygonal: bool,
    dead: bool,
    _dents_empty: bool,
    _cols_match: bool,
) -> Option<&'static FoundryCrawlerTools> {
    (polygonal && !dead)
        .then(|| foundry_crawler_tools_ref(pristine))
        .flatten()
}

pub(super) struct FoundryCannons {
    template: &'static std::sync::Arc<voxel::unit::UnitBody>,
    size: [u8; 3],
    turret_y: u8,
    owner: &'static voxel::topo::joints::Joints,
    cannon_0_id: u8,
    cannon_1_id: Option<u8>,
}

impl FoundryCannons {
    #[cfg(feature = "foundry")]
    fn build_for(kind: RangeUnitKind) -> Option<Self> {
        let (template, plan, _) = sim_core::blast::foundry::export_joints(kind)?;
        if !template.segments.is_empty() || template.turret_y == 0 {
            return None;
        }
        let (_, joints) = plan.iter().find(|(frame, _)| *frame == 0)?;
        if !joints.has_seams() {
            return None;
        }
        let names = joints.names();
        let cannon_0_id = u8::try_from(names.iter().position(|n| n == "cannon_0")?).ok()?;
        let cannon_1_id = names
            .iter()
            .position(|n| n == "cannon_1")
            .and_then(|idx| u8::try_from(idx).ok())
            .filter(|&id| id != cannon_0_id);
        let vol = &template.vol;
        let size = [vol.nx, vol.ny, vol.nz];
        let turret_y = template.turret_y;
        let (mut has_turret, mut has_c0, mut has_c1) = (false, false, false);
        for z in 0..vol.nz {
            for y in turret_y..vol.ny {
                for x in 0..vol.nx {
                    if !vol.get(usize::from(x), usize::from(y), usize::from(z)) {
                        continue;
                    }
                    let id = joints.owner([x, y, z]);
                    if id == cannon_0_id {
                        has_c0 = true;
                    } else if Some(id) == cannon_1_id {
                        has_c1 = true;
                    } else {
                        has_turret = true;
                    }
                }
            }
        }
        if !has_turret || !has_c0 {
            return None;
        }
        let cannon_1_id = cannon_1_id.filter(|_| has_c1);
        Some(Self {
            template,
            size,
            turret_y,
            owner: joints,
            cannon_0_id,
            cannon_1_id,
        })
    }

    #[cfg(not(feature = "foundry"))]
    fn build_for(_kind: RangeUnitKind) -> Option<Self> {
        None
    }

    pub(super) fn classify(&self, cell: [u8; 3]) -> FoundryCannonPart {
        if cell[0] >= self.size[0]
            || cell[1] < self.turret_y
            || cell[1] >= self.size[1]
            || cell[2] >= self.size[2]
        {
            return FoundryCannonPart::Turret;
        }
        let owner = self.owner.owner(cell);
        if owner == self.cannon_0_id {
            FoundryCannonPart::Cannon0
        } else if Some(owner) == self.cannon_1_id {
            FoundryCannonPart::Cannon1
        } else {
            FoundryCannonPart::Turret
        }
    }

    pub(super) fn has_cannon_1(&self) -> bool {
        self.cannon_1_id.is_some()
    }
}

fn cached_foundry_cannons() -> &'static [FoundryCannons] {
    static CACHE: std::sync::OnceLock<Vec<FoundryCannons>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        RangeUnitKind::ALL
            .into_iter()
            .filter_map(FoundryCannons::build_for)
            .collect()
    })
}

pub(super) fn foundry_cannons(
    template: &std::sync::Arc<voxel::unit::UnitBody>,
) -> Option<&'static FoundryCannons> {
    cached_foundry_cannons()
        .iter()
        .find(|c| std::sync::Arc::ptr_eq(template, c.template))
}

fn foundry_cannons_ref(template: &voxel::unit::UnitBody) -> Option<&'static FoundryCannons> {
    cached_foundry_cannons()
        .iter()
        .find(|c| std::ptr::eq(template, std::sync::Arc::as_ptr(c.template)))
}

fn caches_foundry_cannons(key: ModelKey, template: &voxel::unit::UnitBody) -> bool {
    key.is_polygonal() && foundry_cannons_ref(template).is_some()
}

fn select_foundry_cannons(
    pristine: &voxel::unit::UnitBody,
    polygonal: bool,
    dead: bool,
) -> Option<&'static FoundryCannons> {
    (polygonal && !dead)
        .then(|| foundry_cannons_ref(pristine))
        .flatten()
}

#[cfg(test)]
mod foundry_crawler_drum_tests {
    use super::*;

    #[cfg(feature = "foundry")]
    #[test]
    fn foundry_crawler_drum_matches_exact_arc_and_joints() {
        let tpl = sim_core::blast::foundry::template(RangeUnitKind::Crawler)
            .expect("foundry crawler template");
        let tools = foundry_crawler_tools(tpl).expect("foundry crawler tools");
        assert!(foundry_crawler_tools_ref(tpl.as_ref()).is_some());

        let cloned_arc = std::sync::Arc::clone(tpl);
        assert!(foundry_crawler_tools(&cloned_arc).is_some());
        assert!(foundry_crawler_tools_ref(cloned_arc.as_ref()).is_some());
        assert!(caches_foundry_crawler_tools(
            ModelKey { pack: 0, view: 1, tint: 0 },
            cloned_arc.as_ref()
        ));
        assert!(caches_foundry_crawler_tools(
            ModelKey { pack: 0, view: 2, tint: 0 },
            cloned_arc.as_ref()
        ));
        assert!(!caches_foundry_crawler_tools(
            ModelKey { pack: 0, view: 0, tint: 0 },
            cloned_arc.as_ref()
        ));

        let foreign = std::sync::Arc::new((**tpl).clone());
        assert!(foundry_crawler_tools(&foreign).is_none());
        assert!(foundry_crawler_tools_ref(foreign.as_ref()).is_none());
        assert!(!caches_foundry_crawler_tools(
            ModelKey { pack: 0, view: 1, tint: 0 },
            foreign.as_ref()
        ));
        assert_eq!(tools.classify([255, 255, 255]), FoundryCrawlerPart::Hull);

        let (_, plan, _) = sim_core::blast::foundry::export_joints(RangeUnitKind::Crawler)
            .expect("foundry crawler joints");
        let (_, joints) = plan.iter().find(|(frame, _)| *frame == 0).expect("root");
        let drum_id = joints
            .names()
            .iter()
            .position(|name| name == "milling_head")
            .expect("milling_head") as u8;
        let mast_id = joints
            .names()
            .iter()
            .position(|name| name == "deep_bore_mast")
            .expect("deep_bore_mast") as u8;
        let bore_id = joints
            .names()
            .iter()
            .position(|name| name == "deep_bore_head")
            .expect("deep_bore_head") as u8;
        let vol = &tpl.vol;
        let (mut drum_cells, mut mast_cells, mut bore_cells, mut hull_cells) =
            (0usize, 0usize, 0usize, 0usize);
        for z in 0..vol.nz {
            for y in 0..vol.ny {
                for x in 0..vol.nx {
                    if !vol.get(usize::from(x), usize::from(y), usize::from(z)) {
                        continue;
                    }
                    let owner = joints.owner([x, y, z]);
                    let expected = if owner == drum_id {
                        drum_cells += 1;
                        FoundryCrawlerPart::Drum
                    } else if owner == mast_id {
                        mast_cells += 1;
                        FoundryCrawlerPart::Mast
                    } else if owner == bore_id {
                        bore_cells += 1;
                        FoundryCrawlerPart::Bore
                    } else {
                        hull_cells += 1;
                        FoundryCrawlerPart::Hull
                    };
                    assert_eq!(tools.classify([x, y, z]), expected);
                }
            }
        }
        assert!(drum_cells > 0 && mast_cells > 0 && bore_cells > 0 && hull_cells > 0);
        assert_eq!(tools.classify([44, 1, 20]), FoundryCrawlerPart::Bore);
        assert_eq!(tools.classify([75, 6, 19]), FoundryCrawlerPart::Drum);

        let root = render::model::root_centre(tpl);
        let scale = tpl.mm as f32 / voxel::unit::WORLD_MM as f32;
        let expected_drum_pivot = Vec3::new(
            (71.0 - root[0]) * scale,
            (6.5 - root[1]) * scale,
            (20.0 - root[2]) * scale,
        );
        let expected_bore_pivot = Vec3::new(
            (44.0 - root[0]) * scale,
            (1.0 - root[1]) * scale,
            (20.0 - root[2]) * scale,
        );
        assert!((tools.drum_pivot() - expected_drum_pivot).length() < 1e-5);
        assert!((tools.bore_pivot() - expected_bore_pivot).length() < 1e-5);
        assert!(select_foundry_crawler_tools(tpl, true, false, true, true).is_some());
        assert!(select_foundry_crawler_tools(tpl, false, false, true, true).is_none());
        assert!(select_foundry_crawler_tools(tpl, true, true, true, true).is_none());
        assert!(select_foundry_crawler_tools(tpl, true, false, false, true).is_some());
        assert!(select_foundry_crawler_tools(tpl, true, false, true, false).is_some());
        assert!(select_foundry_crawler_tools(&foreign, true, false, true, true).is_none());
    }

    #[cfg(feature = "foundry")]
    #[test]
    fn foundry_crawler_drum_split_has_no_scars_and_matches_unsplit_budget() {
        let tpl = sim_core::blast::foundry::template(RangeUnitKind::Crawler)
            .expect("foundry crawler template");
        let pack = polygon::bound(tpl).expect("foundry crawler pack");
        let tools = foundry_crawler_tools(tpl).expect("foundry crawler tools");
        let vol = &tpl.vol;
        let present = |[x, y, z]: [u8; 3]| vol.get(usize::from(x), usize::from(y), usize::from(z));

        // Count adjacent faces across all four partition boundaries (hull/drum/mast/bore).
        let mut boundary_faces = 0usize;
        for z in 0..vol.nz {
            for y in 0..vol.ny {
                for x in 0..vol.nx {
                    let cell = [x, y, z];
                    if !present(cell) {
                        continue;
                    }
                    let side = tools.classify(cell);
                    for [dx, dy, dz] in [
                        [1i32, 0, 0],
                        [-1, 0, 0],
                        [0, 1, 0],
                        [0, -1, 0],
                        [0, 0, 1],
                        [0, 0, -1],
                    ] {
                        let (nx, ny, nz) = (i32::from(x) + dx, i32::from(y) + dy, i32::from(z) + dz);
                        if nx >= 0
                            && ny >= 0
                            && nz >= 0
                            && nx < i32::from(vol.nx)
                            && ny < i32::from(vol.ny)
                            && nz < i32::from(vol.nz)
                        {
                            let nb = [nx as u8, ny as u8, nz as u8];
                            if present(nb) && tools.classify(nb) != side {
                                boundary_faces += 1;
                            }
                        }
                    }
                }
            }
        }
        let boundary_tris = boundary_faces * 2;
        assert!(boundary_tris > 0);

        let centre = render::model::root_centre(tpl);
        let tint = tint_of_bucket(0);
        if pack.is_pbr() {
            let faces = |surfaces: &[(Surface, MeshBuf)]| {
                let mut out = Vec::new();
                for (surface, mesh) in surfaces {
                    assert_eq!(mesh.idx.len() % 3, 0);
                    let tag = match *surface {
                        Surface::Shell(i) => (0u8, i),
                        Surface::Energy(i) => (1, i),
                        Surface::Cut => (2, 0),
                        Surface::Finish(i) => (3, i as u8),
                    };
                    for tri in mesh.idx.chunks_exact(3) {
                        let corner = |i: usize| mesh.pos[tri[i] as usize].map(f32::to_bits);
                        out.push((tag, [corner(0), corner(1), corner(2)]));
                    }
                }
                out.sort_unstable();
                out
            };

            let unsplit: Vec<_> =
                pack.pbr_surfaces(None, centre, tint, present, |_| 0.0, None).collect();
            let draw_part = |want: FoundryCrawlerPart| -> Vec<_> {
                pack.pbr_surfaces_partitioned_by(
                    None,
                    centre,
                    tint,
                    present,
                    |c| tools.classify(c) as u8,
                    want as u8,
                    |_| 0.0,
                )
                .collect()
            };
            let hull = draw_part(FoundryCrawlerPart::Hull);
            let drum = draw_part(FoundryCrawlerPart::Drum);
            let mast = draw_part(FoundryCrawlerPart::Mast);
            let bore = draw_part(FoundryCrawlerPart::Bore);

            for surfaces in [&unsplit, &hull, &drum, &mast, &bore] {
                assert!(
                    surfaces.iter().all(|(surface, _)| *surface != Surface::Cut),
                    "intact PBR crawler partition emitted fake Surface::Cut scars"
                );
            }

            let tris = |surfaces: &[(Surface, MeshBuf)]| -> usize {
                surfaces.iter().map(|(_, m)| m.idx.len() / 3).sum()
            };
            let unsplit_tris = tris(&unsplit);
            let hull_tris = tris(&hull);
            let drum_tris = tris(&drum);
            let mast_tris = tris(&mast);
            let bore_tris = tris(&bore);
            assert!(
                hull_tris > 0 && drum_tris > 0 && mast_tris > 0 && bore_tris > 0,
                "expected non-empty PBR crawler partitions: hull={hull_tris} drum={drum_tris} mast={mast_tris} bore={bore_tris}"
            );
            let total_tris = hull_tris + drum_tris + mast_tris + bore_tris;
            assert!(
                total_tris <= unsplit_tris + boundary_tris,
                "hull={hull_tris} + drum={drum_tris} + mast={mast_tris} + bore={bore_tris} exceeded unsplit={unsplit_tris} + boundary={boundary_tris}"
            );
            assert_eq!(total_tris, unsplit_tris);

            let mut joined = Vec::new();
            joined.extend(hull);
            joined.extend(drum);
            joined.extend(mast);
            joined.extend(bore);
            assert!(
                faces(&joined) == faces(&unsplit),
                "PBR crawler partitioned triangles diverged from unsplit intact mesh"
            );

            // Verify F3 voxel cell mode still builds cleanly for PBR Crawler.
            let mut cells = std::array::from_fn(|_| MeshBuf::default());
            pack.draw(None, centre, tint, &mut cells, present, |_| 0.0, polygon::View::Cells);
            let cell_tris: usize = cells.iter().map(|b| b.idx.len() / 3).sum();
            assert!(cell_tris > 0, "F3 View::Cells produced empty mesh for PBR crawler");
        } else {
            for view in [polygon::View::Mesh, polygon::View::Atlas] {
                let mut unsplit = std::array::from_fn(|_| MeshBuf::default());
                pack.draw(None, centre, tint, &mut unsplit, present, |_| 0., view);

                let draw_part = |want: FoundryCrawlerPart| {
                    let mut bufs = std::array::from_fn(|_| MeshBuf::default());
                    pack.draw_partitioned_by(
                        None,
                        centre,
                        tint,
                        &mut bufs,
                        present,
                        |c| tools.classify(c) as u8,
                        want as u8,
                        |_| 0.,
                        view,
                    );
                    bufs
                };
                let hull = draw_part(FoundryCrawlerPart::Hull);
                let drum = draw_part(FoundryCrawlerPart::Drum);
                let mast = draw_part(FoundryCrawlerPart::Mast);
                let bore = draw_part(FoundryCrawlerPart::Bore);

                for bufs in [&unsplit, &hull, &drum, &mast, &bore] {
                    assert!(bufs.iter().all(|b| b.scars.is_empty()));
                }

                let tris = |bufs: &[MeshBuf]| -> usize { bufs.iter().map(|b| b.idx.len() / 3).sum() };
                let unsplit_tris = tris(&unsplit);
                let hull_tris = tris(&hull);
                let drum_tris = tris(&drum);
                let mast_tris = tris(&mast);
                let bore_tris = tris(&bore);
                assert!(hull_tris > 0 && drum_tris > 0 && mast_tris > 0 && bore_tris > 0);
                let total_tris = hull_tris + drum_tris + mast_tris + bore_tris;
                assert!(
                    total_tris <= unsplit_tris + boundary_tris,
                    "hull={hull_tris} + drum={drum_tris} + mast={mast_tris} + bore={bore_tris} exceeded unsplit={unsplit_tris} + boundary={boundary_tris}"
                );
                assert_eq!(total_tris, unsplit_tris);
            }
        }
    }

    #[cfg(feature = "foundry")]
    #[test]
    fn foundry_crawler_pbr_build_body_partitions_and_caches_distinct_tool_handles_and_f3() {
        use std::collections::BTreeSet;

        let tpl = sim_core::blast::foundry::template(RangeUnitKind::Crawler)
            .expect("foundry crawler template");
        let pack = polygon::bound(tpl).expect("foundry crawler pack");
        assert!(pack.is_pbr(), "foundry crawler expected VXM2 PBR pack");
        let skins = SkinBindings::structural(tpl);
        let config = scaled_config(true, false, 1000);
        let snap = Snapshot {
            generation: 1,
            tick: 0,
            id: 0,
            revision: Revision {
                removed: 0,
                damage: 0,
                kind: RangeUnitKind::Crawler,
                dead: false,
                resistance: config.unit_ablation_resistance,
                role_resistance_milli: config.unit_role_resistance_milli,
            },
            body: (**tpl).clone(),
            dents: Default::default(),
            segment_dents: Default::default(),
            seg_gone: vec![false; tpl.segments.len()],
            allied: Some(true),
            config,
        };

        // 1. Polygonal PBR build emits 4 partitioned parts (Hull, Drum, Mast, Bore)
        //    with exact triangle conservation against unsplit PBR surfaces and
        //    distinct cached Handle<Mesh> entries in IntactPbrMeshCache.
        let built = build_body(
            &snap,
            tpl,
            &skins,
            Some(""),
            StockView::Imported,
            Some(ModelDraw {
                pack,
                polygonal: true,
                shared: GroupMask::EMPTY,
                atlas: true,
            }),
        );
        let expected_segs = [
            None,
            Some(FOUNDRY_CRAWLER_DRUM_SEG),
            Some(FOUNDRY_CRAWLER_MAST_SEG),
            Some(FOUNDRY_CRAWLER_BORE_SEG),
        ];
        assert!(
            built.iter().all(|b| matches!(b.finish, Surface::Shell(_) | Surface::Energy(_))),
            "intact polygonal PBR crawler must emit only Shell/Energy surfaces"
        );
        let mut total_built_tris = 0usize;
        for seg in expected_segs {
            let seg_tris: usize = built
                .iter()
                .filter(|b| b.segment == seg)
                .map(|b| b.mesh.indices().map_or(0, |i| i.len() / 3))
                .sum();
            assert!(seg_tris > 0, "expected non-empty PBR mesh for segment {seg:?}");
            total_built_tris += seg_tris;
        }
        let vol = &tpl.vol;
        let present = |[x, y, z]: [u8; 3]| vol.get(usize::from(x), usize::from(y), usize::from(z));
        let unsplit_tris: usize = pack
            .pbr_surfaces(
                None,
                render::model::root_centre(tpl),
                body_tint(snap.allied, snap.id),
                present,
                |_| 0.0,
                None,
            )
            .map(|(_, m)| m.idx.len() / 3)
            .sum();
        assert_eq!(
            total_built_tris, unsplit_tris,
            "build_body PBR crawler Hull+Drum+Mast+Bore must conserve exact triangle count"
        );

        let mut meshes = Assets::<Mesh>::default();
        let mut pbr_cache = IntactPbrMeshCache::default();
        let key = ModelKey::new(pack, true, true, tint_bucket(snap.allied, snap.id));
        let mut slot = ModelParts::default();
        slot.configure_crawler_tools(key, tpl);
        assert!(slot.crawler_tools_with_root);
        let epoch = slot.epoch;
        let all = GroupMask::all_groups(tpl.segments.len());
        let unique = slot
            .publish_with_pbr_cache(
                built,
                all,
                epoch,
                &mut meshes,
                Some((&mut pbr_cache, body_tint(snap.allied, snap.id))),
            )
            .expect("publish current epoch");
        assert!(unique.is_empty());
        assert_eq!(slot.ready, all);
        let shell_handles: BTreeSet<_> = slot
            .parts
            .iter()
            .filter(|p| matches!(p.finish, Surface::Shell(_)))
            .map(|p| p.handle.id())
            .collect();
        assert_eq!(
            shell_handles.len(),
            4,
            "Hull/Drum/Mast/Bore must cache 4 distinct PBR Shell Handle<Mesh> entries"
        );

        // 2. F3 voxel mode (!polygonal) emits only Finish surfaces on root segment None
        //    and never enters IntactPbrMeshCache.
        let cache_len_before_f3 = pbr_cache.entries.len();
        let f3_built = build_body(
            &snap,
            tpl,
            &skins,
            Some(""),
            StockView::Imported,
            Some(ModelDraw {
                pack,
                polygonal: false,
                shared: GroupMask::EMPTY,
                atlas: true,
            }),
        );
        assert!(!f3_built.is_empty());
        assert!(f3_built.iter().all(|b| b.segment.is_none() && matches!(b.finish, Surface::Finish(_))));
        let f3_key = ModelKey::new(pack, false, true, tint_bucket(snap.allied, snap.id));
        let mut f3_slot = ModelParts::default();
        f3_slot.configure_crawler_tools(f3_key, tpl);
        assert!(!f3_slot.crawler_tools_with_root);
        let f3_epoch = f3_slot.epoch;
        let f3_unique = f3_slot
            .publish_with_pbr_cache(
                f3_built,
                all,
                f3_epoch,
                &mut meshes,
                Some((&mut pbr_cache, body_tint(snap.allied, snap.id))),
            )
            .expect("publish F3 epoch");
        assert!(f3_unique.is_empty());
        assert_eq!(pbr_cache.entries.len(), cache_len_before_f3);
    }

    #[test]
    fn model_parts_caches_drum_sentinel_with_root() {
        assert_eq!(cache_group(Some(255), true), None);
        assert_eq!(cache_group(Some(254), true), None);
        assert_eq!(cache_group(Some(253), true), None);
        assert_eq!(cache_group(Some(252), true), Some(252));
        assert_eq!(cache_group(Some(255), false), Some(255));
        assert_eq!(cache_group(Some(254), false), Some(254));
        assert_eq!(cache_group(Some(253), false), Some(253));
        assert_eq!(cache_group(Some(0), true), Some(0));
        let mut meshes = Assets::<Mesh>::default();
        let mut slot = ModelParts::with_crawler_tools_with_root();
        let make = |segment| Built {
            mesh: mesh(&mut MeshBuf::default()),
            finish: Surface::Finish(0),
            local: Transform::IDENTITY,
            segment,
            turret: false,
            intact: true,
        };
        let all = GroupMask::all_groups(0);
        let e0 = slot.epoch;
        let bundle = || vec![make(None), make(Some(255)), make(Some(254)), make(Some(253))];
        assert!(slot.publish(bundle(), all, e0, &mut meshes).unwrap().is_empty());
        assert_eq!(slot.ready, all);
        assert_eq!(slot.parts.len(), 4);
        assert!(slot.publish(bundle(), all, e0, &mut meshes).unwrap().is_empty());
        assert_eq!(slot.parts.len(), 4);
        assert_eq!(slot.publish(vec![make(None)], GroupMask::EMPTY, e0, &mut meshes).unwrap().len(), 1);

        let bore_handle = slot.parts[3].handle.clone();
        meshes.remove(&bore_handle);
        slot.validate(&meshes);
        assert!(slot.ready.is_empty());
        assert!(slot.parts.is_empty());
        assert!(slot.crawler_tools_with_root);
        assert_ne!(slot.epoch, e0);
        let e1 = slot.epoch;
        assert!(slot.publish(bundle(), all, e1, &mut meshes).unwrap().is_empty());
        assert_eq!(slot.parts.len(), 4);

        let mut normal = ModelParts::default();
        let ne0 = normal.epoch;
        let out = normal.publish(bundle(), all, ne0, &mut meshes).unwrap();
        assert_eq!(
            out.iter().map(|p| p.segment).collect::<Vec<_>>(),
            vec![Some(255), Some(254), Some(253)]
        );
        assert_eq!(normal.parts.iter().map(|p| p.segment).collect::<Vec<_>>(), vec![None]);
    }

    #[test]
    fn model_parts_rejects_stale_epoch_publish_after_clear_or_invalidation() {
        let mut meshes = Assets::<Mesh>::default();
        let make = |segment| Built {
            mesh: mesh(&mut MeshBuf::default()),
            finish: Surface::Finish(0),
            local: Transform::IDENTITY,
            segment,
            turret: false,
            intact: true,
        };
        let root_only = GroupMask::single(None);
        let root_and_seg0 = GroupMask::single(None) | GroupMask::single(Some(0));

        // 1. Mid-flight explicit clear(): in-flight build skipped root (`None`)
        //    because it was already cached; stale publish must NOT mark root ready.
        let mut slot = ModelParts::default();
        let e0 = slot.epoch;
        assert!(slot.publish(vec![make(None)], root_only, e0, &mut meshes).unwrap().is_empty());
        assert_eq!(slot.ready, root_only);
        assert_eq!(slot.parts.len(), 1);
        let inflight_epoch = slot.epoch;

        slot.clear();
        assert_eq!(slot.ready, GroupMask::EMPTY);
        assert!(slot.parts.is_empty());
        assert_ne!(slot.epoch, inflight_epoch);

        assert!(
            slot.publish(vec![make(Some(0)), make(Some(1))], root_and_seg0, inflight_epoch, &mut meshes)
                .is_none()
        );
        assert_eq!(slot.ready, GroupMask::EMPTY);
        assert!(slot.parts.is_empty());

        // 2. Mid-flight validate() invalidation (backing mesh removed from Assets<Mesh>).
        let e1 = slot.epoch;
        assert!(slot.publish(vec![make(None)], root_only, e1, &mut meshes).unwrap().is_empty());
        let stale_before_evict = slot.epoch;
        let root_handle = slot.parts[0].handle.clone();
        meshes.remove(&root_handle);
        slot.validate(&meshes);
        assert_ne!(slot.epoch, stale_before_evict);
        assert!(
            slot.publish(vec![make(Some(0))], root_and_seg0, stale_before_evict, &mut meshes)
                .is_none()
        );
        assert_eq!(slot.ready, GroupMask::EMPTY);
        assert!(slot.parts.is_empty());

        // Fresh build at the new epoch populates both root and seg0 cleanly.
        let e2 = slot.epoch;
        let unique = slot
            .publish(
                vec![make(None), make(Some(0)), make(Some(1))],
                root_and_seg0,
                e2,
                &mut meshes,
            )
            .unwrap();
        assert_eq!(unique.iter().map(|p| p.segment).collect::<Vec<_>>(), vec![Some(1)]);
        assert_eq!(slot.ready, root_and_seg0);
        assert_eq!(slot.parts.len(), 2);

        // 3. Mid-flight set_crawler_tools_with_root() toggle invalidates in-flight epoch.
        let stale_before_toggle = slot.epoch;
        slot.set_crawler_tools_with_root(true);
        assert_ne!(slot.epoch, stale_before_toggle);
        assert!(
            slot.publish(vec![make(Some(0))], root_and_seg0, stale_before_toggle, &mut meshes)
                .is_none()
        );
        assert_eq!(slot.ready, GroupMask::EMPTY);
        assert!(slot.parts.is_empty());

        let e3 = slot.epoch;
        assert!(
            slot.publish(
                vec![make(None), make(Some(255)), make(Some(254)), make(Some(253))],
                root_only,
                e3,
                &mut meshes
            )
            .unwrap()
            .is_empty()
        );
        assert_eq!(slot.ready, root_only);
        assert_eq!(slot.parts.len(), 4);
    }

    #[test]
    fn model_parts_separates_valid_254_and_drum_255_slots_without_alias() {
        let mut meshes = Assets::<Mesh>::default();
        let make = |segment| Built {
            mesh: mesh(&mut MeshBuf::default()),
            finish: Surface::Finish(0),
            local: Transform::IDENTITY,
            segment,
            turret: false,
            intact: true,
        };

        let normal_key = ModelKey { pack: 7, view: 2, tint: 0 };
        let tools_key = ModelKey { pack: 8, view: 2, tint: 0 };
        let mut slots = std::collections::BTreeMap::new();
        slots.insert(normal_key, ModelParts::default());
        slots.insert(tools_key, ModelParts::with_crawler_tools_with_root());

        let root_and_254 = GroupMask::single(None) | GroupMask::single(Some(254));
        {
            let normal = slots.get_mut(&normal_key).unwrap();
            let epoch = normal.epoch;
            let unique = normal
                .publish(
                    vec![make(None), make(Some(254)), make(Some(255))],
                    root_and_254,
                    epoch,
                    &mut meshes,
                )
                .unwrap();
            assert_eq!(unique.iter().map(|p| p.segment).collect::<Vec<_>>(), vec![Some(255)]);
            assert_eq!(normal.ready, root_and_254);
            assert_eq!(
                normal.parts.iter().map(|p| p.segment).collect::<Vec<_>>(),
                vec![None, Some(254)],
            );
            let out = normal
                .publish(
                    vec![make(Some(255))],
                    GroupMask::all_groups(GroupMask::MAX_SEGMENTS),
                    epoch,
                    &mut meshes,
                )
                .unwrap();
            assert_eq!(out.iter().map(|p| p.segment).collect::<Vec<_>>(), vec![Some(255)]);
        }

        let root_only = GroupMask::single(None);
        {
            let tools = slots.get_mut(&tools_key).unwrap();
            let epoch = tools.epoch;
            assert!(
                tools
                    .publish(
                        vec![make(None), make(Some(255)), make(Some(254)), make(Some(253))],
                        root_only,
                        epoch,
                        &mut meshes
                    )
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(tools.ready, root_only);
            assert!(!tools.ready.contains(Some(252)));
            assert_eq!(
                tools.parts.iter().map(|p| p.segment).collect::<Vec<_>>(),
                vec![None, Some(255), Some(254), Some(253)],
            );
            let out_252 = tools.publish(vec![make(Some(252))], root_only, epoch, &mut meshes).unwrap();
            assert_eq!(out_252.iter().map(|p| p.segment).collect::<Vec<_>>(), vec![Some(252)]);
        }

        let mut tools_252_only = ModelParts::with_crawler_tools_with_root();
        let e_252 = tools_252_only.epoch;
        let out_tools = tools_252_only
            .publish(
                vec![make(Some(252)), make(Some(255)), make(Some(254)), make(Some(253))],
                GroupMask::single(Some(252)),
                e_252,
                &mut meshes,
            )
            .unwrap();
        assert_eq!(
            out_tools.iter().map(|p| p.segment).collect::<Vec<_>>(),
            vec![Some(255), Some(254), Some(253)]
        );
        assert_eq!(
            tools_252_only.parts.iter().map(|p| p.segment).collect::<Vec<_>>(),
            vec![Some(252)],
        );

        let normal = &slots[&normal_key];
        let tools = &slots[&tools_key];
        let normal_254: Vec<_> = normal
            .parts
            .iter()
            .filter(|p| GroupMask::single(Some(254)).contains(normal.cache_group(p.segment)))
            .map(|p| p.segment)
            .collect();
        let tools_root: Vec<_> = tools
            .parts
            .iter()
            .filter(|p| root_only.contains(tools.cache_group(p.segment)))
            .map(|p| p.segment)
            .collect();
        let tools_252: Vec<_> = tools
            .parts
            .iter()
            .filter(|p| GroupMask::single(Some(252)).contains(tools.cache_group(p.segment)))
            .map(|p| p.segment)
            .collect();
        assert_eq!(normal_254, vec![Some(254)]);
        assert_eq!(tools_root, vec![None, Some(255), Some(254), Some(253)]);
        assert!(tools_252.is_empty());
        assert_ne!(normal.parts[1].handle.id(), tools.parts[1].handle.id());
    }

    #[test]
    fn intact_pbr_mesh_cache_shares_handles_and_guards_dead_f3_and_cuts() {
        let mut meshes = Assets::<Mesh>::default();
        let mut cache = IntactPbrMeshCache::default();
        let tint_blue = [0.14, 0.30, 0.40];
        let tint_red = [0.44, 0.17, 0.12];

        // Dead units, F3 voxel finishes, and Cut scars never enter IntactPbrMeshCache.
        assert!(IntactPbrMeshKey::for_surface(Surface::Shell(3), None, false, true, tint_blue).is_none());
        assert!(IntactPbrMeshKey::for_surface(Surface::Finish(0), None, false, false, tint_blue).is_none());
        assert!(IntactPbrMeshKey::for_surface(Surface::Cut, None, false, false, tint_blue).is_none());

        let k_hull_blue = IntactPbrMeshKey::for_surface(Surface::Shell(3), None, false, false, tint_blue).unwrap();
        let k_turret_blue = IntactPbrMeshKey::for_surface(Surface::Shell(3), None, true, false, tint_blue).unwrap();
        let k_shield_blue = IntactPbrMeshKey::for_surface(Surface::Energy(3), None, false, false, tint_blue).unwrap();
        let k_hull_red = IntactPbrMeshKey::for_surface(Surface::Shell(3), None, false, false, tint_red).unwrap();

        let h1 = cache.get_or_insert(k_hull_blue, mesh(&mut MeshBuf::default()), &mut meshes);
        let h2 = cache.get_or_insert(k_hull_blue, mesh(&mut MeshBuf::default()), &mut meshes);
        assert_eq!(h1.id(), h2.id(), "identical intact PBR instances must share one Handle<Mesh>");
        assert!(
            meshes.get(&h1).unwrap().asset_usage.contains(RenderAssetUsages::MAIN_WORLD),
            "cached intact PBR mesh preserves MAIN_WORLD for Laboratory section cuts"
        );

        let h_turret = cache.get_or_insert(k_turret_blue, mesh(&mut MeshBuf::default()), &mut meshes);
        let h_shield = cache.get_or_insert(k_shield_blue, mesh(&mut MeshBuf::default()), &mut meshes);
        let h_red = cache.get_or_insert(k_hull_red, mesh(&mut MeshBuf::default()), &mut meshes);
        assert_ne!(h1.id(), h_turret.id());
        assert_ne!(h1.id(), h_shield.id());
        assert_ne!(h1.id(), h_red.id());

        // Evicting from Assets<Mesh> rebuilds cleanly instead of returning a dangling handle.
        meshes.remove(&h1);
        let h3 = cache.get_or_insert(k_hull_blue, mesh(&mut MeshBuf::default()), &mut meshes);
        assert_ne!(h3.id(), h1.id());
        assert!(meshes.contains(&h3));
    }

    #[test]
    fn intact_pbr_mesh_cache_isolates_multiframe_segments_energy_and_partial_damage() {
        use std::collections::BTreeSet;

        let mut meshes = Assets::<Mesh>::default();
        let mut cache = IntactPbrMeshCache::default();
        let tint_blue = [0.14, 0.30, 0.40];
        let tint_red = [0.44, 0.17, 0.12];
        let pack_id = 178u8;

        // 1. All 31 frames (root None + 30 segments Some(0..30)) x Shell/Energy x turret
        //    must map to strictly unique GPU Handle<Mesh> entries and reuse cleanly.
        let mut unique_ids = BTreeSet::new();
        for seg in std::iter::once(None).chain((0..30).map(Some)) {
            for (surface, turret) in [
                (Surface::Shell(pack_id), false),
                (Surface::Energy(pack_id), false),
                (Surface::Shell(pack_id), true),
            ] {
                let key = IntactPbrMeshKey::for_surface(surface, seg, turret, false, tint_blue)
                    .expect("intact PBR surface key");
                let h_first = cache.get_or_insert(key, mesh(&mut MeshBuf::default()), &mut meshes);
                let h_reuse = cache.get_or_insert(key, mesh(&mut MeshBuf::default()), &mut meshes);
                assert_eq!(
                    h_first.id(),
                    h_reuse.id(),
                    "frame {seg:?} surface {surface:?} turret={turret} must reuse cached Handle<Mesh>"
                );
                assert!(
                    unique_ids.insert(h_first.id()),
                    "collision across multi-frame keys for seg={seg:?} surface={surface:?} turret={turret}"
                );
            }
        }
        assert_eq!(unique_ids.len(), 31 * 3);

        // Team tint and pack index remain strictly isolated on segments too.
        let seg5_blue =
            IntactPbrMeshKey::for_surface(Surface::Shell(pack_id), Some(5), false, false, tint_blue)
                .unwrap();
        let seg5_red =
            IntactPbrMeshKey::for_surface(Surface::Shell(pack_id), Some(5), false, false, tint_red)
                .unwrap();
        let seg5_other_pack = IntactPbrMeshKey::for_surface(
            Surface::Shell(pack_id + 1),
            Some(5),
            false,
            false,
            tint_blue,
        )
        .unwrap();
        let h_seg5_blue = cache.get_or_insert(seg5_blue, mesh(&mut MeshBuf::default()), &mut meshes);
        let h_seg5_red = cache.get_or_insert(seg5_red, mesh(&mut MeshBuf::default()), &mut meshes);
        let h_seg5_other =
            cache.get_or_insert(seg5_other_pack, mesh(&mut MeshBuf::default()), &mut meshes);
        assert_ne!(h_seg5_blue.id(), h_seg5_red.id());
        assert_ne!(h_seg5_blue.id(), h_seg5_other.id());
        assert_ne!(h_seg5_red.id(), h_seg5_other.id());

        // -0.0 and +0.0 tint channels canonicalize to the same key.
        let k_pos_zero = IntactPbrMeshKey::for_surface(
            Surface::Shell(pack_id),
            Some(0),
            false,
            false,
            [0.0, 0.3, 0.4],
        )
        .unwrap();
        let k_neg_zero = IntactPbrMeshKey::for_surface(
            Surface::Shell(pack_id),
            Some(0),
            false,
            false,
            [-0.0, 0.3, 0.4],
        )
        .unwrap();
        assert_eq!(k_pos_zero, k_neg_zero);

        // 2. End-to-end ModelParts::publish_with_pbr_cache on a 31-frame PBR unit where
        //    segment 5 is damaged (Shell + Cut) while root + 29 sibling segments (including
        //    an Energy dome on segment 12) remain intact and share cached handles.
        let mut slot = ModelParts::default();
        let epoch = slot.epoch;
        let mut reusable = GroupMask::single(None);
        for seg in 0..30 {
            if seg != 5 {
                reusable.insert(Some(seg));
            }
        }
        let make = |finish, segment, turret| Built {
            mesh: mesh(&mut MeshBuf::default()),
            finish,
            local: Transform::IDENTITY,
            segment,
            turret,
            intact: !matches!(finish, Surface::Cut),
        };
        let mut built = vec![
            make(Surface::Shell(pack_id), None, false),
            make(Surface::Shell(pack_id), None, true),
            make(Surface::Energy(pack_id), None, true),
        ];
        for seg in 0..30 {
            built.push(make(Surface::Shell(pack_id), Some(seg), false));
            if seg == 5 {
                built.push(make(Surface::Cut, Some(seg), false));
            }
            if seg == 12 {
                built.push(make(Surface::Energy(pack_id), Some(seg), false));
            }
        }
        let unique = slot
            .publish_with_pbr_cache(built, reusable, epoch, &mut meshes, Some((&mut cache, tint_blue)))
            .expect("publish current epoch");
        // Damaged segment 5 (Shell + Cut) stays unique and never enters slot.parts.
        assert_eq!(unique.len(), 2);
        assert!(unique.iter().all(|p| p.segment == Some(5)));
        assert!(unique.iter().any(|p| p.finish == Surface::Shell(pack_id)));
        assert!(unique.iter().any(|p| p.finish == Surface::Cut));
        assert!(slot.parts.iter().all(|p| p.segment != Some(5)));
        assert_eq!(slot.ready, reusable);

        // Every undamaged cached segment reuses the exact Handle<Mesh> already stored in `cache`.
        let seg12_energy = slot
            .parts
            .iter()
            .find(|p| p.segment == Some(12) && p.finish == Surface::Energy(pack_id))
            .expect("cached segment 12 energy part");
        let expected_energy_key =
            IntactPbrMeshKey::for_surface(Surface::Energy(pack_id), Some(12), false, false, tint_blue)
                .unwrap();
        let expected_energy_h =
            cache.get_or_insert(expected_energy_key, mesh(&mut MeshBuf::default()), &mut meshes);
        assert_eq!(seg12_energy.handle.id(), expected_energy_h.id());
    }
}

#[cfg(all(test, feature = "foundry"))]
mod foundry_cannon_recoil_tests {
    use super::*;

    #[test]
    fn foundry_tanks_partition_cannons_with_zero_fake_scars_and_exact_triangle_conservation() {
        for (kind, expect_twin) in [
            (RangeUnitKind::EclipseT1, true),
            (RangeUnitKind::AegisVortexT1, false),
            (RangeUnitKind::BehemothT3, false),
            (RangeUnitKind::NimbusT4, false),
        ] {
            let tpl = sim_core::blast::foundry::template(kind).expect("foundry tank template");
            let pack = polygon::bound(tpl).expect("foundry tank pack");
            assert!(pack.is_pbr(), "{kind:?} expected VXM2 PBR pack");
            let cannons = foundry_cannons(tpl).expect("foundry tank cannons");
            assert_eq!(cannons.has_cannon_1(), expect_twin, "{kind:?} twin cannon mismatch");

            let pivot = render::model::root_centre(tpl);
            let tint = [0.14, 0.30, 0.40];
            let turret_y = tpl.turret_y;
            let vol = &tpl.vol;
            let present_upper = |[x, y, z]: [u8; 3]| {
                y >= turret_y && vol.get(usize::from(x), usize::from(y), usize::from(z))
            };

            assert_eq!(tpl.weapon_paths().len(), if expect_twin { 2 } else { 1 });
            assert!(select_foundry_cannons(tpl, true, true).is_none());
            assert!(select_foundry_cannons(tpl, false, false).is_none());
            // Compare multisets of oriented triangles. Counts alone would miss
            // a duplicated face replacing a different one of equal area.
            let faces = |surfaces: Vec<(Surface, MeshBuf)>| {
                let mut out = Vec::new();
                for (surface, mesh) in surfaces {
                    assert_eq!(mesh.idx.len() % 3, 0);
                    for tri in mesh.idx.chunks_exact(3) {
                        let corner = |i: usize| mesh.pos[tri[i] as usize].map(f32::to_bits);
                        out.push((surface == Surface::Cut, [corner(0), corner(1), corner(2)]));
                    }
                }
                out.sort_unstable();
                out
            };
            for severed in [false, true] {
                let present = |cell| present_upper(cell)
                    && !(severed && cannons.classify(cell) == FoundryCannonPart::Cannon0);
                let reference = faces(pack.pbr_surfaces(None, pivot, tint, present, |_| 0.0, None)
                    .collect());
                let mut joined = Vec::new();
                let mut counts = [0; 3];
                for part in [FoundryCannonPart::Turret, FoundryCannonPart::Cannon0,
                             FoundryCannonPart::Cannon1] {
                    let meshes: Vec<_> = pack.pbr_surfaces_partitioned_by(
                        None, pivot, tint, present, |c| cannons.classify(c) as u8,
                        part as u8, |_| 0.0,
                    ).collect();
                    counts[part as usize] = meshes.iter().map(|(_, m)| m.idx.len() / 3).sum::<usize>();
                    joined.extend(meshes);
                }
                let actual = faces(joined);
                let cuts = actual.iter().filter(|(cut, _)| *cut).count();
                eprintln!("{kind:?} severed={severed} turret/barrels={counts:?} cuts={cuts}");
                assert!(counts[0] > 0);
                assert_eq!(counts[1] > 0, !severed);
                assert_eq!(counts[2] > 0, expect_twin);
                if !severed { assert_eq!(cuts, 0); }
                assert_eq!(actual.len(), reference.len(), "{kind:?} severed={severed}");
                assert!(actual == reference, "{kind:?} shell/cut triangles changed");
            }
        }
    }
}

// Cold loads admit one new model. On an explicit view change charge
// individual cache misses by their cell count, including tint variants.
// Small assets have a minimum charge so a custom catalogue stays bounded.
struct ImmediateBuilds {
    available: usize,
    first: bool,
}

impl ImmediateBuilds {
    fn new(switching: bool) -> Self {
        Self { available: if switching { u16::MAX as usize } else { 0 }, first: true }
    }

    fn admit(&mut self, n: usize) -> bool {
        let work = n.max(4096);
        // A single custom model can be larger than the aggregate allowance.
        if !self.first && self.available < work {
            return false;
        }
        self.first = false;
        self.available = self.available.saturating_sub(work);
        true
    }
}

pub(super) struct PristineTemplateCache {
    polygonal: bool,
    lab_active: bool,
    seg_emitted: Vec<usize>,
    model_parts: std::collections::BTreeMap<ModelKey, ModelParts>,
    intact_pbr: IntactPbrMeshCache,
    entries: [[Option<Vec<CachedPart>>; TINT_BUCKETS]; RangeUnitKind::COUNT],
}

impl Default for PristineTemplateCache {
    fn default() -> Self {
        Self {
            polygonal: false,
            lab_active: false,
            seg_emitted: Vec::new(),
            model_parts: default(),
            intact_pbr: default(),
            entries: std::array::from_fn(|_| std::array::from_fn(|_| None)),
        }
    }
}

impl PristineTemplateCache {
    pub(super) fn get_or_build(
        &mut self,
        kind: RangeUnitKind,
        tint_bucket: u8,
        pristine: &voxel::unit::UnitBody,
        skins: &SkinBindings,
        meshes: &mut Assets<Mesh>,
    ) -> &[CachedPart] {
        let kind_idx = kind.index();
        let bucket_idx = usize::from(tint_bucket).min(TINT_BUCKETS - 1);
        let slot = &mut self.entries[kind_idx][bucket_idx];
        let valid = slot
            .as_ref()
            .is_some_and(|parts| parts.iter().all(|p| meshes.contains(&p.handle)));
        if !valid {
            *slot = Some(
                build_pristine(kind, bucket_idx as u8, pristine, skins, self.polygonal)
                    .into_iter()
                    .map(|mut b| {
                        // Section view needs the original vertices in the main world.
                        b.mesh.asset_usage |= RenderAssetUsages::MAIN_WORLD;
                        CachedPart {
                            handle: meshes.add(b.mesh),
                            finish: b.finish,
                            local: b.local,
                            segment: b.segment,
                            turret: b.turret,
                        }
                    })
                    .collect(),
            );
        }
        slot.as_ref().unwrap()
    }
}

pub(super) fn pristine_template_parts<'a>(
    cache: &'a mut PristineTemplateCache,
    kind: RangeUnitKind,
    tint_bucket: u8,
    pristine: &voxel::unit::UnitBody,
    skins: &SkinBindings,
    meshes: &mut Assets<Mesh>,
) -> &'a [CachedPart] {
    cache.get_or_build(kind, tint_bucket, pristine, skins, meshes)
}

fn matches_pristine_body(
    body: &voxel::unit::UnitBody,
    pristine: &voxel::unit::UnitBody,
) -> bool {
    body.mm == pristine.mm
        && body.turret_y == pristine.turret_y
        && body.vol.nx == pristine.vol.nx
        && body.vol.ny == pristine.vol.ny
        && body.vol.nz == pristine.vol.nz
        && body.vol.cols == pristine.vol.cols
        && body.segments.len() == pristine.segments.len()
        && body.segments.iter().zip(&pristine.segments).all(|(a, b)| {
            a.attach == b.attach
                && a.body.mm == b.body.mm
                && a.body.vol.nx == b.body.vol.nx
                && a.body.vol.ny == b.body.vol.ny
                && a.body.vol.nz == b.body.vol.nz
                && a.body.vol.cols == b.body.vol.cols
        })
}

pub(super) fn is_pristine_unit(
    revision: Revision,
    unit: &sim_core::blast::RangeUnit,
    pristine: &voxel::unit::UnitBody,
) -> bool {
    revision.damage == 0
        && revision.removed == 0
        && !revision.dead
        && unit.status.alive
        && unit.removed.is_empty()
        && unit.seg_removed.is_empty()
        && unit.dents.is_empty()
        && unit.segment_dents().is_empty()
        && unit.seg_gone.iter().all(|&gone| !gone)
        && matches_pristine_body(&unit.body, pristine)
}

pub(super) fn split_crawler_cutter(
    body: &voxel::unit::UnitBody,
) -> (voxel::unit::UnitBody, voxel::unit::UnitBody) {
    let mut hull = body.clone();
    let mut head = voxel::unit::UnitBody::new_scaled(
        body.vol.nx,
        body.vol.ny,
        body.vol.nz,
        8,
        body.mm,
    );
    // Both pictures retain the template frame. Their complementary masks
    // assign each visible detail to either the rotor or the fixed housing.
    head.turret_y = body.turret_y;
    let x_end = 174usize.min(usize::from(body.vol.nx));
    for x in 150..x_end {
        for y in 0..usize::from(body.vol.ny) {
            for z in 0..usize::from(body.vol.nz) {
                if body.vol.get(x, y, z) && body.part_at(x, y, z) == voxel::unit::Part::Weapon {
                    head.set(x, y, z, voxel::unit::Part::Weapon);
                    head.set_finish(x, y, z, body.finish_at(x, y, z));
                    hull.remove(x, y, z);
                }
            }
        }
    }
    (hull, head)
}

fn rail_pieces(pieces: Vec<rolling::Piece>, dead: bool) -> Vec<Built> {
    pieces.into_iter().map(|mut piece| {
        if dead && matches!(piece.surface, Surface::Shell(_)) {
            wreck::charred_pbr(&mut piece.buf);
        }
        Built {
            mesh: model_atlas::into_pbr_mesh(piece.buf),
            finish: piece.surface,
            local: Transform::from_translation(piece.offset),
            segment: piece.motion,
            turret: false,
            // A shared atlas doesn't identify a particular lane count or axle.
            intact: false,
        }
    }).collect()
}

fn build_pristine(
    kind: RangeUnitKind,
    tint_bucket: u8,
    pristine: &voxel::unit::UnitBody,
    skins: &SkinBindings,
    detailed: bool,
) -> Vec<Built> {
    let tint = tint_of_bucket(tint_bucket);
    let centre = Vec3::from(render::model::root_centre(pristine));
    if detailed && kind.rail_car() {
        if let Some(parts) = rolling::pieces(
            kind, pristine, centre.to_array(), tint, rolling::State::Intact { moving: true },
            |_| true, |_| 0.,
        ) {
            return rail_pieces(parts, false);
        }
    }
    let mut result = Vec::new();
    let draw = |result: &mut Vec<Built>,
                body: &voxel::unit::UnitBody,
                pivot: [f32; 3],
                pos: Vec3,
                rot: Quat,
                segment: Option<usize>,
                rows: (usize, usize),
                turret: bool| {
        let mut bufs = std::array::from_fn(|_| MeshBuf::default());
        if !matches!(segment, None | Some(255))
            || render::model::tower_mesh(kind, body, turret, tint, &mut bufs, |_| 0.0).is_none()
        {
            render::model::unit_to_mesh(
                body,
                tint,
                rows,
                pivot,
                &mut bufs,
                render::model::stock_paint(kind, segment),
                |_| 0.0,
            );
        }
        if detailed && rows.0 < rows.1 {
            polygon::series::draw(kind, body, segment, turret, pivot, tint, &mut bufs,
                |[x,y,z]| (rows.0..rows.1).contains(&usize::from(y))
                    && body.vol.get(x.into(), y.into(), z.into()),
                |_| 0., None);
        }
        let scale = body.mm as f32 / voxel::unit::WORLD_MM as f32;
        for (k, buf) in bufs.iter_mut().enumerate() {
            if buf.idx.is_empty() {
                continue;
            }
            if kind == RangeUnitKind::ArtilleryTurretT3
                && k == usize::from(voxel::unit::FINISH_STEEL - 1)
            {
                siege_steel(buf);
            }
            render::unit_surface::weather(buf, k);
            for p in &mut buf.pos {
                *p = p.map(|v| v * scale);
            }
            result.push(Built {
                mesh: mesh(buf),
                finish: Surface::Finish(k),
                local: Transform::from_translation(pos).with_rotation(rot),
                segment,
                turret,
                intact: true,
            });
        }
    };
    let (shell, cutter) = if kind == RangeUnitKind::Crawler {
        let (hull, head) = split_crawler_cutter(pristine);
        (Some(hull), Some(head))
    } else {
        (None, None)
    };
    let root = shell.as_ref().unwrap_or(pristine);
    draw(
        &mut result,
        root,
        centre.to_array(),
        Vec3::ZERO,
        Quat::IDENTITY,
        None,
        (0, usize::from(pristine.turret_y)),
        false,
    );
    draw(
        &mut result,
        root,
        centre.to_array(),
        Vec3::ZERO,
        Quat::IDENTITY,
        None,
        (usize::from(pristine.turret_y), usize::MAX),
        true,
    );
    if let Some(head) = &cutter {
        draw(
            &mut result,
            head,
            centre.to_array(),
            Vec3::ZERO,
            Quat::IDENTITY,
            Some(255),
            (0, usize::MAX),
            false,
        );
    }
    for (seg, (segment, frame)) in pristine
        .segments
        .iter()
        .zip(render::model::segment_frames(pristine, 0.01))
        .enumerate()
    {
        let clipped = skins.clipped(pristine, pristine, seg);
        draw(
            &mut result,
            &clipped,
            render::model::pivot_centre(&segment.attach),
            frame.pos,
            frame.rot,
            Some(seg),
            (0, usize::MAX),
            frame.turret,
        );
    }
    result
}
/// The siege turret uses ivory armour and team-coloured stripes, while
/// retaining the existing steel material and ordinary destructible voxels.
pub(super) fn siege_steel(buf: &mut MeshBuf) {
    let ivory = look::to_linear([0.84, 0.82, 0.77]);
    for c in &mut buf.col {
        c[0] = ivory[0];
        c[1] = ivory[1];
        c[2] = ivory[2];
    }
}
#[cfg(test)]
fn build(unit: &Snapshot, pristine: &voxel::unit::UnitBody, skins: &SkinBindings) -> Vec<Built> {
    build_body(unit, pristine, skins, None, StockView::Cells, None)
}

fn root_rows_pristine(
    snapshot: &Snapshot,
    pristine: &voxel::unit::UnitBody,
    y0: u8,
    y1: u8,
) -> bool {
    let vol = &snapshot.body.vol;
    let pvol = &pristine.vol;
    if vol.nx != pvol.nx
        || vol.ny != pvol.ny
        || vol.nz != pvol.nz
        || vol.words != pvol.words
    {
        return false;
    }
    let hi = y1.min(pvol.ny);
    if y0 >= hi {
        return true;
    }
    if snapshot.dents.keys().any(|&[_, y, _]| y >= y0 && y < hi) {
        return false;
    }
    let ny = usize::from(pvol.ny);
    let nz = usize::from(pvol.nz);
    let words = usize::from(pvol.words);
    let row0 = usize::from(y0);
    let row1 = usize::from(hi);
    for z in 0..nz {
        let start = (z * ny + row0) * words;
        let end = (z * ny + row1) * words;
        if vol.cols[start..end] != pvol.cols[start..end] {
            return false;
        }
    }
    true
}

// A damaged bearing does not invalidate the other wheels or the hull, and
// a damaged lower hull does not invalidate an untouched turret/cannons (or vice versa).
// A bit is set only when the exact immutable template handles will be
// installed together with the newly built parts of this same snapshot.
fn reusable_groups(snapshot: &Snapshot, pristine: &voxel::unit::UnitBody) -> GroupMask {
    if snapshot.revision.dead {
        return GroupMask::EMPTY;
    }
    let body = &snapshot.body;
    let mut mask = GroupMask::EMPTY;
    if pristine.turret_y == 0 {
        if snapshot.dents.is_empty() && body.vol.cols == pristine.vol.cols {
            mask.insert(None);
        }
    } else {
        if root_rows_pristine(snapshot, pristine, 0, pristine.turret_y) {
            mask.insert(None);
        }
        if root_rows_pristine(snapshot, pristine, pristine.turret_y, pristine.vol.ny) {
            mask.insert_root_turret();
        }
    }
    let mut dented = GroupMask::EMPTY;
    for &(s, _) in snapshot.segment_dents.keys() {
        dented.insert(Some(usize::from(s)));
    }
    for (i, (a, b)) in body.segments.iter().zip(&pristine.segments).enumerate() {
        if i < GroupMask::MAX_SEGMENTS
            && !snapshot.seg_gone[i]
            && a.attach == b.attach
            && a.body.vol.cols == b.body.vol.cols
            && !dented.contains(Some(i))
        {
            mask.insert(Some(i));
        }
    }
    mask
}

#[derive(Clone, Copy)]
struct ModelDraw<'a> {
    pack: &'a polygon::Pack,
    polygonal: bool,
    shared: GroupMask,
    atlas: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StockView {
    Imported,
    Cells,
    Equipped,
}

fn build_body(
    unit: &Snapshot,
    pristine: &voxel::unit::UnitBody,
    skins: &SkinBindings,
    raster: Option<&str>,
    view: StockView,
    model: Option<ModelDraw<'_>>,
) -> Vec<Built> {
    let stock = view != StockView::Imported;
    let config = &unit.config;
    let shared = model.map_or(GroupMask::EMPTY, |p| p.shared);
    // A bound body always uses the same ownership map, including with F3 off.
    let id = unit.id;
    let mut result = Vec::new();
    let centre = Vec3::from(render::model::root_centre(&unit.body));
    if view == StockView::Equipped && unit.revision.kind.rail_car() && model.is_none() {
        let body = &unit.body;
        let intact = unit.revision.removed == 0 && unit.dents.is_empty()
            && rolling::original(unit.revision.kind, body)
                .is_some_and(|base| base.vol.cols == body.vol.cols);
        let state = if intact {
            rolling::State::Intact { moving: !unit.revision.dead }
        } else if unit.revision.dead {
            rolling::State::Damaged
        } else {
            rolling::State::Struck
        };
        if let Some(parts) = rolling::pieces(
            unit.revision.kind, body, centre.to_array(), body_tint(unit.allied, id), state,
            |[x, y, z]| body.vol.get(x.into(), y.into(), z.into()),
            |cell| unit.dents.get(&cell).map_or(0., |&work| {
                let cost = sim_core::blast::unit_work(body, cell.map(usize::from), config);
                (work as f32 / cost.max(1) as f32).clamp(0., 1.)
            }),
        ) {
            return rail_pieces(parts, unit.revision.dead);
        }
    }
    let split_tools = model.and_then(|plan| {
        select_foundry_crawler_tools(
            pristine,
            plan.polygonal,
            unit.revision.dead,
            unit.dents.is_empty(),
            unit.body.vol.cols == pristine.vol.cols,
        )
    });
    let split_cannons = model.and_then(|plan| {
        select_foundry_cannons(pristine, plan.polygonal, unit.revision.dead)
    });
    let split_root_turret = pristine.turret_y != 0;
    let is_part_shared = |segment: Option<usize>, turret: bool| -> bool {
        let group = cache_group_parts(segment, split_tools.is_some(), split_cannons.is_some());
        if split_root_turret && group.is_none() && turret {
            shared.contains_root_turret()
        } else {
            shared.contains(group)
        }
    };
    let is_part_intact = |local: Option<usize>, body: &voxel::unit::UnitBody, turret: bool| -> bool {
        if unit.revision.dead {
            return false;
        }
        match local {
            Some(s) => {
                s < pristine.segments.len()
                    && !unit.seg_gone[s]
                    && unit.body.segments[s].attach == pristine.segments[s].attach
                    && body.vol.cols == pristine.segments[s].body.vol.cols
                    && !unit
                        .segment_dents
                        .keys()
                        .any(|&(seg_i, _)| usize::from(seg_i) == s)
                    && (!stock || unit.dents.is_empty())
            }
            None if split_root_turret => {
                if turret {
                    root_rows_pristine(unit, pristine, pristine.turret_y, pristine.vol.ny)
                } else {
                    root_rows_pristine(unit, pristine, 0, pristine.turret_y)
                }
            }
            None => unit.dents.is_empty() && unit.body.vol.cols == pristine.vol.cols,
        }
    };
    let draw = |result: &mut Vec<Built>,
                body: &voxel::unit::UnitBody,
                pivot: [f32; 3],
                pos: Vec3,
                rot: Quat,
                segment: Option<usize>,
                rows: (usize, usize),
                turret: bool| {
        let group = cache_group_parts(segment, split_tools.is_some(), split_cannons.is_some());
        if is_part_shared(segment, turret) || (model.is_some() && rows.0 == rows.1) {
            return;
        }
        let mut bufs = std::array::from_fn(|_| MeshBuf::default());
        // Every segment owns local cells. Only Foundry root sub-part sentinels
        // share the chassis/turret volume. Root dents can cross through skin links.
        let is_foundry_root_part = |s: usize| {
            s == FOUNDRY_CRAWLER_DRUM_SEG
                || (split_tools.is_some()
                    && matches!(s, FOUNDRY_CRAWLER_BORE_SEG | FOUNDRY_CRAWLER_MAST_SEG))
                || (split_cannons.is_some()
                    && matches!(s, FOUNDRY_CANNON_0_SEG | FOUNDRY_CANNON_1_SEG))
        };
        let local = segment.filter(|&s| !is_foundry_root_part(s));
        let (before, now) = match local {
            Some(s) => (&pristine.segments[s].body.vol, &body.vol),
            None => (&pristine.vol, &unit.body.vol),
        };
        let dims_match = (before.nx, before.ny, before.nz, pristine.mm)
            == (now.nx, now.ny, now.nz, unit.body.mm);
        let lost = |v: Vec3| {
            if !dims_match {
                return false;
            }
            let [x, y, z] = v.floor().as_ivec3().to_array().map(|q| q as usize);
            x < before.nx as usize && y < before.ny as usize && z < before.nz as usize
                && before.get(x, y, z)
                && !(x < now.nx as usize && y < now.ny as usize && z < now.nz as usize && now.get(x, y, z))
        };
        let dent = |cell: [u8; 3]| {
            let severity = |body: &voxel::unit::UnitBody, p: [u8; 3], work| {
                let cost = sim_core::blast::unit_work(body, p.map(usize::from), config);
                (work as f32 / cost.max(1) as f32).clamp(0.0, 1.0)
            };
            let Some(seg) = local else {
                return unit.dents.get(&cell).map_or(0., |&work| severity(body, cell, work));
            };
            let direct = unit.segment_dents.get(&(seg as u8, cell))
                .map_or(0., |&work| severity(body, cell, work));
            if !stock || unit.dents.is_empty() {
                return direct;
            }
            let backing = skins.owner(pristine, seg, cell)
                .and_then(|p| unit.dents.get(&p).map(|&work| severity(&unit.body, p, work)))
                .unwrap_or(0.);
            direct.max(backing)
        };
        let tower = if stock && matches!(segment, None | Some(255)) && raster.is_none() {
            render::model::tower_mesh(
                unit.revision.kind, body, turret, body_tint(unit.allied, id), &mut bufs, dent,
            )
        } else {
            None
        };
        let damaged_part =
            segment.filter(|&s| raster.is_none() && !is_foundry_root_part(s) && unit.revision.damage > 0);
        let mut pbr_meshes = Vec::new();
        let owners = if let Some(plan) = model {
            let present = |[x, y, z]: [u8; 3]| {
                (rows.0..rows.1).contains(&usize::from(y))
                    && body.vol.get(x as usize, y as usize, z as usize)
            };
            let view = polygon::View::select(plan.polygonal, plan.atlas);
            let cannon_split = split_cannons.filter(|_| {
                turret
                    && matches!(
                        segment,
                        None | Some(FOUNDRY_CANNON_0_SEG..=FOUNDRY_CANNON_1_SEG)
                    )
            });
            let tool_split = split_tools.filter(|_| {
                matches!(
                    segment,
                    None | Some(FOUNDRY_CRAWLER_BORE_SEG..=FOUNDRY_CRAWLER_DRUM_SEG)
                )
            });
            if plan.pack.is_pbr() && plan.polygonal {
                if let Some(cannons) = cannon_split {
                    let want = match segment {
                        None => FoundryCannonPart::Turret,
                        Some(FOUNDRY_CANNON_0_SEG) => FoundryCannonPart::Cannon0,
                        Some(FOUNDRY_CANNON_1_SEG) => FoundryCannonPart::Cannon1,
                        _ => unreachable!(),
                    };
                    pbr_meshes.extend(plan.pack.pbr_surfaces_partitioned_by(
                        group,
                        pivot,
                        body_tint(unit.allied, id),
                        present,
                        |cell| cannons.classify(cell) as u8,
                        want as u8,
                        dent,
                    ));
                } else if let Some(tools) = tool_split {
                    let want = match segment {
                        None => FoundryCrawlerPart::Hull,
                        Some(FOUNDRY_CRAWLER_DRUM_SEG) => FoundryCrawlerPart::Drum,
                        Some(FOUNDRY_CRAWLER_MAST_SEG) => FoundryCrawlerPart::Mast,
                        Some(FOUNDRY_CRAWLER_BORE_SEG) => FoundryCrawlerPart::Bore,
                        _ => unreachable!(),
                    };
                    pbr_meshes.extend(plan.pack.pbr_surfaces_partitioned_by(
                        group,
                        pivot,
                        body_tint(unit.allied, id),
                        present,
                        |cell| tools.classify(cell) as u8,
                        want as u8,
                        dent,
                    ));
                } else {
                    pbr_meshes.extend(plan.pack.pbr_surfaces(
                        group, pivot, body_tint(unit.allied, id), present, dent, None,
                    ));
                }
            } else if let Some(cannons) = cannon_split {
                let want = match segment {
                    None => FoundryCannonPart::Turret,
                    Some(FOUNDRY_CANNON_0_SEG) => FoundryCannonPart::Cannon0,
                    Some(FOUNDRY_CANNON_1_SEG) => FoundryCannonPart::Cannon1,
                    _ => unreachable!(),
                };
                plan.pack.draw_partitioned_by(
                    group,
                    pivot,
                    body_tint(unit.allied, id),
                    &mut bufs,
                    present,
                    |cell| cannons.classify(cell) as u8,
                    want as u8,
                    dent,
                    view,
                );
            } else if let Some(tools) = tool_split {
                let want = match segment {
                    None => FoundryCrawlerPart::Hull,
                    Some(FOUNDRY_CRAWLER_DRUM_SEG) => FoundryCrawlerPart::Drum,
                    Some(FOUNDRY_CRAWLER_MAST_SEG) => FoundryCrawlerPart::Mast,
                    Some(FOUNDRY_CRAWLER_BORE_SEG) => FoundryCrawlerPart::Bore,
                    _ => unreachable!(),
                };
                plan.pack.draw_partitioned_by(
                    group,
                    pivot,
                    body_tint(unit.allied, id),
                    &mut bufs,
                    present,
                    |cell| tools.classify(cell) as u8,
                    want as u8,
                    dent,
                    view,
                );
            } else {
                plan.pack.draw(
                    group,
                    pivot,
                    body_tint(unit.allied, id),
                    &mut bufs,
                    present,
                    dent,
                    view,
                );
            }
            None
        } else if let Some(seg) = damaged_part {
            // A segment cell belongs to this part, regardless of its pose,
            // bevel normal or the location of a neighbouring hull panel.
            render::model::segment_to_mesh(
                body, &pristine.segments[seg].body, body_tint(unit.allied, id), pivot, &mut bufs,
                if stock { render::model::stock_paint(unit.revision.kind, segment) } else { None },
                dent,
            );
            None
        } else if let Some(micro) = raster {
            let local = segment.map(|seg| render::model::segment_micro(pristine,seg,micro));
            let micro = local.as_deref().unwrap_or(micro);
            if rows.0 == rows.1 {
                return;
            }
            Some(render::model::imported_body_to_mesh(
                body, body_tint(unit.allied, id), pivot, &mut bufs, micro, dent,
            ))
        } else if tower.is_some() {
            tower
        } else {
            render::model::unit_to_mesh(
                body,
                body_tint(unit.allied, id),
                rows,
                pivot,
                &mut bufs,
                if stock {
                    render::model::stock_paint(unit.revision.kind, segment)
                } else {
                    None
                },
                dent,
            )
        };
        let base_len = bufs.each_ref().map(|b| b.pos.len());
        if view == StockView::Equipped && rows.0 < rows.1 {
            polygon::series::draw(unit.revision.kind, body, segment, turret, pivot,
                body_tint(unit.allied, id), &mut bufs,
                |[x,y,z]| (rows.0..rows.1).contains(&usize::from(y)) &&
                    body.vol.get(x.into(),y.into(),z.into()),dent,None);
        }
        let part_intact = is_part_intact(local, body, turret);
        let mut batch = model
            .filter(|p| p.polygonal && p.atlas && !p.pack.is_pbr())
            .map(|_| model_atlas::buffer(bufs.iter()));
        for (pbr_finish, mut pbuf) in pbr_meshes {
            let scale = body.mm as f32 / voxel::unit::WORLD_MM as f32;
            for p in &mut pbuf.pos {
                *p = p.map(|v| v * scale);
            }
            // Match detached sections: sample soot after conversion to world units.
            if unit.revision.dead && matches!(pbr_finish, Surface::Shell(_)) {
                wreck::charred_pbr(&mut pbuf);
            }
            result.push(Built {
                mesh: model_atlas::into_pbr_mesh(pbuf),
                finish: pbr_finish,
                local: Transform::from_translation(pos).with_rotation(rot),
                segment,
                turret,
                intact: part_intact && !matches!(pbr_finish, Surface::Cut),
            });
        }
        for (k, buf) in bufs.iter_mut().enumerate() {
            if buf.idx.is_empty() {
                continue;
            }
            if unit.revision.kind == RangeUnitKind::ArtilleryTurretT3
                && k == usize::from(voxel::unit::FINISH_STEEL - 1)
            {
                siege_steel(buf);
            }
            if model.is_none() || !unit.revision.dead {
                render::unit_surface::weather(buf, k);
            }
            if model.is_none() && unit.revision.damage > 0 && damaged_part.is_none() {
                // Quadrant ownership covers the voxel hull. The continuous
                // parts already used their own clipped owners and dent depths.
                for j in 0..base_len[k] {
                    let normal = Vec3::from(buf.nrm[j]);
                    let local = Vec3::from(buf.pos[j]) + Vec3::from(pivot) - normal * 0.08;
                    let cell = local.floor().as_ivec3();
                    let local_cell = cell.cmpge(IVec3::ZERO).all().then_some([
                        cell.x as u8,
                        cell.y as u8,
                        cell.z as u8,
                    ]);
                    let face = owners.as_ref().map(|cells| cells[k][j / 4]);
                    let owner = face.map(|f| f.cell).or(local_cell);
                    let severity = owner.map_or(0.0, dent);
                    if severity > 0.0 {
                        let mark = owner.or(local_cell).unwrap();
                        let p = Vec3::from(mark.map(|v| v as f32)) + Vec3::splat(0.5);
                        let grain = (p.dot(Vec3::new(17.1, 7.7, 23.3)).sin() * 437.1)
                            .fract()
                            .abs();
                        let steel = Vec3::new(0.14, 0.155, 0.165) * (0.65 + grain * 0.7);
                        let burned = Vec3::new(0.026, 0.03, 0.035);
                        let col = steel.lerp(burned, severity * 0.85);
                        buf.col[j] = [col.x, col.y, col.z, 1.0];
                        // Sub-voxel deformation is presentation of the
                        // persisted work, never a second collision body.
                        if owners.is_none() {
                            buf.pos[j] = (Vec3::from(buf.pos[j]) - normal * severity * 0.13).to_array();
                        }
                    }
                    let Some(owner) = owner else {
                        continue;
                    };
                    let p = Vec3::from(owner.map(|v| v as f32)) + Vec3::splat(0.5);
                    let outward = face.map_or(normal, |face| face.outward());
                    let cut = lost(p + outward * 0.55);
                    let scorched = cut
                        || [
                            Vec3::X,
                            Vec3::NEG_X,
                            Vec3::Y,
                            Vec3::NEG_Y,
                            Vec3::Z,
                            Vec3::NEG_Z,
                        ]
                        .iter()
                        .any(|d| lost(p + *d * 1.4));
                    if scorched {
                        let grain = (p.dot(Vec3::new(17.1, 7.7, 23.3)).sin() * 437.1)
                            .fract()
                            .abs();
                        let c = if cut {
                            0.038 + grain * 0.065
                        } else {
                            0.025 + grain * 0.022
                        };
                        buf.col[j] = [c, c * 0.95, c * 0.87, 1.0];
                    }
                }
            }
            if unit.revision.dead {
                wreck::charred(buf, k);
            } else {
                render::model::finish_damage(buf, false);
            }
            let scale = body.mm as f32 / voxel::unit::WORLD_MM as f32;
            for p in &mut buf.pos {
                *p = p.map(|v| v * scale);
            }
            if let Some(dst) = &mut batch {
                model_atlas::append(dst,buf);
            } else {
                result.push(Built {
                    mesh: mesh(buf),
                    finish: Surface::Finish(k),
                    local: Transform::from_translation(pos).with_rotation(rot),
                    segment,
                    turret,
                    intact: part_intact,
                });
            }
        }
        if let Some(buf) = batch.filter(|b| !b.idx.is_empty()) {
            result.push(Built {
                mesh: model_atlas::into_mesh(buf),
                finish: Surface::Finish(model_atlas::CHANNEL),
                local: Transform::from_translation(pos).with_rotation(rot),
                segment,
                turret,
                intact: part_intact,
            });
        }
    };
    // The cutter remains authoritative voxels of the hull for damage and
    // mining, but gets its own picture so it can pivot and spin.
    let (shell, cutter) = if stock && unit.revision.kind == RangeUnitKind::Crawler {
        let (hull, head) = split_crawler_cutter(&unit.body);
        (Some(hull), Some(head))
    } else {
        (None, None)
    };
    let root = shell.as_ref().unwrap_or(&unit.body);
    let pbr_polygonal_plan = model.filter(|p| p.pack.is_pbr() && p.polygonal);
    let root_dent = |cell: [u8; 3]| {
        unit.dents.get(&cell).map_or(0., |&work| {
            let cost = sim_core::blast::unit_work(root, cell.map(usize::from), config);
            (work as f32 / cost.max(1) as f32).clamp(0.0, 1.0)
        })
    };
    if let (Some(plan), Some(tools), None) = (pbr_polygonal_plan, split_tools, cutter.as_ref()) {
        // Single-pass multi-partition emission for Foundry Crawler `[Hull, Drum, Mast, Bore]`
        // (avoids 4 separate full-frame scans and remap allocations).
        if !is_part_shared(None, false) {
            let present = |[x, y, z]: [u8; 3]| root.vol.get(x as usize, y as usize, z as usize);
            let multi = plan.pack.pbr_surfaces_partitioned_multi(
                None,
                centre.to_array(),
                body_tint(unit.allied, id),
                present,
                |cell| tools.classify(cell) as u8,
                4,
                0b1111,
                root_dent,
            );
            let part_intact = is_part_intact(None, root, false);
            let scale = root.mm as f32 / voxel::unit::WORLD_MM as f32;
            let segs = [
                None,
                Some(FOUNDRY_CRAWLER_DRUM_SEG),
                Some(FOUNDRY_CRAWLER_MAST_SEG),
                Some(FOUNDRY_CRAWLER_BORE_SEG),
            ];
            for (seg, surfaces) in segs.into_iter().zip(multi) {
                for (pbr_finish, mut pbuf) in surfaces {
                    for p in &mut pbuf.pos {
                        *p = p.map(|v| v * scale);
                    }
                    if unit.revision.dead && matches!(pbr_finish, Surface::Shell(_)) {
                        wreck::charred_pbr(&mut pbuf);
                    }
                    result.push(Built {
                        mesh: model_atlas::into_pbr_mesh(pbuf),
                        finish: pbr_finish,
                        local: Transform::IDENTITY,
                        segment: seg,
                        turret: false,
                        intact: part_intact && !matches!(pbr_finish, Surface::Cut),
                    });
                }
            }
        }
    } else {
        draw(
            &mut result,
            root,
            centre.to_array(),
            Vec3::ZERO,
            Quat::IDENTITY,
            None,
            (
                0,
                if !stock && unit.body.turret_y == 0 {
                    usize::MAX
                } else {
                    unit.body.turret_y as usize
                },
            ),
            false,
        );
        if let Some(head) = &cutter {
            draw(
                &mut result,
                head,
                centre.to_array(),
                Vec3::ZERO,
                Quat::IDENTITY,
                Some(FOUNDRY_CRAWLER_DRUM_SEG),
                (0, usize::MAX),
                false,
            );
        } else if split_tools.is_some() {
            draw(
                &mut result,
                root,
                centre.to_array(),
                Vec3::ZERO,
                Quat::IDENTITY,
                Some(FOUNDRY_CRAWLER_DRUM_SEG),
                (0, usize::MAX),
                false,
            );
            draw(
                &mut result,
                root,
                centre.to_array(),
                Vec3::ZERO,
                Quat::IDENTITY,
                Some(FOUNDRY_CRAWLER_MAST_SEG),
                (0, usize::MAX),
                false,
            );
            draw(
                &mut result,
                root,
                centre.to_array(),
                Vec3::ZERO,
                Quat::IDENTITY,
                Some(FOUNDRY_CRAWLER_BORE_SEG),
                (0, usize::MAX),
                false,
            );
        }
    }
    if stock || unit.body.turret_y != 0 {
        if let (Some(plan), Some(cannons)) = (pbr_polygonal_plan, split_cannons) {
            // Single-pass multi-partition emission for Foundry Tank `[Turret, Cannon0, Cannon1]`
            // (avoids 3 separate full-turret scans and remap allocations).
            if !is_part_shared(None, true) {
                let ty = unit.body.turret_y;
                let present = |[x, y, z]: [u8; 3]| {
                    y >= ty && root.vol.get(x as usize, y as usize, z as usize)
                };
                let (part_count, want_mask) = if cannons.has_cannon_1() {
                    (3, 0b111)
                } else {
                    (2, 0b011)
                };
                let multi = plan.pack.pbr_surfaces_partitioned_multi(
                    None,
                    centre.to_array(),
                    body_tint(unit.allied, id),
                    present,
                    |cell| cannons.classify(cell) as u8,
                    part_count,
                    want_mask,
                    root_dent,
                );
                let part_intact = is_part_intact(None, root, true);
                let scale = root.mm as f32 / voxel::unit::WORLD_MM as f32;
                let segs = [
                    None,
                    Some(FOUNDRY_CANNON_0_SEG),
                    Some(FOUNDRY_CANNON_1_SEG),
                ];
                for (seg, surfaces) in segs.into_iter().take(part_count).zip(multi) {
                    for (pbr_finish, mut pbuf) in surfaces {
                        for p in &mut pbuf.pos {
                            *p = p.map(|v| v * scale);
                        }
                        if unit.revision.dead && matches!(pbr_finish, Surface::Shell(_)) {
                            wreck::charred_pbr(&mut pbuf);
                        }
                        result.push(Built {
                            mesh: model_atlas::into_pbr_mesh(pbuf),
                            finish: pbr_finish,
                            local: Transform::IDENTITY,
                            segment: seg,
                            turret: true,
                            intact: part_intact && !matches!(pbr_finish, Surface::Cut),
                        });
                    }
                }
            }
        } else {
            draw(
                &mut result,
                root,
                centre.to_array(),
                Vec3::ZERO,
                Quat::IDENTITY,
                None,
                (unit.body.turret_y as usize, usize::MAX),
                true,
            );
            if let Some(cannons) = split_cannons {
                draw(
                    &mut result,
                    root,
                    centre.to_array(),
                    Vec3::ZERO,
                    Quat::IDENTITY,
                    Some(FOUNDRY_CANNON_0_SEG),
                    (unit.body.turret_y as usize, usize::MAX),
                    true,
                );
                if cannons.has_cannon_1() {
                    draw(
                        &mut result,
                        root,
                        centre.to_array(),
                        Vec3::ZERO,
                        Quat::IDENTITY,
                        Some(FOUNDRY_CANNON_1_SEG),
                        (unit.body.turret_y as usize, usize::MAX),
                        true,
                    );
                }
            }
        }
    }
    for (seg, (segment, frame)) in unit
        .body
        .segments
        .iter()
        .zip(render::model::segment_frames(&unit.body, 0.01))
        .enumerate()
    {
        if unit.seg_gone[seg] {
            continue;
        }
        let clipped;
        let part = if !stock {
            &segment.body
        } else {
            clipped = skins.clipped(pristine, &unit.body, seg);
            &clipped
        };
        draw(
            &mut result,
            part,
            render::model::pivot_centre(&segment.attach),
            frame.pos,
            frame.rot,
            Some(seg),
            (0, usize::MAX),
            frame.turret,
        );
    }

    result
}

fn needs_entering_lab_rebuild(
    unit: &sim_core::blast::RangeUnit,
    pristine: &voxel::unit::UnitBody,
    seen: Option<Revision>,
) -> bool {
    if let Some(rev) = seen {
        return !is_pristine_unit(rev, unit, pristine);
    }
    !unit.status.alive
        || !unit.removed.is_empty()
        || !unit.seg_removed.is_empty()
        || !unit.dents.is_empty()
        || !unit.segment_dents().is_empty()
        || unit.seg_gone.iter().any(|&gone| gone)
        || !matches_pristine_body(&unit.body, pristine)
}

// A fully erased unit has no replacement geometry. Do not retain an
// intact silhouette over the new crater until a mesh worker returns an
// empty bundle. A surviving disconnected segment owns its own draw until
// the simulator hands it off, even when the central hull is already gone.
fn shell_erased(body: &voxel::unit::UnitBody, gone: &[bool]) -> bool {
    body.vol.cols.iter().all(|&bits| bits == 0)
        && body.segments.iter().enumerate().all(|(i, segment)| {
            gone.get(i) == Some(&true) || segment.body.vol.cols.iter().all(|&bits| bits == 0)
        })
}

pub(super) fn update(
    mut commands: Commands,
    scene: Res<Scene>,
    mut art: ResMut<WitnessArt>,
    debris_art: Res<Art>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut cache: Local<PristineTemplateCache>,
    mut tissue: Local<holdfast::Materials>,
    mut anatomy: Local<holdfast::Cache>,
    geometry: Option<Res<PolygonModels>>,
    lab: Option<Res<laboratory::Laboratory>>,
    atlas: Option<Res<model_atlas::Atlas>>,
    mut pbr: model_atlas::PbrAccess,
    mut old: Query<(Entity, &Witness, AnyOf<(&mut MeshMaterial3d<StandardMaterial>, &mut model_atlas::ShellBase)>)>,
) {
    let art = &mut *art;
    let polygonal = geometry.is_some_and(|g| g.0);
    let batched = atlas.is_some();
    let lab_active = lab.as_ref().is_some_and(|l| l.active());
    let entering_lab = !cache.lab_active && lab_active
        && art.generation == scene.generation && !art.seen.is_empty();
    let switching = (cache.polygonal != polygonal || entering_lab)
        && art.generation == scene.generation && !art.seen.is_empty();
    if cache.polygonal != polygonal {
        // Keep the previous draw until replacement. Do not rewind the
        // removal cursor: a display toggle must not replay old debris.
        cache.polygonal = polygonal;
        cache.entries = std::array::from_fn(|_| std::array::from_fn(|_| None));
        for id in 0..scene.sim.units.len() {
            if unit_names::supports_models(&scene.sim, id) {
                if let Some(entry) = art.seen.get_mut(id) { *entry = None; }
                if let Some(job) = art.pending.get_mut(id) { *job = None; }
            }
        }
    }
    if cache.lab_active != lab_active {
        cache.lab_active = lab_active;
        if entering_lab {
            // Pre-damaged VXM2 shells dropped MAIN_WORLD CPU geometry in normal
            // combat; rebuild any non-pristine model units (including `seg_gone`,
            // pre-damaged checkpoints with empty removal journals, multi-frame
            // segment-only damage, dents, or wrecks) so Lab section cuts work.
            for (id, u) in scene.sim.units.iter().enumerate() {
                let pristine = u
                    .authored_template()
                    .map_or(&art.pristine[u.kind.index()], std::sync::Arc::as_ref);
                let seen = art.seen.get(id).copied().flatten();
                if needs_entering_lab_rebuild(u, pristine, seen)
                    && unit_names::supports_models(&scene.sim, id)
                {
                    if let Some(entry) = art.seen.get_mut(id) { *entry = None; }
                    if let Some(job) = art.pending.get_mut(id) { *job = None; }
                }
            }
        }
    }
    if art.generation != scene.generation {
        art.pending.clear();
        art.seen.clear();
        art.emitted.clear();
        art.cuts.clear();
        cache.seg_emitted.clear();
        anatomy.clear();
        art.generation = scene.generation;
    }
    // Replacing an authored body need not change the damage counter.
    anatomy.invalidate(&scene.sim, |id| {
        if let Some(slot) = art.pending.get_mut(id) { *slot = None; }
        if let Some(slot) = art.seen.get_mut(id) { *slot = None; }
    });
    art.geometry.update(
        &scene.sim,
        scene.generation,
        Cursor {
            generation: art.generation,
            counts: &art.emitted,
        },
        Sampling {
            stride: std::num::NonZeroUsize::new(97).unwrap(),
            per_unit: if fire::legacy_ejecta(&scene.sim) { 32 } else { 0 },
        },
    );
    // Timestamp the removal (root OR articulated segment), not asynchronous
    // mesh publication. Loaded damage starts cold. Keeping this outside the
    // mesh cache preserves F3.
    let tick = scene.sim.tick;
    art.cuts.resize(art.geometry.units.len(), None);
    for (id, unit) in art.geometry.units.iter().enumerate() {
        let removed = unit.revision.removed;
        let seg_removed = scene.sim.units.get(id).map_or(0, |u| u.seg_removed.len());
        if unit.revision.dead || (removed == 0 && seg_removed == 0) {
            art.cuts[id] = None;
        } else if art.emitted.get(id).is_some_and(|&last| removed > last)
            || cache.seg_emitted.get(id).is_some_and(|&last| seg_removed > last)
        {
            art.cuts[id] = Some(tick);
        }
    }
    // The simulator can hand a leg to the debris solver before a mesh
    // worker completes. A still-useful older hull may be shown for a
    // frame, but a detached part must never be shown in both places.
    // Extra picture-only attachments have no entry in seg_gone.
    let detached = |id: usize, part: Option<usize>| {
        part.and_then(|i| scene.sim.units.get(id)?.seg_gone.get(i)) == Some(&true)
    };
    let mut shed = Vec::new();
    for (entity, w, (plain, shell)) in &mut old {
        if detached(w.0, w.2) {
            shed.push((w.0, entity));
            continue;
        }
        let mut mat = plain.or_else(|| shell.map(|s| s.map_unchanged(|base| &mut base.0))).unwrap();
        if let Some(unit) = art.geometry.units.get(w.0) {
            if unit.revision.dead {
                // Darken immediately while the bounded mesh worker bakes soot.
                if let Some(burned) = tissue.burned_for(&mat.0).or_else(|| pbr.burned_for(&mat.0)) {
                    mat.0 = burned;
                } else if let Some(model) = atlas.as_ref().filter(|a| a.clean == mat.0) {
                    mat.0 = model.burned.clone();
                } else if let Some(finish) = art.materials.iter().position(|m| *m == mat.0) {
                    mat.0 = art.burned_materials[finish].clone();
                }
            } else if let Some(next) = pbr.bank.as_deref().and_then(|bank|
                bank.cooling(&mat.0, model_atlas::heat_bucket(art.cuts[w.0], tick))) {
                mat.0 = next;
            }
        } else {
            commands.entity(entity).despawn();
        }
    }
    let mut material = |art: &WitnessArt, finish: Surface, dead: bool, heat, organic: bool| {
        let Surface::Finish(finish) = finish else {
            return pbr.surface(finish, model_atlas::PbrState::attached(dead), heat).unwrap_or_else(|| {
                let bank = if dead { &art.burned_materials } else { &art.materials };
                bank[look::Finish::Plate as usize].clone()
            });
        };
        if organic {
            if let Some(materials) = pbr.materials.as_deref_mut() {
                return tissue.get(finish, dead, materials, pbr.images.as_deref_mut());
            }
        }
        if finish == model_atlas::CHANNEL {
            let atlas = atlas.as_deref().expect("static model materials");
            if dead { atlas.burned.clone() } else { atlas.clean.clone() }
        } else if dead {
            art.burned_materials[finish].clone()
        } else {
            art.materials[finish].clone()
        }
    };
    let count = art.geometry.units.len();
    art.seen.resize(count, None);
    art.emitted.resize(count, 0);
    cache.seg_emitted.resize(count, 0);
    art.pending.resize_with(count, || None);
    // Limit concurrent snapshots and CPU work, regardless of the unit count.
    let mut active = art.pending.iter().filter(|p| p.is_some()).count();
    let mut removed_cells = art.geometry.removed.iter().peekable();
    let mut replaced: Vec<bool> = Vec::new();
    let mut immediate = ImmediateBuilds::new(switching);
    let battle_mode = scene.sim.battle_mode();
    for (id, unit) in art.geometry.units.iter().enumerate() {
        let removed = unit.revision.removed;
        if let Some(at) = art.geometry.impact {
            let hit = Vec3::from(at.map(|v| v as f32));
            while removed_cells.peek().is_some_and(|cell| cell.unit == id) {
                let cell = removed_cells.next().unwrap();
                let p = cell.cell;
                let pos = Vec3::from(cell.position.map(|v| v as f32));
                let seed = f32::from(p[0] ^ p[1] ^ p[2]) / 63.0;
                commands.spawn((
                    Mesh3d(debris_art.cube.clone()),
                    MeshMaterial3d(debris_art.rock.clone()),
                    Transform::from_translation(pos).with_scale(Vec3::new(1.0 + seed, 0.35, 1.5)),
                    Ejecta {
                        velocity: (pos - hit).normalize_or_zero() * (20.0 + seed * 24.0)
                            + Vec3::Y * 24.0,
                        life: 4.0,
                    },
                ));
            }
        }

        art.emitted[id] = removed;
        cache.seg_emitted[id] = scene.sim.units.get(id).map_or(0, |u| u.seg_removed.len());
        if unit.revision.dead && art.seen[id] != Some(unit.revision)
            && scene.sim.units.get(id).is_some_and(|u| shell_erased(&u.body, &u.seg_gone))
        {
            if art.pending[id].take().is_some() {
                active -= 1;
            }
            if replaced.is_empty() {
                replaced.resize(count, false);
            }
            replaced[id] = true;
            art.seen[id] = Some(unit.revision);
            continue;
        }
        let kind_idx = unit.revision.kind.index();
        let mut custom = None;
        let pristine_ready = art.seen[id] != Some(unit.revision)
            && scene.sim.units.get(id).is_some_and(|live| {
                if live.kind != unit.revision.kind || live.at != unit.anchor { return false; }
                if let Some(body) = live.authored_template() {
                    let Some(pack) = unit_names::picture(&scene.sim, id) else { return false };
                    custom = Some((body,pack));
                    is_pristine_unit(unit.revision, live, body)
                } else {
                    is_pristine_unit(unit.revision, live, &art.pristine[kind_idx])
                }
            });
        // A pristine cold miss may already be building on a worker. Poll
        // that exact revision below. Cancelling it each frame would both
        // waste the worker and move the work back to the main thread.
        let pending_current = art.pending[id].as_ref().is_some_and(|p| p.revision == unit.revision);
        if pristine_ready && !pending_current {
            if art.pending[id].take().is_some() {
                active -= 1;
            }
            let allied = battle_mode.then(|| scene.sim.allied(id));
            let bucket = tint_bucket(allied, id);
            let parts = if let Some((template,pack)) = custom {
                let key = ModelKey::new(pack, polygonal, batched, bucket);
                let PristineTemplateCache {
                    model_parts,
                    intact_pbr,
                    ..
                } = &mut *cache;
                let slot = model_parts.entry(key).or_default();
                slot.validate(&meshes);
                slot.configure_crawler_tools(key, template);
                let all = GroupMask::all_groups_for(template);
                if slot.ready != all {
                    if !immediate.admit(pack.cell_count()) { continue; }
                    let Some(snapshot) = art.geometry.mesh(&scene.sim, scene.generation, id) else {
                        continue;
                    };
                    let epoch = slot.epoch;
                    let parts = build_body(
                        &snapshot, template, &SkinBindings::structural(template), Some(""), StockView::Imported,
                        Some(ModelDraw { pack, polygonal, shared: slot.ready, atlas:batched }),
                    );
                    let extra = slot.publish_with_pbr_cache(
                        parts,
                        all,
                        epoch,
                        &mut meshes,
                        Some((intact_pbr, tint_of_bucket(bucket))),
                    );
                    debug_assert!(extra.as_ref().is_some_and(Vec::is_empty));
                }
                slot.parts.as_slice()
            } else {
                pristine_template_parts(
                    &mut cache, unit.revision.kind, bucket,
                    &art.pristine[kind_idx], &art.skins[kind_idx], &mut meshes,
                )
            };
            // Only retire a visible unit when this frame installs its replacement.
            if replaced.is_empty() {
                replaced.resize(count, false);
            }
            replaced[id] = true;
            let base = Vec3::from(unit.anchor.map(|v| v as f32));
            for part in parts {
                let mut transform = part.local;
                transform.translation += base;
                commands.spawn((
                    Mesh3d(part.handle.clone()),
                    MeshMaterial3d(material(art,part.finish,false,None,false)),
                    transform,
                    Witness(id, part.local, part.segment, part.turret),
                ));
            }
            art.seen[id] = Some(unit.revision);
            continue;
        }
        // A damaged Studio checkpoint cannot use the pristine path. Give
        // a manual switch the same bounded publication path as an intact
        // model. Ordinary damage stays on the asynchronous worker queue.
        let instant = if switching {
            custom.and_then(|(template, pack)| {
                let snapshot = art.geometry.mesh(&scene.sim, scene.generation, id)?;
                if !immediate.admit(pack.cell_count()) { return None; }
                let key = ModelKey::new(pack, polygonal, batched, tint_bucket(snapshot.allied, id));
                let (shared, publish) = cache.model_parts.entry(key).or_default()
                    .prepare(&meshes, key, &snapshot, template);
                let parts = build_body(
                    &snapshot, template, &SkinBindings::structural(template), Some(""), StockView::Imported,
                    Some(ModelDraw { pack, polygonal, shared, atlas:batched }),
                );
                Some((snapshot.revision, publish, parts))
            })
        } else {
            None
        };
        let ready = instant.or_else(|| {
            let pending = art.pending[id].as_mut()?;
            let parts = block_on(poll_once(&mut pending.task))?;
            Some((pending.revision, pending.publish, parts))
        });
        if let Some((built_revision, publish, parts)) = ready {
            if art.pending[id].take().is_some() { active -= 1; }
            let mut shared = Vec::new();
            let parts = if let Some((key, reusable, epoch)) = publish {
                let PristineTemplateCache {
                    model_parts,
                    intact_pbr,
                    ..
                } = &mut *cache;
                let slot = model_parts.entry(key).or_default();
                slot.validate(&meshes);
                if let Some(template) = scene
                    .sim
                    .units
                    .get(id)
                    .and_then(|live| live.authored_template())
                {
                    slot.configure_crawler_tools(key, template);
                }
                let Some(rest) = slot.publish_with_pbr_cache(
                    parts,
                    reusable,
                    epoch,
                    &mut meshes,
                    Some((intact_pbr, tint_of_bucket(key.tint as u8))),
                ) else {
                    // Cache slot was cleared/invalidated while this build was
                    // in flight; discard the stale result so the unit keeps its
                    // current meshes and re-queues cleanly on the next slot.
                    continue;
                };
                shared.extend(
                    slot.parts
                        .iter()
                        .filter(|p| slot.part_in_mask(reusable, p.segment, p.turret))
                        .cloned(),
                );
                rest
            } else {
                parts
            };
            // A reset invalidates all jobs above. Damage may have advanced
            // while this job ran: show this completed revision, then build
            // the latest one; never restart an in-flight job every tick.
            if replaced.is_empty() {
                replaced.resize(count, false);
            }
            replaced[id] = true;
            let base = Vec3::from(unit.anchor.map(|v| v as f32));
            let heat = model_atlas::heat_bucket(art.cuts[id], tick);
            for part in shared {
                if detached(id, part.segment) { continue; }
                let mut transform = part.local;
                transform.translation += base;
                commands.spawn((
                    Mesh3d(part.handle),
                    MeshMaterial3d(material(art,part.finish,unit.revision.dead,heat,false)),
                    transform,
                    Witness(id, part.local, part.segment, part.turret),
                ));
            }
            let allied = battle_mode.then(|| scene.sim.allied(id));
            let team_tint = body_tint(allied, id);
            for mut b in parts {
                if detached(id, b.segment) { continue; }
                // Sections need damaged shell vertices too. Retain them only
                // in the laboratory, not across the whole battle roster.
                // Check per-part `b.intact` + `built_revision.dead` (not unit-wide
                // `built_revision.damage == 0`) so undamaged turrets/cannons/hulls/segments
                // on partially-damaged units STILL reuse shared `IntactPbrMeshCache` handles
                // while damaged/dead parts never poison `intact_pbr`.
                let handle = if b.intact && !built_revision.dead {
                    if let Some(key) = IntactPbrMeshKey::for_surface(
                        b.finish,
                        b.segment,
                        b.turret,
                        built_revision.dead,
                        team_tint,
                    ) {
                        cache.intact_pbr.get_or_insert(key, b.mesh, &mut meshes)
                    } else {
                        if matches!(b.finish, Surface::Finish(_))
                            || lab.as_ref().is_some_and(|l| l.active())
                        {
                            b.mesh.asset_usage |= RenderAssetUsages::MAIN_WORLD;
                        }
                        meshes.add(b.mesh)
                    }
                } else {
                    if matches!(b.finish, Surface::Finish(_))
                        || lab.as_ref().is_some_and(|l| l.active())
                    {
                        b.mesh.asset_usage |= RenderAssetUsages::MAIN_WORLD;
                    }
                    meshes.add(b.mesh)
                };
                let mut transform = b.local;
                transform.translation += base;
                let organic = polygonal && anatomy.active(id);
                let mut child = commands.spawn((
                    Mesh3d(handle),
                    MeshMaterial3d(material(art, b.finish, unit.revision.dead, heat, organic)),
                    transform,
                    Witness(id, b.local, b.segment, b.turret),
                ));
                if organic && !unit.revision.dead && holdfast::transmitted(b.finish) {
                    child.insert(bevy::light::TransmittedShadowReceiver);
                }
            }
            art.seen[id] = Some(built_revision);
        }
    }
    if !replaced.is_empty() && !old.is_empty() {
        for (entity, w, _) in &old {
            if replaced.get(w.0).copied().unwrap_or(false) {
                commands.entity(entity).despawn();
            }
        }
    }
    // Whole replacements already retire their previous draws. Otherwise
    // remove just the detached entities, even if every worker is busy.
    for (id, entity) in shed {
        if !replaced.get(id).copied().unwrap_or(false) {
            commands.entity(entity).despawn();
        }
    }
    let first = art.next_mesh;
    let max_active = max_concurrent_mesh_jobs();
    for offset in 0..count {
        if active >= max_active {
            break;
        }
        let id = (first + offset) % count;
        let revision = art.geometry.units[id].revision;
        if art.seen[id] == Some(revision) || art.pending[id].is_some() {
            continue;
        }
        let Some(snapshot) = art.geometry.mesh(&scene.sim, scene.generation, id) else {
            continue;
        };
        art.next_mesh = (id + 1) % count;
        let kind = snapshot.revision.kind.index();
        let raster = scene.sim.layout.as_ref()
            .and_then(|layout| layout.unit_body(id))
            .filter(|body| body.voxels.is_some())
            .map(|body| body.micro.clone());
        let authored = scene.sim.units.get(id).and_then(|u| u.authored_template()).cloned();
        let pristine = art.pristine.clone();
        let skins = art.skins.clone();
        let mut publish = None;
        let model = unit_names::picture(&scene.sim, id).zip(authored.as_ref()).map(|(pack,template)| {
            let key = ModelKey::new(pack, polygonal, batched, tint_bucket(snapshot.allied, id));
            let (shared, groups) = cache.model_parts.entry(key).or_default()
                .prepare(&meshes, key, &snapshot, template);
            publish = groups;
            ModelDraw { pack, polygonal, shared, atlas:batched }
        });
        let growth = if model.is_none() && revision.kind == RangeUnitKind::Base {
            anatomy.register(&scene.sim, id).filter(|_| polygonal)
        } else {
            None
        };
        art.pending[id] = Some(Pending {
            revision,
            publish,
            task: AsyncComputeTaskPool::get().spawn(async move {
                if let Some(authored) = authored {
                    if let Some(growth) = growth {
                        return growth.build(&snapshot, &authored);
                    }
                    build_body(
                        &snapshot,
                        &authored,
                        &SkinBindings::structural(&authored),
                        raster.as_deref(),
                        StockView::Imported,
                        model,
                    )
                } else {
                    let view = if polygonal { StockView::Equipped } else { StockView::Cells };
                    build_body(&snapshot, &pristine[kind], &skins[kind], None, view, None)
                }
            }),
        });
        active += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sim_core::blast::RangeUnit;

    #[cfg(test)]
    fn single(kind: RangeUnitKind) -> BlastRange {
        let mut sim = BlastRange::new(scaled_config(true, false, 1000));
        sim.units = vec![RangeUnit::of_kind(kind, [300, 16, 300])];
        sim
    }
    #[cfg(test)]
    fn snapshot(sim: &BlastRange, id: usize) -> Snapshot {
        let mut view = View::default();
        view.update(
            sim,
            1,
            Cursor {
                generation: 1,
                counts: &[],
            },
            Sampling {
                stride: std::num::NonZeroUsize::new(97).unwrap(),
                per_unit: 32,
            },
        );
        view.mesh(sim, 1, id).unwrap()
    }
    #[cfg(test)]
    fn stock_body(kind: RangeUnitKind) -> voxel::unit::UnitBody {
        match kind {
            RangeUnitKind::Tank => voxel::unit::tank(),
            RangeUnitKind::Strider => voxel::unit::strider(),
            RangeUnitKind::Spider => voxel::unit::spider(),
            RangeUnitKind::Crawler => voxel::unit::crawler(),
            RangeUnitKind::Artillery => voxel::unit::artillery(),
            RangeUnitKind::TurretT1 => voxel::unit::turret_t1(),
            RangeUnitKind::TurretT2 => voxel::unit::turret_t2(),
            RangeUnitKind::Base => voxel::unit::command_base(),
            RangeUnitKind::ArtilleryT2 => voxel::unit::artillery_t2(),
            RangeUnitKind::ArtilleryTurretT2 => voxel::unit::artillery_turret_t2(),
            RangeUnitKind::ArtilleryTurretT3 => voxel::unit::artillery_turret_t3(),
            RangeUnitKind::NuclearSilo => voxel::unit::nuclear_silo(),
            RangeUnitKind::RailLoco => voxel::unit::rail_loco(),
            other => unreachable!("unsupported stock unit kind: {other:?}"),
        }
    }
    #[cfg(test)]
    fn stock_snapshot(kind: RangeUnitKind) -> (Snapshot, voxel::unit::UnitBody, SkinBindings) {
        let sim = BlastRange::new(scaled_config(true, false, 1000));
        let pristine = stock_body(kind);
        let skins = SkinBindings::new(&pristine);
        let snap = Snapshot {
            generation: 1,
            tick: sim.tick,
            id: 0,
            revision: Revision {
                removed: 0,
                damage: 0,
                kind,
                dead: false,
                resistance: sim.config.unit_ablation_resistance,
                role_resistance_milli: sim.config.unit_role_resistance_milli,
            },
            body: pristine.clone(),
            dents: Default::default(),
            segment_dents: Default::default(),
            seg_gone: vec![false; pristine.segments.len()],
            allied: None,
            config: sim.config,
        };
        (snap, pristine, skins)
    }
    #[test]
    fn rail_shell_replaces_the_body_in_both_caches_and_leaves_f3_physical() {
        let kind = RangeUnitKind::RailLoco;
        let (mut snap, pristine, skins) = stock_snapshot(kind);
        let by_kind = build_pristine(kind, 0, &pristine, &skins, true);
        let build = |s: &Snapshot, v| build_body(s, &pristine, &skins, None, v, None);
        let by_body = build(&snap, StockView::Equipped);
        assert_eq!(by_kind.len(), by_body.len());
        for parts in [&by_kind, &by_body] {
            assert!(parts.iter().all(|p| p.finish == Surface::Shell(rolling::ATLAS)));
            assert_eq!(parts.iter().filter(|p| p.segment == Some(rolling::WHEEL)).count(), 4);
            assert_eq!(parts.iter().filter(|p| p.segment == Some(rolling::FAN)).count(), 2);
            for p in parts {
                assert!(p.mesh.attribute(Mesh::ATTRIBUTE_TANGENT).is_some());
                assert!(p.mesh.attribute(Mesh::ATTRIBUTE_UV_0).is_some());
            }
        }
        assert!(build(&snap, StockView::Cells).iter()
            .all(|p| matches!(p.finish, Surface::Finish(_))));
        assert!(snap.body.remove(25, 4, 28));
        // Even checkpoint damage without a fresh removal journal must clip.
        let hit = build(&snap, StockView::Equipped);
        assert!(hit.iter().any(|p| p.finish == Surface::Cut));
        assert!(hit.iter().all(|p| !matches!(p.finish, Surface::Finish(_))));
        let wheels = hit.iter().filter(|p| p.segment == Some(rolling::WHEEL)).count();
        assert!(wheels > 0 && wheels < 4);
        snap.revision.dead = true;
        let wreck = build(&snap, StockView::Equipped);
        assert!(wreck.iter().all(|p| p.segment.is_none()));
        assert!(wreck.iter().any(|p| p.finish == Surface::Cut));
    }

    #[test]
    fn crawler_cutter_is_a_separate_damage_aware_picture() {
        let (mut snap, pristine, skins) = stock_snapshot(RangeUnitKind::Crawler);
        let clean = build(&snap, &pristine, &skins);
        assert!(clean.iter().any(|part| part.segment == Some(255)));
        assert!(clean.iter().any(|part| part.segment.is_none()));
        assert!(snap.body.remove(170, 30, 40));
        snap.revision.damage += 1;
        let damaged = build(&snap, &pristine, &skins);
        assert!(damaged.iter().any(|part| part.segment == Some(255)));
        let before: Vec<_> = clean.iter().filter(|part| part.segment == Some(255)).map(|p| p.mesh.attribute(Mesh::ATTRIBUTE_POSITION)).collect();
        let after: Vec<_> = damaged.iter().filter(|part| part.segment == Some(255)).map(|p| p.mesh.attribute(Mesh::ATTRIBUTE_POSITION)).collect();
        assert_ne!(before, after);
    }
    #[test]
    fn destruction_chars_every_root_and_segment_without_erasing_geometry() {
        for kind in [
            RangeUnitKind::Tank,
            RangeUnitKind::Strider,
            RangeUnitKind::Spider,
            RangeUnitKind::Crawler,
            RangeUnitKind::Artillery,
            RangeUnitKind::TurretT1,
            RangeUnitKind::TurretT2,
            RangeUnitKind::Base,
            RangeUnitKind::ArtilleryT2,
            RangeUnitKind::ArtilleryTurretT2,
            RangeUnitKind::ArtilleryTurretT3,
            RangeUnitKind::NuclearSilo,
        ] {
            let (clean, pristine, skins) = stock_snapshot(kind);
            let mut dead = clean.clone();
            dead.revision.dead = true; // No dent revision: alive state itself invalidates the finish.
            let clean = build(&clean, &pristine, &skins);
            let dead = build(&dead, &pristine, &skins);
            assert_eq!(clean.len(), dead.len());
            assert!(dead.iter().any(|p| p.segment.is_none()));
            if !pristine.segments.is_empty() {
                assert!(dead.iter().any(|p| p.segment.is_some()));
            }
            for (a, b) in clean.iter().zip(&dead) {
                assert_eq!(
                    a.mesh.attribute(Mesh::ATTRIBUTE_POSITION),
                    b.mesh.attribute(Mesh::ATTRIBUTE_POSITION)
                );
                assert_eq!(
                    a.mesh.attribute(Mesh::ATTRIBUTE_UV_0),
                    b.mesh.attribute(Mesh::ATTRIBUTE_UV_0)
                );
                let bevy::mesh::VertexAttributeValues::Float32x4(colours) =
                    b.mesh.attribute(Mesh::ATTRIBUTE_COLOR).unwrap()
                else {
                    panic!("colours");
                };
                assert!(colours
                    .iter()
                    .all(|c| c[0] <= 0.14 && c[1] <= c[0] && c[2] <= c[1] && c[3] == 1.0));
                assert_ne!(
                    a.mesh.attribute(Mesh::ATTRIBUTE_COLOR),
                    b.mesh.attribute(Mesh::ATTRIBUTE_COLOR)
                );
            }
        }
    }
    #[test]
    fn dead_moving_parts_retain_local_holes_and_dents_without_repainting_neighbours() {
        for kind in [RangeUnitKind::Tank, RangeUnitKind::Strider] {
            let (mut snap, pristine, skins) = stock_snapshot(kind);
            let pristine = &pristine;
            let seg = pristine.legs.first().map_or(0, |leg| leg.thigh as usize);
            let part = &mut snap.body.segments[seg].body;
            let cell = [2, 0, 0];
            assert!(part.remove(3, 0, 0));
            let cost = sim_core::blast::unit_work(part, cell.map(usize::from), &snap.config);
            snap.revision.damage += 1;
            snap.revision.dead = true;
            let hole = build(&snap, pristine, &skins);
            snap.segment_dents.insert((seg as u8, cell), cost / 2);
            snap.revision.damage += 1;
            let dead = build(&snap, pristine, &skins);
            snap.revision.dead = false;
            let live = build(&snap, pristine, &skins);
            assert_eq!(dead.len(), live.len());
            assert_eq!(dead.len(), hole.len());
            let mut changed = (false, false);
            for ((before, after), alive) in hole.iter().zip(&dead).zip(&live) {
                let position = Mesh::ATTRIBUTE_POSITION;
                let color = Mesh::ATTRIBUTE_COLOR;
                assert_eq!(after.mesh.attribute(position), alive.mesh.attribute(position));
                let moved = before.mesh.attribute(position) != after.mesh.attribute(position);
                let marked = before.mesh.attribute(color) != after.mesh.attribute(color);
                if after.segment == Some(seg) {
                    changed.0 |= moved;
                    changed.1 |= marked;
                } else {
                    assert!(!moved && !marked, "{kind:?} changed a different part");
                }
            }
            assert_eq!(changed, (true, true), "{kind:?}");
            snap.seg_gone[seg] = true;
            assert!(build(&snap, pristine, &skins).iter().all(|p| p.segment != Some(seg)));
        }
    }

    #[test]
    fn stock_segment_plates_never_read_an_unrelated_root_dent_at_the_same_index() {
        let (mut snap, pristine, _) = stock_snapshot(RangeUnitKind::Tank);
        let pristine = &pristine;
        // Suppress explicit backing links so the same coordinate in a
        // different frame is deliberately unrelated to this plate.
        let skins = SkinBindings::structural(pristine);
        snap.revision.damage += 1;
        let draw = |snapshot: &Snapshot| {
            build_body(snapshot, pristine, &skins, None, StockView::Equipped, None)
                .into_iter().filter(|part| matches!(part.segment, Some(0..=254)))
                .collect::<Vec<_>>()
        };
        let intact = draw(&snap);
        assert!(!intact.is_empty());
        for part in &pristine.segments {
            let v = &part.body.vol;
            for x in 0..v.nx.min(pristine.vol.nx) {
                for y in 0..v.ny.min(pristine.vol.ny) {
                    for z in 0..v.nz.min(pristine.vol.nz) {
                        if v.get(x.into(),y.into(),z.into()) {
                            snap.dents.insert([x,y,z], 9000);
                        }
                    }
                }
            }
        }
        let marked = draw(&snap);
        assert_eq!(intact.len(), marked.len());
        for (a,b) in intact.iter().zip(&marked) {
            for attr in [Mesh::ATTRIBUTE_POSITION, Mesh::ATTRIBUTE_COLOR] {
                assert!(a.mesh.attribute(attr) == b.mesh.attribute(attr),
                    "unrelated body damage moved or repainted group {:?}", a.segment);
            }
        }
    }

    #[test]
    fn raster_segment_uses_its_own_dents_and_lost_neighbours() {
        use voxel::unit::{Attach, Part, UnitBody};
        let mut pristine = UnitBody::new(8, 8, 8, 1);
        let mut panel = UnitBody::new(3, 2, 2, 1);
        for x in 0..2 {
            pristine.set(x, 0, 0, Part::Armour);
            panel.set(x, 0, 0, Part::Armour);
        }
        panel.set_cut(0, 0, 0, 1);
        pristine.push_segment(Attach::flat((4, 4, 4), (0, 0, 0)), panel);
        let skins = SkinBindings::structural(&pristine);
        let mut snap = snapshot(&single(RangeUnitKind::Tank), 0);
        snap.body = pristine.clone();
        snap.seg_gone = vec![false];
        snap.revision.damage = 1;
        let colours = |s: &Snapshot| {
            build_body(s, &pristine, &skins, Some(""), StockView::Imported, None)
                .into_iter()
                .filter(|b| b.segment == Some(0))
                .flat_map(|b| {
                    let Some(bevy::mesh::VertexAttributeValues::Float32x4(v)) =
                        b.mesh.attribute(Mesh::ATTRIBUTE_COLOR) else { panic!("missing colours") };
                    v.clone()
                })
                .collect::<Vec<_>>()
        };
        let clean = colours(&snap);
        assert!(!clean.is_empty());
        snap.dents.insert([0, 0, 0], 100);
        assert!(snap.body.remove(1, 0, 0));
        assert_eq!(colours(&snap), clean);
        snap.segment_dents.insert((0, [0, 0, 0]), 100);
        assert_ne!(colours(&snap), clean);
    }

    #[test]
    fn damaged_tank_plate_changes_its_own_visible_mesh() {
        let (clean, pristine, skins) = stock_snapshot(RangeUnitKind::Tank);
        let mut marked = clean.clone();
        let cell = [0, 0, 0];
        assert!(marked.body.segments[0].body.vol.get(0, 0, 0));
        let cost =
            sim_core::blast::unit_work(&marked.body.segments[0].body, [0, 0, 0], &marked.config);
        marked.segment_dents.insert((0, cell), cost / 2);
        marked.revision.damage = 1;
        let clean = build(&clean, &pristine, &skins);
        let marked = build(&marked, &pristine, &skins);
        let colors = |meshes: &Vec<Built>| {
            meshes
                .iter()
                .filter(|mesh| mesh.segment == Some(0))
                .map(|mesh| mesh.mesh.attribute(Mesh::ATTRIBUTE_COLOR).unwrap().clone())
                .collect::<Vec<_>>()
        };
        assert_ne!(colors(&clean), colors(&marked));
    }
    #[test]
    fn isolated_surviving_voxel_of_a_damaged_tank_keeps_wide_flat_faces() {
        let (mut damaged, pristine, skins) = stock_snapshot(RangeUnitKind::Tank);
        let (nx, ny, nz) = (
            usize::from(pristine.vol.nx),
            usize::from(pristine.turret_y),
            usize::from(pristine.vol.nz),
        );
        let cell = (0..nx)
            .flat_map(|x| (0..ny).flat_map(move |y| (0..nz).map(move |z| [x, y, z])))
            .find(|p| pristine.vol.get(p[0], p[1], p[2]))
            .expect("occupied hull cell");
        damaged.body.vol.cols.fill(0);
        damaged.body.vol.set(cell[0], cell[1], cell[2], true);
        damaged.revision.damage = 1;
        let built = build(&damaged, &pristine, &skins);
        let piece = built
            .iter()
            .find(|b| b.segment.is_none() && !b.turret)
            .expect("isolated hull voxel");
        let bevy::mesh::VertexAttributeValues::Float32x3(positions) =
            piece.mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap()
        else {
            panic!("positions")
        };
        let bevy::mesh::VertexAttributeValues::Float32x3(normals) =
            piece.mesh.attribute(Mesh::ATTRIBUTE_NORMAL).unwrap()
        else {
            panic!("normals")
        };
        let face: Vec<_> = positions
            .iter()
            .zip(normals)
            .filter(|(_, n)| n[0] > 0.99)
            .map(|(p, _)| p)
            .collect();
        let extent = |a: usize| {
            face.iter().map(|p| p[a]).fold(f32::NEG_INFINITY, f32::max)
                - face.iter().map(|p| p[a]).fold(f32::INFINITY, f32::min)
        };
        assert!(
            face.len() >= 3 && extent(1) > 0.7 && extent(2) > 0.7,
            "damage bevel collapsed a cube into a diamond"
        );
    }
    #[cfg(test)]
    #[test]
    fn engine_owned_mesh_matches_direct_inputs_for_every_unit_kind() {
        for kind in [
            RangeUnitKind::Tank,
            RangeUnitKind::Strider,
            RangeUnitKind::Spider,
            RangeUnitKind::Artillery,
            RangeUnitKind::TurretT1,
            RangeUnitKind::TurretT2,
            RangeUnitKind::Base,
            RangeUnitKind::ArtilleryT2,
            RangeUnitKind::ArtilleryTurretT2,
            RangeUnitKind::ArtilleryTurretT3,
            RangeUnitKind::NuclearSilo,
        ] {
            let mut sim = single(kind);
            let pristine = sim.units[0].body.clone();
            let skins = SkinBindings::new(&pristine);
            let unit = &mut sim.units[0];
            unit.body.vol.cols[0] = 0;
            unit.dents.insert([1, 1, 1], 100);
            unit.revision = 1;
            let expected = Snapshot {
                generation: 1,
                tick: sim.tick,
                id: 0,
                revision: Revision {
                    removed: unit.removed.len(),
                    damage: unit.revision,
                    kind: unit.kind,
                    dead: !unit.status.alive,
                    resistance: sim.config.unit_ablation_resistance,
                    role_resistance_milli: sim.config.unit_role_resistance_milli,
                },
                body: unit.body.clone(),
                dents: unit.dents.clone(),
                segment_dents: unit.segment_dents().clone(),
                seg_gone: unit.seg_gone.clone(),
                allied: None,
                config: sim.config,
            };
            let actual = snapshot(&sim, 0);
            let expected = build(&expected, &pristine, &skins);
            let actual = build(&actual, &pristine, &skins);
            assert_eq!(actual.len(), expected.len());
            for (actual, expected) in actual.iter().zip(&expected) {
                assert_eq!(actual.finish, expected.finish);
                assert_eq!(actual.local, expected.local);
                assert_eq!(actual.segment, expected.segment);
                assert_eq!(actual.turret, expected.turret);
                assert_eq!(actual.mesh.indices(), expected.mesh.indices());
                for attribute in [
                    Mesh::ATTRIBUTE_POSITION,
                    Mesh::ATTRIBUTE_NORMAL,
                    Mesh::ATTRIBUTE_COLOR,
                    Mesh::ATTRIBUTE_UV_0,
                    Mesh::ATTRIBUTE_TANGENT,
                ] {
                    assert_eq!(
                        actual.mesh.attribute(attribute),
                        expected.mesh.attribute(attribute)
                    );
                }
            }
        }
    }
    #[test]
    fn empty_hull_retires_immediately_but_live_segment_and_last_cell_survive() {
        let mut tank = stock_body(RangeUnitKind::Tank);
        assert!(!shell_erased(&tank, &[]));
        tank.vol.cols.fill(0);
        let gone = vec![true; tank.segments.len()];
        assert!(shell_erased(&tank, &gone));
        tank.vol.cols[0] = 1;
        assert!(!shell_erased(&tank, &gone));
        let mut walker = stock_body(RangeUnitKind::Strider);
        walker.vol.cols.fill(0);
        let mut detached = vec![true; walker.segments.len()];
        assert!(!detached.is_empty());
        assert!(shell_erased(&walker, &detached));
        detached[0] = false;
        assert!(!shell_erased(&walker, &detached));
        assert!(!shell_erased(&walker, &[]));
    }

    #[cfg(test)]
    #[test]
    fn work_cost_change_refreshes_visible_dents_without_new_damage() {
        let mut sim = single(RangeUnitKind::Tank);
        let pristine = sim.units[0].body.clone();
        let skins = SkinBindings::new(&pristine);
        let mut cell = None;
        'found: for z in 0..pristine.vol.nz as usize {
            for y in 0..pristine.vol.ny as usize {
                for x in 0..pristine.vol.nx as usize {
                    if pristine.vol.get(x, y, z) {
                        cell = Some([x, y, z]);
                        break 'found;
                    }
                }
            }
        }
        let cell = cell.unwrap();
        let cost = sim_core::blast::unit_work(&pristine, cell, &sim.config);
        sim.units[0].dents.insert(cell.map(|v| v as u8), cost / 2);
        sim.units[0].revision = 1;
        let before = snapshot(&sim, 0);
        let mut config = sim.config;
        config.unit_role_resistance_milli = config.unit_role_resistance_milli.map(|v| v * 2);
        sim.reconfigure(config);
        let after = snapshot(&sim, 0);
        assert_eq!(before.revision.damage, after.revision.damage);
        assert_ne!(before.revision, after.revision);
        let colors = |unit: &Snapshot| {
            build(unit, &pristine, &skins)
                .iter()
                .map(|part| part.mesh.attribute(Mesh::ATTRIBUTE_COLOR).unwrap().clone())
                .collect::<Vec<_>>()
        };
        assert_ne!(colors(&before), colors(&after));
    }
    #[test]
    fn worker_owns_a_snapshot_while_the_authoritative_body_keeps_changing() {
        let layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        let mut sim =
            range_sim(scaled_config(true, false, 1000), Some(&layout), false, None).unwrap();
        let pristine = Arc::new(sim.units[0].body.clone());
        let skins = Arc::new(SkinBindings::new(&pristine));
        for _ in 0..250 {
            sim.step();
        }
        assert!(!sim.units[0].removed.is_empty());
        let captured = snapshot(&sim, 0);
        let reference = build(&captured, &pristine, &skins);
        assert!(!reference.is_empty());
        let unit = &mut sim.units[0];
        unit.body.vol.cols.fill(0);
        unit.seg_gone.fill(true);
        unit.dents.clear();
        let pool = bevy::tasks::TaskPoolBuilder::new().num_threads(1).build();
        let work = pool.spawn(async move { build(&captured, &pristine, &skins) });
        let result = block_on(work);
        assert_eq!(result.len(), reference.len());
        for (actual, expected) in result.iter().zip(&reference) {
            assert_eq!(actual.finish, expected.finish);
            assert_eq!(actual.local, expected.local);
            assert_eq!(actual.segment, expected.segment);
            for attribute in [
                Mesh::ATTRIBUTE_POSITION,
                Mesh::ATTRIBUTE_NORMAL,
                Mesh::ATTRIBUTE_COLOR,
                Mesh::ATTRIBUTE_UV_0,
                Mesh::ATTRIBUTE_TANGENT,
            ] {
                assert_eq!(
                    actual.mesh.attribute(attribute),
                    expected.mesh.attribute(attribute)
                );
            }
        }
    }

    fn witness_test_scene(sim: BlastRange) -> Scene {
        Scene {
            sim,
            generation: 1,
            energy: false,
            anni: false,
            paused: true,
            frame: 0,
            finish: 330,
            out: None,
            all_frames: false,
            wait: 0,
            captured: 0,
            acc: 0.0,
            present_alpha: None,
            repeat: false,
            view: 1,
            camera_sweep: false,
            patrol: 1,
            previous_shell: None,
            fps: 60.0,
            step_us: 0,
            flame: 0,
            realtime: true,
            live_elapsed: 0.0,
            last_capture: 0,
            layout_file: None,
            power: 1000,
            uncovered: false,
            unit_override: None,
            skip_delta: true,
            notice: String::new(),
        }
    }

    fn witness_test_app(sim: BlastRange) -> App {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>();
        let materials: [Handle<StandardMaterial>; look::FINISHES] = std::array::from_fn(|_| {
            app.world_mut()
                .resource_mut::<Assets<StandardMaterial>>()
                .add(StandardMaterial::default())
        });
        let burned_materials: [Handle<StandardMaterial>; look::FINISHES] =
            std::array::from_fn(|_| {
                app.world_mut()
                    .resource_mut::<Assets<StandardMaterial>>()
                    .add(StandardMaterial::default())
            });
        let cube = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Cuboid::new(1.0, 1.0, 1.0));
        let rock = app
            .world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial::default());
        let ember = app
            .world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial::default());
        let coil = app
            .world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial::default());
        let tank = voxel::unit::tank();
        let strider = voxel::unit::strider();
        let dummy = voxel::unit::UnitBody::new_scaled(1, 1, 1, 1, 100);
        let pristine: [voxel::unit::UnitBody; RangeUnitKind::COUNT] =
            std::array::from_fn(|idx| match idx {
                i if i == RangeUnitKind::Tank.index() => tank.clone(),
                i if i == RangeUnitKind::Strider.index() => strider.clone(),
                _ => dummy.clone(),
            });
        let skins: [SkinBindings; RangeUnitKind::COUNT] = std::array::from_fn(|idx| match idx {
            i if i == RangeUnitKind::Tank.index() => SkinBindings::new(&tank),
            i if i == RangeUnitKind::Strider.index() => SkinBindings::new(&strider),
            _ => SkinBindings::structural(&dummy),
        });
        let generation = 1;
        app.insert_resource(witness_test_scene(sim))
            .insert_resource(Art {
                cube,
                rock,
                ember,
                coil,
            })
            .insert_resource(WitnessArt {
                materials,
                burned_materials,
                pristine: Arc::new(pristine),
                skins: Arc::new(skins),
                seen: Vec::new(),
                pending: Vec::new(),
                emitted: Vec::new(),
                cuts: Vec::new(),
                geometry: default(),
                next_mesh: 0,
                generation,
            })
            .add_systems(Update, update);
        app
    }

    fn unit_mesh_ids(world: &mut World, unit_id: usize) -> Vec<(Option<usize>, bool, AssetId<Mesh>)> {
        let mut query = world.query::<(&Witness, &Mesh3d)>();
        let mut parts: Vec<_> = query
            .iter(world)
            .filter(|(w, _)| w.0 == unit_id)
            .map(|(w, m)| (w.2, w.3, m.0.id()))
            .collect();
        parts.sort_by_key(|(seg, turret, id)| (*seg, *turret, *id));
        parts
    }

    #[test]
    fn saturated_workers_neither_hold_nor_resurrect_a_detached_segment() {
        let n = max_concurrent_mesh_jobs();
        let mut sim = single(RangeUnitKind::Strider);
        for _ in 1..n {
            sim.units.push(RangeUnit::of_kind(RangeUnitKind::Strider, [300, 16, 300]));
        }
        let before = snapshot(&sim, 0).revision;
        assert!(sim.units[0].seg_gone.len() > 1);
        let mut app = witness_test_app(sim);
        let pool = AsyncComputeTaskPool::get();
        {
            let mut art = app.world_mut().resource_mut::<WitnessArt>();
            art.pending = (0..n).map(|_| Some(Pending {
                revision: before,
                publish: None,
                task: pool.spawn(std::future::pending()),
            })).collect();
        }
        let cube = app.world().resource::<Art>().cube.clone();
        let material = app.world().resource::<WitnessArt>().materials[0].clone();
        let burned = app.world().resource::<WitnessArt>().burned_materials[0].clone();
        for segment in [None, Some(0), Some(1)] {
            app.world_mut().spawn((
                Mesh3d(cube.clone()),
                MeshMaterial3d(material.clone()),
                Witness(0, Transform::IDENTITY, segment, false),
            ));
        }
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            let u = &mut scene.sim.units[0];
            u.status.alive = false;
            u.seg_gone[0] = true;
            u.revision += 1;
        }
        let check = |app: &mut App| {
            let ids = unit_mesh_ids(app.world_mut(), 0);
            assert_eq!(ids.iter().map(|t| t.0).collect::<Vec<_>>(), [None, Some(1)]);
            let world = app.world_mut();
            let mut draws = world.query::<(&Witness, &MeshMaterial3d<StandardMaterial>)>();
            assert!(draws.iter(world).filter(|(w, _)| w.0 == 0).all(|(_, m)| m.0 == burned));
        };
        // All workers still busy. The foot leaves its parent immediately.
        app.update();
        check(&mut app);
        assert!(app.world().resource::<WitnessArt>().pending.iter().all(Option::is_some));

        // The outstanding pre-impact mesh arrives after handoff. Its hull
        // is usable, but its detached component must not be spawned again.
        let task = pool.spawn(async move {
            [None, Some(0), Some(1)].into_iter().map(|segment| Built {
                mesh: Mesh::from(Cuboid::new(1.0, 1.0, 1.0)),
                finish: Surface::Finish(0),
                local: Transform::IDENTITY,
                segment,
                turret: false,
                intact: false,
            }).collect::<Vec<_>>()
        });
        app.world_mut().resource_mut::<WitnessArt>().pending[0].as_mut().unwrap().task = task;
        for _ in 0..2000 {
            app.update();
            check(&mut app);
            if app.world().resource::<WitnessArt>().seen[0] == Some(before) { break; }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        {
            let art = app.world().resource::<WitnessArt>();
            assert_eq!(art.seen[0], Some(before));
            assert_ne!(before, art.geometry.units[0].revision);
            assert_eq!(art.pending[0].as_ref().unwrap().revision, art.geometry.units[0].revision);
        }
        wait_unit_revision(&mut app, 0);
        let settled = unit_mesh_ids(app.world_mut(), 0);
        assert!(!settled.is_empty() && settled.iter().all(|t| t.0 != Some(0)));
    }

    #[test]
    fn cold_pristine_miss_does_not_cancel_its_pending_model_every_frame() {
        let sim = single(RangeUnitKind::Meridian);
        let revision = snapshot(&sim, 0).revision;
        let mut app = witness_test_app(sim);
        // Keep the worker outstanding while this cold miss is first in line
        // for the main thread. The worker must not be discarded and rebuilt.
        app.world_mut().resource_mut::<WitnessArt>().pending.push(Some(Pending {
            revision,
            publish: None,
            task: AsyncComputeTaskPool::get().spawn(std::future::pending()),
        }));
        for _ in 0..3 {
            app.update();
            let art = app.world().resource::<WitnessArt>();
            assert!(art.pending[0].is_some() && art.seen[0].is_none());
        }
        // Switching mode invalidates the outstanding work and installs the
        // requested geometry immediately without waiting for the old view.
        app.insert_resource(PolygonModels(true));
        app.update();
        assert!(!unit_mesh_ids(app.world_mut(), 0).is_empty());
        assert!(app.world().resource::<WitnessArt>().pending[0].is_none());
    }

    #[test]
    fn immediate_builds_allow_one_cold_model_or_a_bounded_view_switch() {
        let mut budget = ImmediateBuilds::new(false);
        assert!(budget.admit(5871));
        assert!(!budget.admit(5871));
        let mut budget = ImmediateBuilds::new(true);
        assert!(budget.admit(5871) && budget.admit(10432) && budget.admit(6896));
        // A mixed convoy has another copy of the first pack in a different tint.
        assert!(budget.admit(10432));
        let mut budget = ImmediateBuilds::new(true);
        for _ in 0..15 { assert!(budget.admit(1)); }
        assert!(!budget.admit(1));
        let mut budget = ImmediateBuilds::new(true);
        assert!(budget.admit(50022));
        assert!(!budget.admit(50022));
        let mut budget = ImmediateBuilds::new(true);
        assert!(budget.admit(70000));
        assert!(!budget.admit(1));
    }

    #[test]
    fn model_wheel_only_rebuilds_hit_group_and_repair_rejoins_fleet() {
        let map = RangeLayout::from_ron(include_str!(
            "../../../../../data/asset-studio/meridian/fleet.ron"
        )).unwrap();
        let sim = BlastRange::with_layout(scaled_config(true,false,1000),map).unwrap();
        let mut app = witness_test_app(sim);
        let clean = app.world_mut().resource_mut::<Assets<StandardMaterial>>().add(StandardMaterial::default());
        let burned = app.world_mut().resource_mut::<Assets<StandardMaterial>>().add(StandardMaterial::default());
        app.insert_resource(model_atlas::Atlas { clean, burned });
        app.insert_resource(model_grid::Grid(true))
            .add_systems(Update, model_grid::sync.after(update));
        let mut counts = Vec::new();
        for enabled in [false,true] {
            app.insert_resource(PolygonModels(enabled));
            app.update();
            let template = unit_mesh_ids(app.world_mut(),0);
            assert!(!template.is_empty());
            for id in 1..8 {
                assert_eq!(unit_mesh_ids(app.world_mut(),id),template);
            }
            let assets = app.world().resource::<Assets<Mesh>>();
            let triangles: usize = template.iter().map(|(_,_,id)|
                assets.get(*id).unwrap().indices().unwrap().len()/3).sum();
            let vertices: usize = template.iter().map(|(_,_,id)|
                assets.get(*id).unwrap().count_vertices()).sum();
            println!("MODEL enabled={enabled} instances=8 handles={} vertices={vertices} triangles={triangles}",template.len());
            if enabled { assert_eq!(template.len(),5); }
            counts.push(triangles);
            let world = app.world_mut();
            let mut query = world.query_filtered::<&Mesh3d, With<model_grid::Outline>>();
            let wires = query.iter(world).map(|p| p.0.id()).collect::<Vec<_>>();
            assert_eq!(wires.len(), 8 * 5);
            assert_eq!(wires.into_iter().collect::<std::collections::BTreeSet<_>>().len(), 5);
        }
        assert_eq!(counts[1],17_464);
        let template = unit_mesh_ids(app.world_mut(),0);
        let settle = |app: &mut App| {
            for _ in 0..200 {
                app.update();
                let art = app.world().resource::<WitnessArt>();
                if art.seen[0] == Some(art.geometry.units[0].revision) && art.pending[0].is_none() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            panic!("wheel meshing did not settle");
        };
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            let u = &mut scene.sim.units[0];
            assert!(u.body.segments[1].body.remove(7,12,1));
            u.seg_removed.push((1,[7,12,1]));
            u.revision+=1;
        }
        settle(&mut app);
        let changed = unit_mesh_ids(app.world_mut(),0);
        let unchanged = |&(seg,_,_): &&(Option<usize>,bool,AssetId<Mesh>)| *seg != Some(1);
        assert!(template.iter().filter(unchanged).eq(changed.iter().filter(unchanged)));
        let replaced: Vec<_> = changed.iter().filter(|v| v.0==Some(1)).collect();
        assert!(!replaced.is_empty() && replaced.iter().all(|p| !template.contains(p)));
        assert_eq!(unit_mesh_ids(app.world_mut(),1),template);
        // F3 updates the damaged wheel and all clean siblings in the same
        // frame. Sharing must neither fill the hole nor leak it to unit 1.
        let mut before = changed;
        for enabled in [false, true] {
            app.insert_resource(PolygonModels(enabled));
            app.update();
            let art = app.world().resource::<WitnessArt>();
            assert!(art.pending.iter().all(Option::is_none));
            assert_eq!(art.seen[0], Some(art.geometry.units[0].revision));
            let switched = unit_mesh_ids(app.world_mut(), 0);
            let clean = unit_mesh_ids(app.world_mut(), 1);
            assert!(!switched.is_empty() && switched.iter().all(|v| !before.contains(v)));
            assert!(switched.iter().filter(unchanged).eq(clean.iter().filter(unchanged)));
            assert!(switched.iter().any(|v| v.0 == Some(1) && !clean.contains(v)));
            before = switched;
        }
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            let u = &mut scene.sim.units[0];
            u.body = u.authored_template().unwrap().as_ref().clone();
            u.seg_removed.clear();
            u.revision+=1;
        }
        settle(&mut app);
        assert_eq!(unit_mesh_ids(app.world_mut(),0),template);
    }

    #[test]
    fn model_rebuilding_one_wheel_matches_a_full_damaged_mesh() {
        let map = RangeLayout::from_ron(include_str!(
            "../../../../../data/asset-studio/meridian/scene.ron"
        )).unwrap();
        let sim = BlastRange::with_layout(scaled_config(true, false, 1000), map).unwrap();
        let pristine = sim.units[0].authored_template().unwrap();
        let pack = polygon::bound(pristine).unwrap();
        let bindings = SkinBindings::structural(pristine);
        let clean = snapshot(&sim, 0);
        let mut damaged = snapshot(&sim, 0);
        let cell = [7, 12, 1];
        assert!(damaged.body.segments[1].body.remove(7, 12, 1));
        damaged.segment_dents.insert((1, [7, 12, 2]), 90);
        damaged.revision.damage += 1;
        let shared = reusable_groups(&damaged, pristine);
        let expected = GroupMask::single(None)
            | GroupMask::single(Some(0))
            | GroupMask::single(Some(2))
            | GroupMask::single(Some(3));
        assert_eq!(shared, expected, "changed wheel at {cell:?}");
        for (polygonal, atlas) in [(false, false), (true, false), (true, true)] {
            let make = |snap, shared| {
                let plan = ModelDraw { pack, polygonal, shared, atlas };
                build_body(snap, pristine, &bindings, Some(""), StockView::Imported, Some(plan))
            };
            let reference = make(&damaged, GroupMask::EMPTY);
            let partial = make(&damaged, shared);
            let wheel: Vec<_> = reference.iter().filter(|p| p.segment == Some(1)).collect();
            assert!(!wheel.is_empty());
            assert_eq!(partial.len(), wheel.len());
            for (p, q) in partial.iter().zip(wheel) {
                assert_eq!((p.segment, p.finish, p.local), (q.segment, q.finish, q.local));
                assert!(p.mesh.indices().unwrap().iter().eq(q.mesh.indices().unwrap().iter()));
                for attr in [Mesh::ATTRIBUTE_POSITION, Mesh::ATTRIBUTE_COLOR, Mesh::ATTRIBUTE_NORMAL,
                    Mesh::ATTRIBUTE_TANGENT, Mesh::ATTRIBUTE_UV_0] {
                    assert_eq!(p.mesh.attribute(attr), q.mesh.attribute(attr));
                }
            }
            // Optional CPU measurement without scheduling, frame limiter or GPU.
            if std::env::var_os("RTS_VOX_MODEL_BENCH").is_some() {
                for (case, input, mask) in [
                    ("clean", &clean, GroupMask::EMPTY),
                    ("full", &damaged, GroupMask::EMPTY),
                    ("wheel", &damaged, shared),
                ] {
                    let mut times = Vec::new();
                    let mut vertices = 0;
                    for j in 0..110 {
                        let start = std::time::Instant::now();
                        let parts = std::hint::black_box(make(input, mask));
                        let us = start.elapsed().as_micros();
                        vertices = parts.iter().map(|p| p.mesh.count_vertices()).sum::<usize>();
                        if j >= 10 { times.push(us); }
                    }
                    times.sort_unstable();
                    println!("MESH bench={case} polygon={polygonal} atlas={atlas} verts={vertices} median_us={} p95_us={}", times[49], times[94]);
                }
            }
        }
    }

    #[test]
    fn group_mask_tracks_all_articulated_groups_and_rejects_out_of_range() {
        assert!(GroupMask::EMPTY.is_empty());
        assert!(!GroupMask::EMPTY.contains(None));
        assert!(!GroupMask::EMPTY.contains(Some(0)));

        let mut selected = GroupMask::EMPTY;
        let samples = [
            None,
            Some(0),
            Some(14),
            Some(15),
            Some(23),
            Some(29),
            Some(62),
            Some(63),
            Some(64),
            Some(127),
            Some(191),
            Some(253),
            Some(254),
        ];
        for &group in &samples {
            assert!(!selected.contains(group));
            let single = GroupMask::single(group);
            assert!(!single.is_empty());
            assert!(single.contains(group));
            selected |= single;
            assert!(selected.contains(group));
        }
        assert!(!selected.contains(Some(1)));
        assert!(!selected.contains(Some(24)));
        assert!(!selected.contains(Some(65)));
        assert!(!selected.contains(Some(252)));

        let high = GroupMask::single(Some(23)) | GroupMask::single(Some(254));
        assert_eq!(selected & high, high);
        assert!((selected & GroupMask::single(Some(24))).is_empty());

        for count in [24, 30, 254] {
            let all = GroupMask::all_groups(count);
            assert!(all.contains(None));
            for i in 0..count {
                assert!(all.contains(Some(i)));
            }
            assert!(!all.contains(Some(count)));
        }

        let full = GroupMask::all_groups(GroupMask::MAX_SEGMENTS);
        for invalid in [Some(255), Some(256), Some(1024), Some(usize::MAX)] {
            assert!(GroupMask::single(invalid).is_empty());
            assert!(!full.contains(invalid));
            let mut copy = selected;
            copy.insert(invalid);
            assert_eq!(copy, selected);
        }
    }

    #[test]
    fn high_segment_model_parts_cache_reuses_intact_and_isolates_damaged_legs() {
        let map = RangeLayout::from_ron(include_str!(
            "../../../../../data/asset-studio/meridian/scene.ron"
        )).unwrap();
        let sim = BlastRange::with_layout(scaled_config(true, false, 1000), map).unwrap();
        let base = sim.units[0].authored_template().unwrap();
        let clean_base = snapshot(&sim, 0);
        let sample_mesh = build(&clean_base, base, &SkinBindings::structural(base))
            .into_iter()
            .next()
            .unwrap()
            .mesh;

        let mut pristine = base.as_ref().clone();
        let limb = pristine.segments[1].clone();
        pristine.segments.resize(30, limb);

        let mut damaged = snapshot(&sim, 0);
        damaged.body = pristine.clone();
        let mut gone = vec![false; pristine.segments.len()];
        gone[29] = true;
        damaged.seg_gone = gone.into();
        assert!(damaged.body.segments[23].body.remove(7, 12, 1));
        damaged.segment_dents.insert((28, [7, 12, 2]), 90);
        damaged.revision.damage += 1;

        let key = ModelKey { pack: 7, view: 2, tint: 0 };
        let mut meshes = Assets::<Mesh>::default();
        let mut slot = ModelParts::default();
        let (shared, publish) = slot.prepare(&meshes, key, &damaged, &pristine);
        assert_eq!(shared, GroupMask::EMPTY);
        let (pub_key, reusable, epoch) = publish.unwrap();
        assert_eq!(pub_key, key);
        assert_eq!(epoch, slot.epoch);
        assert!(reusable.contains(None));
        for i in 0..pristine.segments.len() {
            assert_eq!(reusable.contains(Some(i)), !matches!(i, 23 | 28 | 29));
        }

        let make_built = |segment| Built {
            mesh: sample_mesh.clone(),
            finish: Surface::Finish(0),
            local: Transform::IDENTITY,
            segment,
            turret: false,
            intact: true,
        };
        let present: Vec<Option<usize>> = std::iter::once(None)
            .chain((0..29).map(Some))
            .collect();

        let built: Vec<_> = present
            .iter()
            .copied()
            .filter(|&seg| !shared.contains(seg))
            .map(&make_built)
            .collect();
        assert_eq!(built.len(), 30);
        let unique = slot.publish(built, reusable, epoch, &mut meshes).unwrap();
        assert_eq!(
            unique.iter().map(|p| p.segment).collect::<Vec<_>>(),
            vec![Some(23), Some(28)],
        );
        assert_eq!(slot.ready, reusable);
        assert_eq!(slot.parts.len(), 28);

        let before_handles: Vec<_> = slot
            .parts
            .iter()
            .map(|p| (p.segment, p.handle.id()))
            .collect();
        let (shared2, publish2) = slot.prepare(&meshes, key, &damaged, &pristine);
        assert_eq!(shared2, reusable);
        assert_eq!(publish2, Some((key, reusable, epoch)));
        let built2: Vec<_> = present
            .iter()
            .copied()
            .filter(|&seg| !shared2.contains(seg))
            .map(&make_built)
            .collect();
        assert_eq!(
            built2.iter().map(|p| p.segment).collect::<Vec<_>>(),
            vec![Some(23), Some(28)],
        );
        let unique2 = slot.publish(built2, reusable, epoch, &mut meshes).unwrap();
        assert_eq!(
            unique2.iter().map(|p| p.segment).collect::<Vec<_>>(),
            vec![Some(23), Some(28)],
        );
        let after_handles: Vec<_> = slot
            .parts
            .iter()
            .map(|p| (p.segment, p.handle.id()))
            .collect();
        assert_eq!(after_handles, before_handles);

        let all = GroupMask::all_groups(pristine.segments.len());
        assert_ne!(slot.ready, all);
        let built3: Vec<_> = std::iter::once(None)
            .chain((0..pristine.segments.len()).map(Some))
            .filter(|&seg| !slot.ready.contains(seg))
            .map(&make_built)
            .collect();
        assert_eq!(
            built3.iter().map(|p| p.segment).collect::<Vec<_>>(),
            vec![Some(23), Some(28), Some(29)],
        );
        let extra = slot.publish(built3, all, epoch, &mut meshes).unwrap();
        assert!(extra.is_empty());
        assert_eq!(slot.ready, all);
        assert_eq!(slot.parts.len(), 31);
        let retained: Vec<_> = slot.parts[..28]
            .iter()
            .map(|p| (p.segment, p.handle.id()))
            .collect();
        assert_eq!(retained, before_handles);

        damaged.revision.dead = true;
        assert_eq!(reusable_groups(&damaged, &pristine), GroupMask::EMPTY);
        assert_eq!(
            slot.prepare(&meshes, key, &damaged, &pristine),
            (GroupMask::EMPTY, None),
        );

        let out = slot
            .publish(
                vec![make_built(Some(255)), make_built(Some(usize::MAX))],
                GroupMask::all_groups(GroupMask::MAX_SEGMENTS),
                epoch,
                &mut meshes,
            )
            .unwrap();
        assert_eq!(
            out.iter().map(|p| p.segment).collect::<Vec<_>>(),
            vec![Some(255), Some(usize::MAX)],
        );
    }

    #[test]
    fn damaged_first_load_shares_only_the_intact_parts_in_both_views() {
        assert!(GroupMask::single(Some(11)).contains(Some(11)));
        assert!(GroupMask::single(Some(15)).contains(Some(15)));
        assert!(GroupMask::single(Some(254)).contains(Some(254)));
        assert!(GroupMask::single(Some(255)).is_empty());
        assert!(GroupMask::single(Some(usize::MAX)).is_empty());
        let map = RangeLayout::from_ron(include_str!(
            "../../../../../data/asset-studio/meridian/fleet.ron"
        )).unwrap();
        let mut sim = BlastRange::with_layout(scaled_config(true, false, 1000), map).unwrap();
        for u in &mut sim.units {
            assert!(u.body.segments[1].body.remove(7, 12, 1));
            u.seg_removed.push((1, [7, 12, 1]));
            u.revision += 1;
        }
        let mut app = witness_test_app(sim);
        let clean = app.world_mut().resource_mut::<Assets<StandardMaterial>>().add(StandardMaterial::default());
        let burned = app.world_mut().resource_mut::<Assets<StandardMaterial>>().add(StandardMaterial::default());
        app.insert_resource(model_atlas::Atlas { clean, burned });
        for enabled in [false, true, false] {
            app.insert_resource(PolygonModels(enabled));
            let mut settled = false;
            for _ in 0..500 {
                app.update();
                let art = app.world().resource::<WitnessArt>();
                if art.geometry.units.len() == 8 && (0..8).all(|i| {
                    art.pending[i].is_none() && art.seen[i] == Some(art.geometry.units[i].revision)
                }) {
                    settled = true;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            assert!(settled, "damaged fleet did not settle");
            let first = unit_mesh_ids(app.world_mut(), 0);
            assert!(first.iter().any(|p| p.0.is_none()));
            assert!(first.iter().any(|p| p.0 == Some(1)));
            assert!(first.iter().all(|p| !p.1), "rigid root must not track aim");
            if enabled { assert_eq!(first.len(), 5); }
            for id in 1..8 {
                let other = unit_mesh_ids(app.world_mut(), id);
                assert_eq!(first.len(), other.len());
                for part in &other {
                    assert_eq!(first.contains(part), part.0 != Some(1));
                }
            }
        }
    }

    #[test]
    fn geometry_button_round_trips_real_template_without_replaying_damage() {
        let scene = RangeLayout::from_ron(include_str!(
            "../../../../../data/asset-studio/meridian/scene.ron"
        )).unwrap();
        let sim = BlastRange::with_layout(scaled_config(true, false, 1000), scene).unwrap();
        assert!(polygon::bound(sim.units[0].authored_template().unwrap()).is_some());
        let mut app = witness_test_app(sim);
        let capture = |app: &mut App, enabled| {
            app.insert_resource(PolygonModels(enabled));
            app.update();
            let world = app.world_mut();
            let mut query = world.query::<(&Witness, &Mesh3d)>();
            let assets = world.resource::<Assets<Mesh>>();
            let mut positions = Vec::new();
            for (_, handle) in query.iter(world) {
                let mesh = assets.get(handle.0.id()).unwrap();
                let Some(bevy::mesh::VertexAttributeValues::Float32x3(points)) =
                    mesh.attribute(Mesh::ATTRIBUTE_POSITION) else { panic!("missing positions") };
                positions.extend(points.iter().map(|p| p.map(f32::to_bits)));
            }
            positions.sort_unstable();
            assert!(world.resource::<WitnessArt>().pending.iter().all(Option::is_none));
            assert_eq!(world.query::<&Ejecta>().iter(world).count(), 0);
            positions
        };
        let original = capture(&mut app, false);
        assert!(!original.is_empty());
        let polygonal = capture(&mut app, true);
        assert!(!polygonal.is_empty());
        assert_ne!(original, polygonal);
        assert_eq!(original, capture(&mut app, false));
    }

    #[test]
    fn pristine_template_helper_matches_direct_build_across_all_tint_buckets() {
        let mut meshes = Assets::<Mesh>::default();
        let mut cache = PristineTemplateCache::default();
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        let pristine = voxel::unit::tank();
        let skins = SkinBindings::new(&pristine);
        for (allied, id, expected_bucket) in [
            (Some(true), 0, 0u8),
            (Some(false), 1, 1u8),
            (None, 0, 2u8),
            (None, 1, 3u8),
        ] {
            assert_eq!(tint_bucket(allied, id), expected_bucket);
            assert_eq!(body_tint(allied, id), tint_of_bucket(expected_bucket));
            let mut sim = BlastRange::new(scaled_config(true, false, 1000));
            layout.battle = allied.is_some();
            layout.units = vec![
                modding::range::RangeUnitDef {
                    weapon: None,
                    kind: RangeUnitKind::Tank,
                    at: [200, 16, 200],
                    allied: allied.unwrap_or(false),
                },
                modding::range::RangeUnitDef {
                    weapon: None,
                    kind: RangeUnitKind::Tank,
                    at: [260, 16, 200],
                    allied: allied.unwrap_or(false),
                },
            ];
            sim.layout = Some(layout.clone());
            sim.units = vec![
                RangeUnit::original_kind(RangeUnitKind::Tank, [200, 16, 200]),
                RangeUnit::original_kind(RangeUnitKind::Tank, [260, 16, 200]),
            ];
            let snap = snapshot(&sim, id);
            let direct = build(&snap, &pristine, &skins);
            let first_ids: Vec<_> = pristine_template_parts(
                &mut cache,
                RangeUnitKind::Tank,
                expected_bucket,
                &pristine,
                &skins,
                &mut meshes,
            )
            .iter()
            .map(|p| (p.handle.id(), p.finish, p.local, p.segment, p.turret))
            .collect();
            let second_ids: Vec<_> = pristine_template_parts(
                &mut cache,
                RangeUnitKind::Tank,
                expected_bucket,
                &pristine,
                &skins,
                &mut meshes,
            )
            .iter()
            .map(|p| (p.handle.id(), p.finish, p.local, p.segment, p.turret))
            .collect();
            assert_eq!(first_ids, second_ids, "template built more than once");
            assert_eq!(first_ids.len(), direct.len());
            for ((mesh_id, finish, local, seg, turret), expected) in
                first_ids.iter().zip(&direct)
            {
                assert_eq!((*finish, *local, *seg, *turret), (expected.finish, expected.local, expected.segment, expected.turret));
                let cached_mesh = meshes.get(*mesh_id).expect("cached mesh present");
                assert!(cached_mesh.asset_usage.contains(RenderAssetUsages::MAIN_WORLD));
                assert_eq!(cached_mesh.indices(), expected.mesh.indices());
                for attr in [
                    Mesh::ATTRIBUTE_POSITION,
                    Mesh::ATTRIBUTE_NORMAL,
                    Mesh::ATTRIBUTE_COLOR,
                    Mesh::ATTRIBUTE_UV_0,
                    Mesh::ATTRIBUTE_TANGENT,
                ] {
                    assert_eq!(cached_mesh.attribute(attr), expected.mesh.attribute(attr));
                }
            }
        }
    }

    fn allied_tank_strider_sim(
        mut make_unit: impl FnMut(RangeUnitKind, [i32; 3]) -> RangeUnit,
    ) -> BlastRange {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        layout.battle = true;
        let mut defs = Vec::with_capacity(128);
        let mut units = Vec::with_capacity(128);
        for i in 0..64 {
            let at = [120 + (i % 8) as i32 * 40, 16, 120 + (i / 8) as i32 * 40];
            defs.push(modding::range::RangeUnitDef {
                weapon: None,
                kind: RangeUnitKind::Tank,
                at,
                allied: true,
            });
            units.push(make_unit(RangeUnitKind::Tank, at));
        }
        for i in 0..64 {
            let at = [520 + (i % 8) as i32 * 40, 16, 120 + (i / 8) as i32 * 40];
            defs.push(modding::range::RangeUnitDef {
                weapon: None,
                kind: RangeUnitKind::Strider,
                at,
                allied: true,
            });
            units.push(make_unit(RangeUnitKind::Strider, at));
        }
        layout.units = defs;
        let mut sim = BlastRange::new(scaled_config(true, false, 1000));
        sim.layout = Some(layout);
        sim.units = units;
        sim
    }

    fn damage_hull_cell(app: &mut App, unit_id: usize) {
        let mut scene = app.world_mut().resource_mut::<Scene>();
        let u = &mut scene.sim.units[unit_id];
        let (nx, ny, ty, nz) = (
            usize::from(u.body.vol.nx),
            usize::from(u.body.vol.ny),
            usize::from(u.body.turret_y),
            usize::from(u.body.vol.nz),
        );
        let cell = (0..nx)
            .flat_map(|x| (0..ty).flat_map(move |y| (0..nz).map(move |z| [x, y, z])))
            .find(|p| u.body.vol.get(p[0], p[1], p[2]))
            .or_else(|| {
                (0..nx)
                    .flat_map(|x| (0..ny).flat_map(move |y| (0..nz).map(move |z| [x, y, z])))
                    .find(|p| u.body.vol.get(p[0], p[1], p[2]))
            })
            .expect("hull cell");
        assert!(u.body.remove(cell[0], cell[1], cell[2]));
        u.removed.push(cell.map(|v| v as u8));
        u.revision += 1;
    }

    fn wait_unit_revision(app: &mut App, unit_id: usize) {
        let mut settled = false;
        for _ in 0..2000 {
            app.update();
            let done = {
                let art = app.world().resource::<WitnessArt>();
                let rev = art.geometry.units[unit_id].revision;
                art.seen[unit_id] == Some(rev) && art.pending[unit_id].is_none()
            };
            if done {
                settled = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(settled, "unit {unit_id} did not settle to latest revision");
    }

    #[cfg(feature = "foundry")]
    fn unit_material_ids(world: &mut World, unit_id: usize) -> Vec<AssetId<StandardMaterial>> {
        let mut query = world.query::<(&Witness, &MeshMaterial3d<StandardMaterial>)>();
        query
            .iter(world)
            .filter(|(w, _)| w.0 == unit_id)
            .map(|(_, m)| m.0.id())
            .collect()
    }

    #[test]
    fn sixty_four_allied_tanks_and_striders_share_template_handles_in_one_pass_and_cow_split_on_damage() {
        let sim = allied_tank_strider_sim(RangeUnit::original_kind);

        let mut app = witness_test_app(sim);
        // One single update pass must spawn all 128 intact classic units without touching AsyncComputeTaskPool.
        app.update();
        {
            let art = app.world().resource::<WitnessArt>();
            assert_eq!(art.seen.len(), 128);
            assert!(art.seen.iter().all(Option::is_some));
            assert!(art.pending.iter().all(Option::is_none));
        }
        let tank_template = unit_mesh_ids(app.world_mut(), 0);
        let strider_template = unit_mesh_ids(app.world_mut(), 64);
        assert!(!tank_template.is_empty());
        assert!(!strider_template.is_empty());
        for id in 1..64 {
            assert_eq!(
                unit_mesh_ids(app.world_mut(), id),
                tank_template,
                "tank {id} did not share allied pristine template handles"
            );
        }
        for id in 65..128 {
            assert_eq!(
                unit_mesh_ids(app.world_mut(), id),
                strider_template,
                "strider {id} did not share allied pristine template handles"
            );
        }
        for &(_, _, mesh_id) in tank_template.iter().chain(&strider_template) {
            let mesh = app
                .world()
                .resource::<Assets<Mesh>>()
                .get(mesh_id)
                .expect("shared template mesh must stay live");
            assert!(mesh.asset_usage.contains(RenderAssetUsages::MAIN_WORLD));
        }

        // Damage Tank #0: COW split builds a distinct Mesh for Tank #0 while Tanks 1..64 keep shared handles.
        damage_hull_cell(&mut app, 0);
        wait_unit_revision(&mut app, 0);
        let damaged_tank_0 = unit_mesh_ids(app.world_mut(), 0);
        assert_eq!(damaged_tank_0.len(), tank_template.len());
        assert!(
            damaged_tank_0
                .iter()
                .zip(&tank_template)
                .all(|(a, b)| a.2 != b.2),
            "damaged tank must split onto distinct Mesh AssetIds"
        );
        for id in 1..64 {
            assert_eq!(unit_mesh_ids(app.world_mut(), id), tank_template);
        }
        for &(_, _, mesh_id) in &tank_template {
            assert!(app.world().resource::<Assets<Mesh>>().contains(mesh_id));
        }

        // Kill Tank #1 (without prior dents): COW split onto charred meshes while Tanks 2..64 keep shared handles.
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.sim.units[1].status.alive = false;
        }
        wait_unit_revision(&mut app, 1);
        let dead_tank_1 = unit_mesh_ids(app.world_mut(), 1);
        assert!(dead_tank_1.iter().zip(&tank_template).all(|(a, b)| a.2 != b.2));
        for id in 2..64 {
            assert_eq!(unit_mesh_ids(app.world_mut(), id), tank_template);
        }

        // Scene generation reset reuses the exact cached handles in 1 pass without leaking duplicates.
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.generation += 1;
            scene.sim.units[0] = RangeUnit::original_kind(RangeUnitKind::Tank, scene.sim.units[0].at);
            scene.sim.units[1] = RangeUnit::original_kind(RangeUnitKind::Tank, scene.sim.units[1].at);
        }
        app.update();
        for id in 0..64 {
            assert_eq!(unit_mesh_ids(app.world_mut(), id), tank_template);
        }
        for id in 64..128 {
            assert_eq!(unit_mesh_ids(app.world_mut(), id), strider_template);
        }
    }

    #[cfg(feature = "foundry")]
    #[test]
    fn foundry_sixty_four_allied_tanks_and_striders_share_handles_across_bounded_cold_builds_and_isolate_damage() {
        let sim = allied_tank_strider_sim(RangeUnit::of_kind);
        assert!(sim.units[0].authored_template().is_some());
        assert!(sim.units[64].authored_template().is_some());
        assert!(unit_names::picture(&sim, 0).is_some());
        assert!(unit_names::picture(&sim, 64).is_some());

        let mut app = witness_test_app(sim);
        let (clean_mats, burned_mats): (Vec<_>, Vec<_>) = {
            let art = app.world().resource::<WitnessArt>();
            (
                art.materials.iter().map(Handle::id).collect(),
                art.burned_materials.iter().map(Handle::id).collect(),
            )
        };

        // Tick 1: at most one cold Foundry template builds immediately; all 64 Tanks share it while Striders defer.
        app.update();
        {
            let art = app.world().resource::<WitnessArt>();
            assert_eq!(art.seen.len(), 128);
            assert!(art.seen[..64].iter().all(Option::is_some));
            assert!(art.pending[..64].iter().all(Option::is_none));
            assert!(
                art.seen[64..].iter().all(Option::is_none),
                "second cold Foundry template must respect the 1-per-tick cold build budget"
            );
            assert!(art.pending[64..].iter().filter(|p| p.is_some()).count() <= max_concurrent_mesh_jobs());
        }
        let tank_template = unit_mesh_ids(app.world_mut(), 0);
        assert!(!tank_template.is_empty());
        for id in 1..64 {
            assert_eq!(
                unit_mesh_ids(app.world_mut(), id),
                tank_template,
                "foundry tank {id} did not share allied template handles in tick 1"
            );
        }

        // Tick 2: Strider template publishes once and immediately populates all non-pending Striders.
        app.update();
        {
            let art = app.world().resource::<WitnessArt>();
            let first_unqueued = 64 + max_concurrent_mesh_jobs();
            assert!(
                art.seen[first_unqueued..].iter().all(Option::is_some)
                    && art.pending[first_unqueued..].iter().all(Option::is_none),
                "cached Foundry strider template must populate non-pending striders in tick 2"
            );
        }
        // Let any cold-miss worker queued at the end of tick 1 finish and bind to the shared handles.
        let mut settled = false;
        for _ in 0..2000 {
            let done = {
                let art = app.world().resource::<WitnessArt>();
                art.seen.iter().all(Option::is_some) && art.pending.iter().all(Option::is_none)
            };
            if done {
                settled = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
            app.update();
        }
        assert!(settled, "bounded Foundry cold-miss pass did not settle");

        let strider_template = unit_mesh_ids(app.world_mut(), 64);
        assert!(!strider_template.is_empty());
        assert_ne!(tank_template, strider_template);
        for id in 0..64 {
            assert_eq!(
                unit_mesh_ids(app.world_mut(), id),
                tank_template,
                "foundry tank {id} did not keep shared template handles"
            );
        }
        for id in 64..128 {
            assert_eq!(
                unit_mesh_ids(app.world_mut(), id),
                strider_template,
                "foundry strider {id} did not share allied template handles"
            );
        }
        for &(_, _, mesh_id) in tank_template.iter().chain(&strider_template) {
            let mesh = app
                .world()
                .resource::<Assets<Mesh>>()
                .get(mesh_id)
                .expect("shared Foundry template mesh must stay live");
            assert!(mesh.asset_usage.contains(RenderAssetUsages::MAIN_WORLD));
        }

        // Damage Tank #0 lower hull (`y < turret_y`): damaged lower hull (`seg == None && !turret`)
        // splits onto distinct Mesh AssetIds, while Tank #0's untouched turret & cannon (`turret`)
        // AND Tanks 1..64 keep shared template handles.
        damage_hull_cell(&mut app, 0);
        wait_unit_revision(&mut app, 0);
        let damaged_tank_0 = unit_mesh_ids(app.world_mut(), 0);
        let template_hull_ids: Vec<_> = tank_template
            .iter()
            .filter(|(seg, turret, _)| seg.is_none() && !*turret)
            .map(|(_, _, id)| *id)
            .collect();
        let damaged_hull_ids: Vec<_> = damaged_tank_0
            .iter()
            .filter(|(seg, turret, _)| seg.is_none() && !*turret)
            .map(|(_, _, id)| *id)
            .collect();
        assert!(!template_hull_ids.is_empty());
        assert!(!damaged_hull_ids.is_empty());
        assert!(
            damaged_hull_ids
                .iter()
                .all(|id| !template_hull_ids.contains(id)),
            "damaged Foundry tank hull must split onto distinct Mesh AssetIds"
        );
        let template_turret_parts: Vec<_> = tank_template
            .iter()
            .filter(|(_, turret, _)| *turret)
            .copied()
            .collect();
        let damaged_turret_parts: Vec<_> = damaged_tank_0
            .iter()
            .filter(|(_, turret, _)| *turret)
            .copied()
            .collect();
        assert_eq!(
            damaged_turret_parts, template_turret_parts,
            "untouched Foundry tank turret & cannon must keep shared IntactPbrMeshCache / ModelParts handles"
        );
        for id in 1..64 {
            assert_eq!(unit_mesh_ids(app.world_mut(), id), tank_template);
        }
        for &(_, _, mesh_id) in &tank_template {
            assert!(app.world().resource::<Assets<Mesh>>().contains(mesh_id));
        }

        // Kill Tank #1: Tank #1 switches to burned materials while Tanks 2..64 keep clean shared handles.
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.sim.units[1].status.alive = false;
        }
        wait_unit_revision(&mut app, 1);
        let dead_mats = unit_material_ids(app.world_mut(), 1);
        assert!(!dead_mats.is_empty());
        assert!(
            dead_mats.iter().all(|id| burned_mats.contains(id)),
            "dead Foundry tank must use burned materials"
        );
        for id in 2..64 {
            assert_eq!(unit_mesh_ids(app.world_mut(), id), tank_template);
            let mats = unit_material_ids(app.world_mut(), id);
            assert!(!mats.is_empty() && mats.iter().all(|m| clean_mats.contains(m)));
        }

        // Warm scene generation reset reuses exact cached Foundry handles in 1 pass with zero cold builds.
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.generation += 1;
            scene.sim.units[0] = RangeUnit::of_kind(RangeUnitKind::Tank, scene.sim.units[0].at);
            scene.sim.units[1] = RangeUnit::of_kind(RangeUnitKind::Tank, scene.sim.units[1].at);
        }
        app.update();
        {
            let art = app.world().resource::<WitnessArt>();
            assert!(art.seen.iter().all(Option::is_some));
            assert!(art.pending.iter().all(Option::is_none));
        }
        for id in 0..64 {
            assert_eq!(unit_mesh_ids(app.world_mut(), id), tank_template);
            let mats = unit_material_ids(app.world_mut(), id);
            assert!(!mats.is_empty() && mats.iter().all(|m| clean_mats.contains(m)));
        }
        for id in 64..128 {
            assert_eq!(unit_mesh_ids(app.world_mut(), id), strider_template);
        }
    }

    #[test]
    #[ignore = "manual R&D micro-benchmark"]
    fn bench_cow_shared_template_spawn_512_mixed_units() {
        use std::collections::BTreeSet;
        use std::time::Instant;

        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        layout.battle = true;
        let mut defs = Vec::with_capacity(512);
        let mut units = Vec::with_capacity(512);
        for i in 0..512usize {
            let (kind, allied) = match i / 128 {
                0 => (RangeUnitKind::Tank, true),
                1 => (RangeUnitKind::Tank, false),
                2 => (RangeUnitKind::Strider, true),
                _ => (RangeUnitKind::Strider, false),
            };
            let at = [64 + (i % 32) as i32 * 28, 16, 64 + (i / 32) as i32 * 28];
            defs.push(modding::range::RangeUnitDef {
                weapon: None,
                kind,
                at,
                allied,
            });
            units.push(RangeUnit::of_kind(kind, at));
        }
        layout.units = defs;
        let mut sim = BlastRange::new(scaled_config(true, false, 1000));
        sim.layout = Some(layout);
        sim.units = units;

        let mut app = witness_test_app(sim);
        let t0 = Instant::now();
        app.update();
        let spawn_ms = t0.elapsed().as_secs_f64() * 1e3;

        let total_meshes_in_assets = app.world().resource::<Assets<Mesh>>().len();
        let mut witness_entities = 0usize;
        let mut unique_witness_ids = BTreeSet::new();
        {
            let w = app.world_mut();
            let mut q = w.query::<(&Witness, &Mesh3d)>();
            for (_, m) in q.iter(w) {
                witness_entities += 1;
                unique_witness_ids.insert(m.0.id());
            }
        }
        assert_eq!(app.world().resource::<WitnessArt>().seen.len(), 512);
        assert!(app.world().resource::<WitnessArt>().pending.iter().all(Option::is_none));
        println!(
            "BENCH witness COW 512 mixed units (256 Tank + 256 Strider, 2 teams): spawn_1pass_ms={spawn_ms:.3} witness_part_entities={witness_entities} unique_template_mesh_ids={} total_mesh_assets={total_meshes_in_assets} mesh_dedup_ratio={:.2}x",
            unique_witness_ids.len(),
            witness_entities as f64 / unique_witness_ids.len() as f64
        );
    }

    #[test]
    fn dead_pbr_witness_swaps_to_burned_material_immediately_without_atlas() {
        let mut app = witness_test_app(single(RangeUnitKind::Tank));
        // Deliberately remove Atlas (if present) and install PbrMaterialBank only.
        app.world_mut().remove_resource::<model_atlas::Atlas>();
        let mut mats = Assets::<StandardMaterial>::default();
        let clean_pbr = mats.add(StandardMaterial {
            emissive: LinearRgba::rgb(5.0, 5.0, 5.0),
            ..default()
        });
        let burned_pbr = mats.add(StandardMaterial {
            emissive: LinearRgba::BLACK,
            ..default()
        });
        let mut bank = model_atlas::PbrMaterialBank::default();
        bank.insert_variants(99, clean_pbr.clone(), mats.add(StandardMaterial::default()), burned_pbr.clone());
        app.insert_resource(bank);
        app.insert_resource(mats);
        app.insert_resource(Assets::<Image>::default());

        // First update spawns the live unit; then tag its Witness entity with the clean PBR handle.
        app.update();
        let target_entity = {
            let w = app.world_mut();
            let mut q = w.query::<(Entity, &Witness, &mut MeshMaterial3d<StandardMaterial>)>();
            let (e, _, mut m) = q.iter_mut(w).next().expect("witness entity");
            m.0 = clean_pbr.clone();
            e
        };

        // Kill unit 0: on the very next update (before any async rebuild finishes),
        // witness::update must swap clean_pbr -> burned_pbr immediately!
        app.world_mut().resource_mut::<Scene>().sim.units[0].status.alive = false;
        app.update();
        let mat_after = app
            .world()
            .get::<MeshMaterial3d<StandardMaterial>>(target_entity)
            .expect("entity still alive while async rebuild runs");
        assert_eq!(
            mat_after.0, burned_pbr,
            "PBR witness must immediately drop emissive and swap to burned material on death"
        );
    }

    #[test]
    fn multiframe_vxm2_v3_segments_route_through_pbr_surfaces_cache_damage_f3_and_death() {
        use render::model::polygon::pbr_mesh::{PbrVertex, ENERGY_SHIELD_FLAG, MAGIC};
        use std::collections::BTreeSet;
        use voxel::unit::{Attach, Part, UnitBody};

        // Build a matching 3-frame UnitBody:
        // - Root: 2x2x1 with turret_y = 1 (lower hull y=0, upper turret y=1)
        // - Segment 0: 2x1x1 articulated limb (shell only)
        // - Segment 1: 2x1x1 articulated limb (shell + holographic Energy shield)
        let mut pristine = UnitBody::new_scaled(2, 2, 1, 1, 200);
        pristine.turret_y = 1;
        for y in 0..2 {
            for x in 0..2 {
                pristine.set(x, y, 0, Part::Armour);
                pristine.set_finish(x, y, 0, 1);
            }
        }
        let mut seg0 = UnitBody::new_scaled(2, 1, 1, 1, 200);
        let mut seg1 = UnitBody::new_scaled(2, 1, 1, 1, 200);
        for x in 0..2 {
            seg0.set(x, 0, 0, Part::Armour);
            seg0.set_finish(x, 0, 0, 1);
            seg1.set(x, 0, 0, Part::Armour);
            seg1.set_finish(x, 0, 0, 1);
        }
        pristine.push_segment(Attach::flat((0, 0, 0), (0, 0, 0)), seg0);
        pristine.push_segment(Attach::flat((1, 0, 0), (0, 0, 0)), seg1);

        // Minimal valid 16x16 QOI via RUN encoding (4 * 62 + 7 + 1 = 256 pixels).
        let make_qoi = |rgba: [u8; 4]| -> Vec<u8> {
            let mut out = Vec::new();
            out.extend_from_slice(b"qoif");
            out.extend_from_slice(&16u32.to_be_bytes());
            out.extend_from_slice(&16u32.to_be_bytes());
            out.push(4);
            out.push(0);
            out.push(0xFF);
            out.extend_from_slice(&rgba);
            for _ in 0..4 {
                out.push(0xC0 | 61);
            }
            out.push(0xC0 | 6);
            out.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);
            out
        };
        let mut bytes = Vec::new();
        bytes.extend_from_slice(MAGIC);
        bytes.push(1); // VXM2 v1 (QOI) multi-frame
        bytes.push(1); // flags: has_emissive
        bytes.extend_from_slice(&200u16.to_le_bytes()); // mm
        bytes.push(1); // turret_y
        bytes.push(3); // frame_count = 3 (root + 2 segments)
        bytes.extend_from_slice(&4.5f32.to_le_bytes()); // emissive_strength
        bytes.extend_from_slice(&1.0f32.to_le_bytes()); // roughness_scale
        bytes.extend_from_slice(&1.0f32.to_le_bytes()); // metallic_scale
        let title = b"MultiFrameVxm2";
        bytes.push(title.len() as u8);
        bytes.extend_from_slice(title);
        let call = b"MFV2";
        bytes.push(call.len() as u8);
        bytes.extend_from_slice(call);
        for blob in [
            make_qoi([150, 160, 175, 255]),
            make_qoi([128, 128, 255, 255]),
            make_qoi([220, 110, 180, 255]),
            make_qoi([0, 220, 255, 255]),
        ] {
            bytes.extend_from_slice(&(blob.len() as u32).to_le_bytes());
            bytes.extend_from_slice(&blob);
        }
        let push_vert = |out: &mut Vec<u8>, v: PbrVertex| {
            for f in v.pos { out.extend_from_slice(&f.to_le_bytes()); }
            for f in v.nrm { out.extend_from_slice(&f.to_le_bytes()); }
            for f in v.uv { out.extend_from_slice(&f.to_le_bytes()); }
            for f in v.tan { out.extend_from_slice(&f.to_le_bytes()); }
        };
        let push_tri = |out: &mut Vec<u8>, v: [u32; 3], owner: u16, layer: u8, flags: u8| {
            for vi in v { out.extend_from_slice(&vi.to_le_bytes()); }
            out.extend_from_slice(&owner.to_le_bytes());
            out.push(layer);
            out.push(flags);
        };
        // Frame 0 (root 2x2x1, split=1): 4 cells, 2 hull tris (layer 0) + 2 turret tris (layer 1)
        bytes.extend_from_slice(&[2u8, 2, 1]);
        bytes.extend_from_slice(&4u16.to_le_bytes());
        for y in 0u32..2 {
            for x in 0u32..2 {
                bytes.extend_from_slice(&(y * 2 + x).to_le_bytes());
                bytes.push((1u8 << 4) | 1);
            }
        }
        let root_verts = [
            PbrVertex { pos: [0.0, 0.0, 0.0], nrm: [0.0, 0.0, 1.0], uv: [0.0, 0.0], tan: [1.0, 0.0, 0.0, 1.0] },
            PbrVertex { pos: [1.0, 0.0, 0.0], nrm: [0.0, 0.0, 1.0], uv: [0.5, 0.0], tan: [1.0, 0.0, 0.0, 1.0] },
            PbrVertex { pos: [0.0, 1.0, 0.0], nrm: [0.0, 0.0, 1.0], uv: [0.0, 0.5], tan: [1.0, 0.0, 0.0, 1.0] },
            PbrVertex { pos: [2.0, 0.0, 0.0], nrm: [0.0, 0.0, 1.0], uv: [1.0, 0.0], tan: [1.0, 0.0, 0.0, 1.0] },
            PbrVertex { pos: [1.0, 1.0, 0.0], nrm: [0.0, 0.0, 1.0], uv: [0.5, 0.5], tan: [1.0, 0.0, 0.0, 1.0] },
            PbrVertex { pos: [0.0, 2.0, 0.0], nrm: [0.0, 0.0, 1.0], uv: [0.0, 1.0], tan: [1.0, 0.0, 0.0, 1.0] },
            PbrVertex { pos: [2.0, 1.0, 0.0], nrm: [0.0, 0.0, 1.0], uv: [1.0, 0.5], tan: [1.0, 0.0, 0.0, 1.0] },
            PbrVertex { pos: [1.0, 2.0, 0.0], nrm: [0.0, 0.0, 1.0], uv: [0.5, 1.0], tan: [1.0, 0.0, 0.0, 1.0] },
        ];
        bytes.extend_from_slice(&(root_verts.len() as u32).to_le_bytes());
        for v in root_verts { push_vert(&mut bytes, v); }
        bytes.extend_from_slice(&4u32.to_le_bytes());
        push_tri(&mut bytes, [0, 1, 2], 0, 0, 0);
        push_tri(&mut bytes, [1, 3, 4], 1, 0, 0);
        push_tri(&mut bytes, [2, 4, 5], 2, 1, 0);
        push_tri(&mut bytes, [4, 6, 7], 3, 1, 0);

        // Frames 1 & 2 (segments 0 & 1, 2x1x1 each): segment 1 has ENERGY_SHIELD_FLAG on owner 1.
        for seg_idx in 0..2u8 {
            bytes.extend_from_slice(&[2u8, 1, 1]);
            bytes.extend_from_slice(&2u16.to_le_bytes());
            for x in 0u32..2 {
                bytes.extend_from_slice(&x.to_le_bytes());
                bytes.push((1u8 << 4) | 1);
            }
            let seg_verts = [
                PbrVertex { pos: [0.0, 0.0, 0.0], nrm: [0.0, 0.0, 1.0], uv: [0.0, 0.0], tan: [1.0, 0.0, 0.0, 1.0] },
                PbrVertex { pos: [1.0, 0.0, 0.0], nrm: [0.0, 0.0, 1.0], uv: [0.5, 0.0], tan: [1.0, 0.0, 0.0, 1.0] },
                PbrVertex { pos: [0.0, 1.0, 0.0], nrm: [0.0, 0.0, 1.0], uv: [0.0, 1.0], tan: [1.0, 0.0, 0.0, 1.0] },
                PbrVertex { pos: [2.0, 0.0, 0.0], nrm: [0.0, 0.0, 1.0], uv: [1.0, 0.0], tan: [1.0, 0.0, 0.0, 1.0] },
                PbrVertex { pos: [1.0, 1.0, 0.0], nrm: [0.0, 0.0, 1.0], uv: [0.5, 1.0], tan: [1.0, 0.0, 0.0, 1.0] },
            ];
            bytes.extend_from_slice(&(seg_verts.len() as u32).to_le_bytes());
            for v in seg_verts { push_vert(&mut bytes, v); }
            bytes.extend_from_slice(&2u32.to_le_bytes());
            push_tri(&mut bytes, [0, 1, 2], 0, 0, 0);
            let seg_flags = if seg_idx == 1 { ENERGY_SHIELD_FLAG } else { 0 };
            push_tri(&mut bytes, [1, 3, 4], 1, 0, seg_flags);
        }

        let pack = polygon::Pack::parse(bytes.into_boxed_slice()).expect("valid 3-frame VXM2");
        assert!(pack.is_pbr());
        assert!(pack.matches(&pristine));

        let skins = SkinBindings::structural(&pristine);
        let config = scaled_config(true, false, 1000);
        let mut snap = Snapshot {
            generation: 1,
            tick: 10,
            id: 0,
            revision: Revision {
                removed: 0,
                damage: 0,
                kind: RangeUnitKind::Strider,
                dead: false,
                resistance: config.unit_ablation_resistance,
                role_resistance_milli: config.unit_role_resistance_milli,
            },
            body: pristine.clone(),
            dents: Default::default(),
            segment_dents: Default::default(),
            seg_gone: vec![false; 2],
            allied: Some(true),
            config,
        };

        // 1. Intact polygonal build routes root hull/turret + segments 0/1 to PBR Shell/Energy
        //    with zero Surface::Cut and caches 5 distinct handles in IntactPbrMeshCache.
        let intact = build_body(
            &snap,
            &pristine,
            &skins,
            Some(""),
            StockView::Imported,
            Some(ModelDraw { pack: &pack, polygonal: true, shared: GroupMask::EMPTY, atlas: true }),
        );
        assert!(intact.iter().all(|b| b.finish != Surface::Cut));
        assert!(intact.iter().any(|b| b.segment.is_none() && !b.turret && matches!(b.finish, Surface::Shell(_))));
        assert!(intact.iter().any(|b| b.segment.is_none() && b.turret && matches!(b.finish, Surface::Shell(_))));
        assert!(intact.iter().any(|b| b.segment == Some(0) && matches!(b.finish, Surface::Shell(_))));
        assert!(intact.iter().any(|b| b.segment == Some(1) && matches!(b.finish, Surface::Shell(_))));
        assert!(intact.iter().any(|b| b.segment == Some(1) && matches!(b.finish, Surface::Energy(_))));

        let mut meshes = Assets::<Mesh>::default();
        let mut pbr_cache = IntactPbrMeshCache::default();
        let mut slot = ModelParts::default();
        let epoch = slot.epoch;
        let all = GroupMask::all_groups(pristine.segments.len());
        let unique = slot
            .publish_with_pbr_cache(intact, all, epoch, &mut meshes, Some((&mut pbr_cache, body_tint(snap.allied, 0))))
            .expect("publish intact 3-frame VXM2");
        assert!(unique.is_empty());
        assert_eq!(slot.ready, all);
        let cached_ids: BTreeSet<_> = slot.parts.iter().map(|p| p.handle.id()).collect();
        assert_eq!(cached_ids.len(), 5, "hull + turret + seg0 + seg1 shell + seg1 energy must cache 5 distinct handles");

        // 2. Single-segment damage on segment 0: reusable_groups keeps root + segment 1 shared,
        //    while rebuilding ONLY segment 0 with Shell + Cut scars (no leak to segment 1).
        assert!(snap.body.segments[0].body.remove(1, 0, 0));
        snap.revision.damage += 1;
        let reusable = reusable_groups(&snap, &pristine);
        assert!(reusable.contains(None));
        assert!(!reusable.contains(Some(0)));
        assert!(reusable.contains(Some(1)));
        let partial = build_body(
            &snap,
            &pristine,
            &skins,
            Some(""),
            StockView::Imported,
            Some(ModelDraw { pack: &pack, polygonal: true, shared: reusable, atlas: true }),
        );
        assert!(partial.iter().all(|b| b.segment == Some(0)));
        assert!(partial.iter().any(|b| matches!(b.finish, Surface::Shell(_))));
        assert!(partial.iter().any(|b| b.finish == Surface::Cut));

        // 3. F3 voxel inspection (!polygonal) emits Surface::Finish only for root + both segments
        //    and never enters IntactPbrMeshCache.
        let cache_before_f3 = pbr_cache.entries.len();
        let f3 = build_body(
            &snap,
            &pristine,
            &skins,
            Some(""),
            StockView::Imported,
            Some(ModelDraw { pack: &pack, polygonal: false, shared: GroupMask::EMPTY, atlas: true }),
        );
        assert!(f3.iter().all(|b| matches!(b.finish, Surface::Finish(_))));
        assert!(f3.iter().any(|b| b.segment.is_none()));
        assert!(f3.iter().any(|b| b.segment == Some(0)));
        assert!(f3.iter().any(|b| b.segment == Some(1)));
        assert_eq!(pbr_cache.entries.len(), cache_before_f3);

        // 4. Dead multi-frame VXM2 chars Surface::Shell vertex colors on root AND every segment.
        let mut dead_snap = snap.clone();
        dead_snap.revision.dead = true;
        let dead = build_body(
            &dead_snap,
            &pristine,
            &skins,
            Some(""),
            StockView::Imported,
            Some(ModelDraw { pack: &pack, polygonal: true, shared: GroupMask::EMPTY, atlas: true }),
        );
        let dead_shells: Vec<_> = dead.iter().filter(|b| matches!(b.finish, Surface::Shell(_))).collect();
        assert!(dead_shells.iter().any(|b| b.segment.is_none()));
        assert!(dead_shells.iter().any(|b| b.segment == Some(0)));
        assert!(dead_shells.iter().any(|b| b.segment == Some(1)));
        for part in dead_shells {
            let bevy::mesh::VertexAttributeValues::Float32x4(cols) =
                part.mesh.attribute(Mesh::ATTRIBUTE_COLOR).unwrap()
            else {
                panic!("missing PBR colors");
            };
            assert!(
                cols.iter().all(|c| c[0] < 0.95 && c[2] <= c[0]),
                "dead PBR shell segment {:?} must receive charred_pbr soot",
                part.segment
            );
        }

        // 5. End-to-end witness::update: live segment-only removal (seg_removed with root removed=0)
        //    sets art.cuts[0] = Some(tick) so torn-metal breaches on legs/wheels/barrels glow molten-hot,
        //    while pre-loaded segment damage starts cold and death clears art.cuts[0] to None.
        let mut app = witness_test_app(single(RangeUnitKind::Strider));
        app.world_mut().resource_mut::<Scene>().sim.tick = 10;
        app.update();
        assert_eq!(app.world().resource::<WitnessArt>().cuts[0], None);
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.sim.tick = 25;
            let u = &mut scene.sim.units[0];
            let v = &u.body.segments[0].body.vol;
            let hit = (0..v.nx)
                .flat_map(|x| (0..v.ny).flat_map(move |y| (0..v.nz).map(move |z| [x, y, z])))
                .find(|&[x, y, z]| v.get(x as usize, y as usize, z as usize))
                .expect("occupied segment cell");
            assert!(u.body.segments[0].body.remove(hit[0] as usize, hit[1] as usize, hit[2] as usize));
            u.seg_removed.push((0, hit));
            u.revision += 1;
            assert!(u.removed.is_empty(), "root hull stays intact");
        }
        app.update();
        assert_eq!(
            app.world().resource::<WitnessArt>().cuts[0],
            Some(25),
            "live segment-only damage must trigger molten-hot cut cooling timestamp"
        );
        // Killing the unit clears art.cuts[0] immediately.
        app.world_mut().resource_mut::<Scene>().sim.units[0].status.alive = false;
        app.update();
        assert_eq!(app.world().resource::<WitnessArt>().cuts[0], None);
    }

    #[cfg(feature = "foundry")]
    #[test]
    fn skoba_multiform_packs_isolate_model_keys_pbr_cache_f3_and_death() {
        use render::model::polygon::foundry::{variant_index, VARIANT_INDEX_BASE};
        use std::collections::BTreeSet;

        let config = scaled_config(true, false, 1000);
        let mut meshes = Assets::<Mesh>::default();
        let mut pbr_cache = IntactPbrMeshCache::default();
        let mut model_keys = BTreeSet::new();
        let mut mesh_handles = BTreeSet::new();
        let mut pbr_key_ids = BTreeSet::new();
        let tint = body_tint(Some(true), 0);

        for form in 0..=2u8 {
            let tpl = sim_core::blast::foundry::skoba_template(form)
                .expect("SkobaDrone form template");
            let pack = polygon::bound(tpl).expect("SkobaDrone form pack");
            let expected_idx = variant_index(RangeUnitKind::SkobaDrone, form).unwrap();
            assert_eq!(pack.catalog_index(), expected_idx);
            if form == 1 {
                assert_eq!(expected_idx, VARIANT_INDEX_BASE);
            } else if form == 2 {
                assert_eq!(expected_idx, VARIANT_INDEX_BASE + 1);
            }

            let key = ModelKey::new(pack, true, true, tint_bucket(Some(true), 0));
            assert!(model_keys.insert(key), "Skoba form {form} collided on ModelKey");

            // IntactPbrMeshCache keys stay strictly isolated across forms 0/1/2.
            let pbr_key = IntactPbrMeshKey::for_surface(
                Surface::Shell(expected_idx),
                None,
                false,
                false,
                tint,
            )
            .expect("Skoba form PBR cache key");
            let h = pbr_cache.get_or_insert(pbr_key, mesh(&mut MeshBuf::default()), &mut meshes);
            assert!(pbr_key_ids.insert(h.id()), "Skoba form {form} collided in IntactPbrMeshCache");

            let skins = SkinBindings::structural(tpl);
            let mut snap = Snapshot {
                generation: 1,
                tick: u32::from(form),
                id: 0,
                revision: Revision {
                    removed: 0,
                    damage: u64::from(form),
                    kind: RangeUnitKind::SkobaDrone,
                    dead: false,
                    resistance: config.unit_ablation_resistance,
                    role_resistance_milli: config.unit_role_resistance_milli,
                },
                body: (**tpl).clone(),
                dents: Default::default(),
                segment_dents: Default::default(),
                seg_gone: Vec::new(),
                allied: Some(true),
                config,
            };
            // Even after form-switch bumps revision.damage, reusable_groups still marks root intact.
            assert_eq!(reusable_groups(&snap, tpl), GroupMask::single(None));

            let built = build_body(
                &snap,
                tpl,
                &skins,
                Some(""),
                StockView::Imported,
                Some(ModelDraw { pack, polygonal: true, shared: GroupMask::EMPTY, atlas: true }),
            );
            assert!(!built.is_empty(), "Skoba form {form} polygonal build empty");
            if pack.is_pbr() {
                assert!(built.iter().any(|b| b.finish == Surface::Shell(expected_idx)));
                assert!(built.iter().all(|b| b.finish != Surface::Cut));
            }
            let mut slot = ModelParts::default();
            let epoch = slot.epoch;
            let unique = slot
                .publish_with_pbr_cache(built, GroupMask::single(None), epoch, &mut meshes, Some((&mut pbr_cache, tint)))
                .expect("publish Skoba form");
            assert!(unique.is_empty());
            for part in &slot.parts {
                mesh_handles.insert((form, part.handle.id()));
            }

            // F3 voxel inspection (!polygonal) emits Surface::Finish only.
            let f3 = build_body(
                &snap,
                tpl,
                &skins,
                Some(""),
                StockView::Imported,
                Some(ModelDraw { pack, polygonal: false, shared: GroupMask::EMPTY, atlas: true }),
            );
            assert!(!f3.is_empty());
            assert!(f3.iter().all(|b| matches!(b.finish, Surface::Finish(_))));

            // Dead build produces non-empty charred geometry for every form.
            snap.revision.dead = true;
            assert_eq!(reusable_groups(&snap, tpl), GroupMask::EMPTY);
            let dead = build_body(
                &snap,
                tpl,
                &skins,
                Some(""),
                StockView::Imported,
                Some(ModelDraw { pack, polygonal: true, shared: GroupMask::EMPTY, atlas: true }),
            );
            assert!(!dead.is_empty());
        }
        assert_eq!(model_keys.len(), 3);
        assert_eq!(pbr_key_ids.len(), 3);
        assert!(mesh_handles.len() >= 3);
    }

    #[test]
    fn concurrent_mesh_job_limit_is_bounded_between_two_and_six() {
        let limit = max_concurrent_mesh_jobs();
        let expected = std::thread::available_parallelism()
            .map(|n| (n.get() / 2).clamp(2, 6))
            .unwrap_or(2);
        assert_eq!(limit, expected);
        assert!((2..=6).contains(&limit));
    }

    #[cfg(feature = "foundry")]
    #[test]
    fn partial_hull_or_turret_damage_preserves_intact_pbr_cache_and_intact_group_fast_path() {
        use std::collections::BTreeMap;

        let tpl = sim_core::blast::foundry::template(RangeUnitKind::EclipseT1)
            .expect("EclipseT1 template");
        assert!(tpl.turret_y > 0, "EclipseT1 must have a split turret_y");
        let pack = polygon::bound(tpl).expect("EclipseT1 VXM2 pack");
        assert!(pack.is_pbr(), "EclipseT1 must be PBR");
        let skins = SkinBindings::structural(tpl);
        let config = scaled_config(true, false, 1000);
        let tint = body_tint(Some(true), 0);

        let make_snap = || Snapshot {
            generation: 1,
            tick: 0,
            id: 0,
            revision: Revision {
                removed: 0,
                damage: 0,
                kind: RangeUnitKind::EclipseT1,
                dead: false,
                resistance: config.unit_ablation_resistance,
                role_resistance_milli: config.unit_role_resistance_milli,
            },
            body: (**tpl).clone(),
            dents: Default::default(),
            segment_dents: Default::default(),
            seg_gone: vec![false; tpl.segments.len()],
            allied: Some(true),
            config,
        };

        // 1. Pristine baseline: populate IntactPbrMeshCache + ModelParts with Hull, Turret, Cannon0, Cannon1.
        let clean_snap = make_snap();
        let clean_built = build_body(
            &clean_snap,
            tpl,
            &skins,
            Some(""),
            StockView::Imported,
            Some(ModelDraw {
                pack,
                polygonal: true,
                shared: GroupMask::EMPTY,
                atlas: true,
            }),
        );
        assert!(clean_built.iter().all(|b| b.intact));
        let mut clean_tris = BTreeMap::new();
        for b in &clean_built {
            if matches!(b.finish, Surface::Shell(_)) {
                clean_tris.insert(
                    (b.segment, b.turret),
                    b.mesh.indices().unwrap().len() / 3,
                );
            }
        }
        assert!(clean_tris.contains_key(&(None, false)), "missing clean lower hull");
        assert!(clean_tris.contains_key(&(None, true)), "missing clean upper turret");
        assert!(
            clean_tris.contains_key(&(Some(FOUNDRY_CANNON_0_SEG), true)),
            "missing clean cannon 0"
        );
        assert!(
            clean_tris.contains_key(&(Some(FOUNDRY_CANNON_1_SEG), true)),
            "missing clean cannon 1"
        );

        let mut meshes = Assets::<Mesh>::default();
        let mut pbr_cache = IntactPbrMeshCache::default();
        let key = ModelKey::new(pack, true, true, tint_bucket(Some(true), 0));
        let mut slot = ModelParts::default();
        slot.configure_crawler_tools(key, tpl);
        assert!(slot.split_root_turret);
        let all = GroupMask::all_groups_for(tpl);
        assert!(all.contains(None) && all.contains_root_turret());
        let e0 = slot.epoch;
        assert!(
            slot.publish_with_pbr_cache(clean_built, all, e0, &mut meshes, Some((&mut pbr_cache, tint)))
                .unwrap()
                .is_empty()
        );
        let cached_mesh_count = meshes.len();

        // Find one occupied lower-hull cell (y < turret_y) and one occupied upper-turret cell (y >= turret_y).
        let mut hull_cell = None;
        let mut turret_cell = None;
        for z in 0..tpl.vol.nz {
            for y in 0..tpl.vol.ny {
                for x in 0..tpl.vol.nx {
                    if !tpl.vol.get(usize::from(x), usize::from(y), usize::from(z)) {
                        continue;
                    }
                    if y < tpl.turret_y && hull_cell.is_none() {
                        hull_cell = Some([x, y, z]);
                    } else if y >= tpl.turret_y && turret_cell.is_none() {
                        turret_cell = Some([x, y, z]);
                    }
                }
            }
        }
        let hc = hull_cell.expect("occupied lower-hull cell");
        let tc = turret_cell.expect("occupied upper-turret cell");

        // 2. Hull-only damage (dent + removed voxel in y < turret_y):
        //    - `reusable_groups` keeps `ROOT_TURRET` reusable while invalidating `None`!
        //    - Warm `build_body(shared)` skips Turret + Cannon0 + Cannon1 completely!
        //    - Cold `build_body(EMPTY)` keeps Turret + Cannon0 + Cannon1 on `IntactGroup`
        //      (`b.intact == true`, exact clean triangle count) and reuses `IntactPbrMeshCache`
        //      with ZERO new turret/cannon GPU mesh uploads!
        let mut hull_hit = make_snap();
        assert!(hull_hit.body.remove(usize::from(hc[0]), usize::from(hc[1]), usize::from(hc[2])));
        hull_hit.dents.insert(hc, 120);
        hull_hit.revision.removed = 1;
        hull_hit.revision.damage = 1;

        let (shared_hull_hit, _) = slot.prepare(&meshes, key, &hull_hit, tpl);
        assert!(!shared_hull_hit.contains(None), "damaged lower hull must not be marked reusable");
        assert!(
            shared_hull_hit.contains_root_turret(),
            "untouched upper turret + cannons must remain reusable when only lower hull is hit"
        );
        let warm_hull_hit = build_body(
            &hull_hit,
            tpl,
            &skins,
            Some(""),
            StockView::Imported,
            Some(ModelDraw {
                pack,
                polygonal: true,
                shared: shared_hull_hit,
                atlas: true,
            }),
        );
        assert!(
            warm_hull_hit.iter().all(|b| !b.turret),
            "warm partial build must skip untouched turret & cannons completely"
        );
        assert!(warm_hull_hit.iter().all(|b| !b.intact));

        let cold_hull_hit = build_body(
            &hull_hit,
            tpl,
            &skins,
            Some(""),
            StockView::Imported,
            Some(ModelDraw {
                pack,
                polygonal: true,
                shared: GroupMask::EMPTY,
                atlas: true,
            }),
        );
        for b in cold_hull_hit {
            if b.turret {
                assert!(b.intact, "untouched turret/cannon part must have intact=true");
                if matches!(b.finish, Surface::Shell(_)) {
                    assert_eq!(
                        b.mesh.indices().unwrap().len() / 3,
                        clean_tris[&(b.segment, true)],
                        "untouched turret/cannon {:?} dropped off IntactGroup onto CSR!",
                        b.segment
                    );
                }
                let k = IntactPbrMeshKey::for_surface(b.finish, b.segment, b.turret, false, tint)
                    .unwrap();
                let before = meshes.len();
                let _h = pbr_cache.get_or_insert(k, b.mesh, &mut meshes);
                assert_eq!(
                    meshes.len(),
                    before,
                    "untouched turret/cannon must reuse existing IntactPbrMeshCache Handle<Mesh>"
                );
            } else {
                assert!(!b.intact, "damaged lower hull part must have intact=false");
            }
        }
        assert_eq!(meshes.len(), cached_mesh_count);

        // 3. Turret-only damage (dent + removed voxel in y >= turret_y):
        //    - `reusable_groups` keeps `None` (lower hull) reusable while invalidating `ROOT_TURRET`!
        //    - Warm `build_body(shared)` skips lower hull completely!
        //    - Cold `build_body(EMPTY)` keeps lower hull on `IntactGroup` (`b.intact == true`)
        //      and reuses `IntactPbrMeshCache` with ZERO duplicate hull upload!
        let mut turret_hit = make_snap();
        assert!(turret_hit.body.remove(usize::from(tc[0]), usize::from(tc[1]), usize::from(tc[2])));
        turret_hit.dents.insert(tc, 120);
        turret_hit.revision.removed = 1;
        turret_hit.revision.damage = 1;

        let (shared_turret_hit, _) = slot.prepare(&meshes, key, &turret_hit, tpl);
        assert!(
            shared_turret_hit.contains(None),
            "untouched lower hull must remain reusable when only upper turret is hit"
        );
        assert!(
            !shared_turret_hit.contains_root_turret(),
            "damaged upper turret must not be marked reusable"
        );
        let warm_turret_hit = build_body(
            &turret_hit,
            tpl,
            &skins,
            Some(""),
            StockView::Imported,
            Some(ModelDraw {
                pack,
                polygonal: true,
                shared: shared_turret_hit,
                atlas: true,
            }),
        );
        assert!(
            warm_turret_hit.iter().all(|b| b.turret),
            "warm partial build must skip untouched lower hull completely"
        );
        assert!(warm_turret_hit.iter().all(|b| !b.intact));

        let cold_turret_hit = build_body(
            &turret_hit,
            tpl,
            &skins,
            Some(""),
            StockView::Imported,
            Some(ModelDraw {
                pack,
                polygonal: true,
                shared: GroupMask::EMPTY,
                atlas: true,
            }),
        );
        for b in cold_turret_hit {
            if !b.turret {
                assert!(b.intact, "untouched lower hull must have intact=true");
                if matches!(b.finish, Surface::Shell(_)) {
                    assert_eq!(
                        b.mesh.indices().unwrap().len() / 3,
                        clean_tris[&(None, false)],
                        "untouched lower hull dropped off IntactGroup onto CSR!"
                    );
                }
                let k = IntactPbrMeshKey::for_surface(b.finish, b.segment, b.turret, false, tint)
                    .unwrap();
                let before = meshes.len();
                let _h = pbr_cache.get_or_insert(k, b.mesh, &mut meshes);
                assert_eq!(
                    meshes.len(),
                    before,
                    "untouched lower hull must reuse existing IntactPbrMeshCache Handle<Mesh>"
                );
            } else {
                assert!(!b.intact, "damaged upper turret/cannon part must have intact=false");
            }
        }
        assert_eq!(meshes.len(), cached_mesh_count);
    }

    #[test]
    fn entering_lab_rebuilds_seg_gone_and_predamaged_checkpoint_units_while_skipping_pristine() {
        let config = scaled_config(true, false, 1000);
        let pristine_unit = sim_core::blast::RangeUnit::of_kind(RangeUnitKind::Strider, [0; 3]);
        let pristine_tpl = pristine_unit
            .authored_template()
            .cloned()
            .unwrap_or_else(|| std::sync::Arc::new(pristine_unit.body.clone()));
        let clean_rev = Revision {
            kind: RangeUnitKind::Strider,
            damage: 0,
            removed: 0,
            dead: false,
            resistance: config.unit_ablation_resistance,
            role_resistance_milli: config.unit_role_resistance_milli,
        };

        assert!(
            !needs_entering_lab_rebuild(&pristine_unit, &pristine_tpl, Some(clean_rev)),
            "truly pristine unit already retains MAIN_WORLD vertices and must not rebuild"
        );

        // 1. Whole articulated segment lost (`seg_gone[0] = true`) with empty removal journals.
        let mut seg_lost = sim_core::blast::RangeUnit::of_kind(RangeUnitKind::Strider, [0; 3]);
        assert!(!seg_lost.seg_gone.is_empty());
        seg_lost.seg_gone[0] = true;
        assert!(seg_lost.removed.is_empty() && seg_lost.seg_removed.is_empty());
        assert!(
            needs_entering_lab_rebuild(&seg_lost, &pristine_tpl, Some(clean_rev)),
            "unit with seg_gone must rebuild CPU vertices on entering Laboratory mode"
        );

        // 2. Pre-damaged checkpoint unit (`body.vol` differs from pristine, empty `removed` journal).
        let mut checkpoint_damaged =
            sim_core::blast::RangeUnit::of_kind(RangeUnitKind::Strider, [0; 3]);
        let mut removed_any = false;
        'cell: for z in 0..checkpoint_damaged.body.vol.nz {
            for y in 0..checkpoint_damaged.body.vol.ny {
                for x in 0..checkpoint_damaged.body.vol.nx {
                    if checkpoint_damaged
                        .body
                        .remove(usize::from(x), usize::from(y), usize::from(z))
                    {
                        removed_any = true;
                        break 'cell;
                    }
                }
            }
        }
        assert!(removed_any && checkpoint_damaged.removed.is_empty());
        assert!(
            needs_entering_lab_rebuild(&checkpoint_damaged, &pristine_tpl, Some(clean_rev)),
            "pre-damaged checkpoint unit with empty removal journal must rebuild on entering Lab"
        );

        // 3. Seen revision marked damaged/removed/dead.
        let damaged_rev = Revision {
            damage: 1,
            ..clean_rev
        };
        assert!(needs_entering_lab_rebuild(
            &pristine_unit,
            &pristine_tpl,
            Some(damaged_rev)
        ));
    }
}
