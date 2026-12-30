//! Optional capture witness for geometry submitted to the CPU ray scene.
//! It does not count pixels, ray hits, shader execution or frame time.
use super::{in_expanded_view, Cache, GlobalTransform, HashSet, Projection, Secondary, ShapeKey, TreePart, Vec3};
use super::super::Scene;

type Eye<'a> = Option<(&'a GlobalTransform, &'a Projection)>;
type CameraKey = ([u32; 16], [u32; 2]);

#[derive(Default)]
pub(super) struct Watch {
    enabled: Option<bool>,
    capture: Option<(u64, usize)>,
    pose: Option<CameraKey>,
    cooldown: u8,
}

impl Watch {
    pub(super) fn begin(&mut self, scene: &Scene, eye: Eye<'_>) -> Option<Frame> {
        if !*self.enabled.get_or_insert_with(|| {
            std::env::var_os("RTS_VOX_FOREST_PROOF").is_some_and(|v| v == "1")
        }) {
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
    candidates: Vec<(ShapeKey, usize, bool)>,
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
        self.candidates.push((key, kind, outside));
    }

    pub(super) fn report(self, cache: &Cache, origin: [i32; 3], pt: bool, instances: usize) {
        let mut accepted = [0usize; 8];
        let mut outside = [0usize; 8];
        let mut total = [0usize; 8];
        let mut seen = HashSet::new();
        let mut masked = 0;
        let mut network_faces = 0;
        let mut fringe_bytes = 0;
        for (key, kind, offscreen) in self.candidates {
            total[kind] += 1;
            // The mandatory list is all-or-nothing. Each optional fringe
            // batch owns a unique Mesh, retained only after admission.
            if cache.blocked.is_some() { continue; }
            let Some(Some(shape)) = cache.shapes.get(&key) else { continue };
            if shape.is_empty() { continue; }
            accepted[kind] += 1;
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
            "FOREST_RAYS index={index} origin={x},{y},{z} mode={} blocked={} instances={instances} needles={}/{}/{} broadleaf={}/{}/{} timber={} stumps={} pages={} fringe={}/{} fringe_bytes={fringe_bytes} masked_unique={masked} outside_needles={} outside_broadleaf={} outside_pages={} outside_fringe={} network={}/{} network_faces={network_faces} contacts={}/{}",
            if pt { "pt" } else { "water" }, cache.blocked.unwrap_or("none"),
            accepted[NEEDLES], self.inherited[NEEDLES], self.tagged[NEEDLES],
            accepted[BROADLEAF], self.inherited[BROADLEAF], self.tagged[BROADLEAF],
            accepted[TIMBER], accepted[STUMP], accepted[INSIDE], accepted[FRINGE], total[FRINGE],
            outside[NEEDLES], outside[BROADLEAF], outside[INSIDE], outside[FRINGE],
            accepted[NETWORK], total[NETWORK], accepted[CONTACT], total[CONTACT],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
