//! Optional camera, directional shadow and CPU ray scene witnesses.
//! It does not count pixels, ray hits, shader execution or frame time.
use super::{in_expanded_view, Cache, GlobalTransform, HashSet, Projection, Secondary, ShapeKey, TreePart, Vec3};
use super::super::{GasCamera, Scene, streaming::Streaming, world_bindings::Plant};
use bevy::{
    camera::{
        primitives::{Aabb, Frustum},
        visibility::{CascadesVisibleEntities, VisibleEntities, VisibilitySystems},
    },
    prelude::*,
};
use std::{any::TypeId, sync::OnceLock};

pub(crate) fn enabled() -> bool {
    static FLAG: OnceLock<bool> = OnceLock::new();
    *FLAG.get_or_init(|| std::env::var_os("RTS_VOX_FOREST_PROOF").is_some_and(|v| v == "1"))
}

pub(crate) fn install(app: &mut App) {
    if enabled() {
        // Bevy collects directional visibility after the camera list, before
        // marking newly hidden entities. ViewVisibility alone combines both.
        app.add_systems(PostUpdate, draw.after(VisibilitySystems::MarkNewlyHiddenEntitiesInvisible));
    }
}

/// Only enabled in diagnostic runs. Each silhouette emits three quads, plus
/// a five-vertex top whorl in the playable area. Measure the emitted vertices,
/// never source sites that might have been clipped by the exterior survey.
#[derive(Component)]
pub(crate) struct CrownSet {
    exterior: bool,
    bounds: Box<[Aabb]>,
}

impl CrownSet {
    pub(crate) fn capture(positions: &[[f32; 3]], exterior: bool) -> Option<Self> {
        if !enabled() { return None; }
        Self::measure(positions, exterior)
    }

    pub(crate) fn measure(positions: &[[f32; 3]], exterior: bool) -> Option<Self> {
        let count = if exterior { 12 } else { 17 };
        if positions.is_empty() || !positions.len().is_multiple_of(count) {
            return None;
        }
        let bounds = positions.chunks_exact(count).map(|tree| {
            let mut low = Vec3::splat(f32::INFINITY);
            let mut high = Vec3::splat(f32::NEG_INFINITY);
            for &v in tree {
                low = low.min(Vec3::from(v));
                high = high.max(Vec3::from(v));
            }
            Aabb::from_min_max(low, high)
        }).collect();
        Some(Self { exterior, bounds })
    }

    pub(crate) fn len(&self) -> usize { self.bounds.len() }
}

#[derive(Default)]
struct Draw {
    active: usize,
    camera: usize,
    inside: usize,
    sun: usize,
    sun_only: usize,
}

impl Draw {
    fn record(&mut self, trees: usize, camera: bool, inside: usize, sun: bool) {
        self.active += trees;
        if camera {
            self.camera += trees;
            self.inside += inside;
        }
        if sun {
            self.sun += trees;
            if !camera { self.sun_only += trees; }
        }
    }
}

#[allow(clippy::type_complexity)]
fn draw(
    mut watch: Local<Watch>,
    scene: Res<Scene>,
    stream: Res<Streaming>,
    views: Query<(Entity, &GlobalTransform, &Projection, &Frustum, &VisibleEntities), With<GasCamera>>,
    lights: Query<&CascadesVisibleEntities, With<DirectionalLight>>,
    forest: Query<
        (Entity, &InheritedVisibility, Option<&TreePart>, Option<&Plant>, Option<&CrownSet>),
        Or<(With<TreePart>, With<CrownSet>)>,
    >,
) {
    let Ok((view, pose, lens, frustum, camera)) = views.single() else { return };
    let Some(frame) = watch.begin(&scene, Some((pose, lens))) else { return };
    let index = frame.index.map_or_else(|| "live".to_owned(), |i| i.to_string());
    let camera: HashSet<_> = camera.iter(TypeId::of::<Mesh3d>()).copied().collect();
    // One page can belong to several cascades or lights. Count it only once.
    let mut sun = HashSet::new();
    for light in &lights {
        if let Some(cascades) = light.entities.get(&view) {
            for cascade in cascades {
                sun.extend(cascade.entities.iter().copied());
            }
        }
    }
    let mut total = Draw::default();
    let mut active = [0usize; 3];
    let mut submitted = [0usize; 3];
    let mut levels = [0usize; 3];
    let mut held = 0;
    for (entity, inherited, part, plant, page) in &forest {
        if !inherited.get() {
            held += usize::from(plant.is_some_and(|p| p.needle_lod().is_some()));
            continue;
        }
        let seen = camera.contains(&entity);
        let (group, count, inside) = if let Some(page) = page {
            let overlap = if seen {
                page.bounds.iter().filter(|b| frustum.intersects_obb_identity(b)).count()
            } else { 0 };
            (if page.exterior { 2 } else { 1 }, page.len(), overlap)
        } else if matches!(part, Some(TreePart::Needles | TreePart::Broadleaf)) {
            if let Some(level) = plant.and_then(Plant::needle_lod) {
                levels[level] += 1;
            }
            (0, 1, usize::from(seen))
        } else {
            // Timber belongs to the same tree. A stump no longer has a crown.
            continue;
        };
        active[group] += count;
        if seen { submitted[group] += count; }
        total.record(count, seen, inside, sun.contains(&entity));
    }
    let [mesh, cards, exterior] = active;
    let [draw_mesh, draw_cards, draw_exterior] = submitted;
    let [l0, l1, l2] = levels;
    let span = match lens {
        Projection::Orthographic(p) => p.area.height(),
        _ => 0.,
    };
    println!(
        "FOREST_DRAW index={index} span_dm={span:.1} step={} active={} camera={} culled={} in_bounds={} page_extra={} sun={} sun_only={} mesh={draw_mesh}/{mesh} cards={draw_cards}/{cards} exterior={draw_exterior}/{exterior} lod={l0}/{l1}/{l2} held_needles={held}",
        stream.canopy_steps, total.active, total.camera, total.active - total.camera,
        total.inside, total.camera - total.inside, total.sun, total.sun_only,
    );
}

type Eye<'a> = Option<(&'a GlobalTransform, &'a Projection)>;
type CameraKey = ([u32; 16], [u32; 2]);

#[derive(Default)]
pub(super) struct Watch {
    capture: Option<(u64, usize)>,
    pose: Option<CameraKey>,
    cooldown: u8,
}

impl Watch {
    pub(super) fn begin(&mut self, scene: &Scene, eye: Eye<'_>) -> Option<Frame> {
        if !enabled() {
            return None;
        }
        // capture runs in Update. It increments captured just after queuing
        // a screenshot, before the collector publishes the same PostUpdate.
        let index = if scene.paused && scene.out.is_some() {
            Some(self.capture_index(scene.generation, scene.captured)?)
        } else {
            let (pose, projection) = eye?;
            let lens = match projection {
                Projection::Orthographic(p) => [p.area.width(), p.area.height()],
                Projection::Perspective(p) => [p.fov, p.aspect_ratio],
                _ => [0.; 2],
            };
            let key = (pose.to_matrix().to_cols_array().map(f32::to_bits), lens.map(f32::to_bits));
            if !self.changed(key) { return None; }
            None
        };
        Some(Frame { index, ..Default::default() })
    }

    fn capture_index(&mut self, generation: u64, captured: usize) -> Option<usize> {
        let previous = self.capture.replace((generation, captured));
        if previous == self.capture { return None; }
        captured.checked_sub(1)
    }

    fn changed(&mut self, key: CameraKey) -> bool {
        if self.cooldown != 0 {
            self.cooldown -= 1;
            return false;
        }
        if self.pose == Some(key) { return false; }
        self.pose = Some(key);
        self.cooldown = 59;
        true
    }
}

#[derive(Default)]
pub(super) struct Frame {
    index: Option<usize>,
    tagged: [usize; 2],
    inherited: [usize; 2],
    candidates: Vec<(ShapeKey, usize, bool, usize)>,
}

const NEEDLES: usize = 0;
const BROADLEAF: usize = 1;
const TIMBER: usize = 2;
const STUMP: usize = 3;
const INSIDE: usize = 4;
const FRINGE: usize = 5;
const NETWORK: usize = 6;
const CONTACT: usize = 7;

impl Frame {
    pub(super) fn observe(&mut self, part: Option<&TreePart>, inherited: bool) {
        let i = match part {
            Some(TreePart::Needles) => NEEDLES,
            Some(TreePart::Broadleaf) => BROADLEAF,
            _ => return,
        };
        self.tagged[i] += 1;
        self.inherited[i] += usize::from(inherited);
    }

    pub(super) fn candidate(
        &mut self,
        key: ShapeKey,
        part: Option<&TreePart>,
        page: bool,
        role: Option<Secondary>,
        eye: Eye<'_>,
        centre: Vec3,
        radius: f32,
        trees: usize,
    ) {
        let kind = match part {
            Some(TreePart::Needles) => NEEDLES,
            Some(TreePart::Broadleaf) => BROADLEAF,
            Some(TreePart::Timber) => TIMBER,
            Some(TreePart::Stump) => STUMP,
            None if role == Some(Secondary::Fringe) => FRINGE,
            None if role == Some(Secondary::Network) => NETWORK,
            None if role == Some(Secondary::Contact) => CONTACT,
            None if page => INSIDE,
            _ => return,
        };
        let outside = eye.is_some_and(|(pose, projection)| {
            !in_expanded_view(pose, projection, centre, radius, 0.)
        });
        self.candidates.push((key, kind, outside, trees));
    }

    pub(super) fn report(self, cache: &Cache, origin: [i32; 3], pt: bool, instances: usize) {
        let mut accepted = [0usize; 8];
        let mut outside = [0usize; 8];
        let mut total = [0usize; 8];
        let mut seen = HashSet::new();
        let mut masked = 0;
        let mut network_faces = 0;
        let mut fringe_bytes = 0;
        let mut page_trees = [0usize; 2];
        let mut offered_trees = [0usize; 2];
        for (key, kind, offscreen, trees) in self.candidates {
            if matches!(kind, INSIDE | FRINGE) {
                offered_trees[kind - INSIDE] += trees;
            }
            total[kind] += 1;
            // The mandatory list is all-or-nothing. Each optional fringe
            // batch owns a unique Mesh, retained only after admission.
            if cache.blocked.is_some() { continue; }
            let Some(Some(shape)) = cache.shapes.get(&key) else { continue };
            if shape.is_empty() { continue; }
            accepted[kind] += 1;
            if matches!(kind, INSIDE | FRINGE) {
                page_trees[kind - INSIDE] += trees;
            }
            outside[kind] += usize::from(offscreen);
            if seen.insert(key) {
                if matches!(kind, NEEDLES | BROADLEAF | INSIDE | FRINGE) {
                    masked += shape.len();
                }
                if kind == FRINGE { fringe_bytes += shape.payload_bytes(); }
                if kind == NETWORK { network_faces += shape.len(); }
            }
        }
        let index = self.index.map_or_else(|| "live".to_owned(), |i| i.to_string());
        let [x, y, z] = origin;
        println!(
            "FOREST_RAYS index={index} origin={x},{y},{z} mode={} blocked={} instances={instances} needles={}/{}/{} broadleaf={}/{}/{} timber={} stumps={} pages={} fringe={}/{} fringe_bytes={fringe_bytes} masked_unique={masked} outside_needles={} outside_broadleaf={} outside_pages={} outside_fringe={} network={}/{} network_faces={network_faces} contacts={}/{} card_trees={}/{} fringe_trees={}/{}",
            if pt { "pt" } else { "water" }, cache.blocked.unwrap_or("none"),
            accepted[NEEDLES], self.inherited[NEEDLES], self.tagged[NEEDLES],
            accepted[BROADLEAF], self.inherited[BROADLEAF], self.tagged[BROADLEAF],
            accepted[TIMBER], accepted[STUMP], accepted[INSIDE], accepted[FRINGE], total[FRINGE],
            outside[NEEDLES], outside[BROADLEAF], outside[INSIDE], outside[FRINGE],
            accepted[NETWORK], total[NETWORK], accepted[CONTACT], total[CONTACT],
            page_trees[0], offered_trees[0], page_trees[1], offered_trees[1],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forest_draw_counts_emitted_trees_and_separates_camera_and_sun() {
        let points = [[0., 0., 0.]; 36];
        assert_eq!(CrownSet::measure(&points, true).unwrap().len(), 3);
        assert!(CrownSet::measure(&points, false).is_none());
        assert!(CrownSet::measure(&[], false).is_none());
        let mut draw = Draw::default();
        draw.record(1, true, 1, true);
        draw.record(31, true, 19, false);
        draw.record(12, false, 0, true);
        draw.record(7, false, 0, false);
        assert_eq!((draw.active, draw.camera, draw.inside), (51, 32, 20));
        assert_eq!((draw.sun, draw.sun_only), (13, 12));
    }

    #[test]
    fn capture_and_live_proof_are_bounded() {
        let mut watch = Watch::default();
        assert_eq!(watch.capture_index(7, 0), None);
        assert_eq!(watch.capture_index(7, 1), Some(0));
        assert_eq!(watch.capture_index(7, 1), None);
        assert_eq!(watch.capture_index(7, 2), Some(1));
        assert_eq!(watch.capture_index(8, 1), Some(0));
        let a = ([0; 16], [10, 10]);
        let b = ([0; 16], [12, 12]);
        assert!(watch.changed(a));
        for _ in 0..59 { assert!(!watch.changed(b)); }
        assert!(watch.changed(b));
        for _ in 0..120 { assert!(!watch.changed(b)); }
    }
}
