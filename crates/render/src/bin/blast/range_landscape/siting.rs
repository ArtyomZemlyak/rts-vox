//! Horizontal clearance for the two LODs of a fitted survey rock.
//! Built once on installation of an independent landscape, including auto surveys.
//! Rows store half-open XZ rectangles in dm, including all water owners.
use super::{BlastRange, RangeLayout, Transform, Vec2, Vec3};

const ROW: i32 = 128;

pub(super) fn along_strike(down: Vec2, span: f32, child: f32, side: f32) -> Vec2 {
    let sign = if side < 0.5 { -1. } else { 1. };
    down.perp() * (sign * 0.43 * (span + child))
}

pub(super) struct Clearance {
    width: i32,
    depth: i32,
    rows: Vec<Vec<[i32; 4]>>,
}

impl Clearance {
    fn land(map: &RangeLayout) -> Self {
        let [width, _, depth] = map.size.map(|n| n as i32);
        let mut out = Self {
            width,
            depth,
            rows: vec![Vec::new(); ((depth + ROW - 1) / ROW) as usize],
        };
        out.insert(map.clear_min, map.clear_max);
        for zone in &map.zones {
            if zone.level.is_some() {
                out.insert(zone.min, zone.max);
            }
        }
        for b in &map.blocks {
            out.insert([b.min[0], b.min[2]], [b.max[0], b.max[2]]);
        }
        for b in &map.initial_debris {
            out.insert([b.min[0], b.min[2]], [b.max[0], b.max[2]]);
        }
        out
    }

    pub(super) fn new(sim: &BlastRange, map: &RangeLayout) -> Self {
        let mut out = Self::land(map);
        // PublishedRailSection carries the exact same inclusive XZ bounds.
        // Reserve the plan of the whole span, including bridge approaches.
        if let Some(network) = &sim.rails {
            for s in network.sections.iter().flatten() {
                out.rail([s.bbox_min[0], s.bbox_min[2], s.bbox_max[0], s.bbox_max[2]]);
            }
        } else if let Some(network) = &sim.published_rail {
            for s in &network.sections {
                out.rail(s.bbox_xz);
            }
        }
        out
    }

    fn rail(&mut self, [x, z, u, w]: [i32; 4]) {
        self.insert([x, z], [u.saturating_add(1), w.saturating_add(1)]);
    }

    fn insert(&mut self, [x, z]: [i32; 2], [u, w]: [i32; 2]) {
        let z = z.max(0);
        let w = w.min(self.depth);
        if x < u && z < w {
            for row in z / ROW..=(w - 1) / ROW {
                self.rows[row as usize].push([x, z, u, w]);
            }
        }
    }

    pub(super) fn clear(
        &self,
        map: &RangeLayout,
        pose: &Transform,
        extent: Vec3,
        stems: bool,
    ) -> bool {
        let h = pose.scale * extent;
        let r = pose.rotation;
        let reach = (r * Vec3::X).abs() * h.x
            + (r * Vec3::Y).abs() * h.y
            + (r * Vec3::Z).abs() * h.z;
        let lo = (pose.translation - reach).floor().as_ivec3();
        let hi = (pose.translation + reach).ceil().as_ivec3();
        if lo.x < 0 || lo.z < 0 || hi.x > self.width || hi.z > self.depth {
            return false;
        }
        let clear = (lo.z / ROW..=(hi.z - 1) / ROW).all(|row| {
            self.rows[row as usize].iter().all(|&[x, z, u, w]| {
                lo.x >= u || hi.x <= x || lo.z >= w || hi.z <= z
            })
        });
        if !clear || !super::cutbanks::clear_of_roads(map, pose.translation, r, h) {
            return false;
        }
        if stems && map.forest_regions.as_ref().is_none_or(|regions| !regions.is_empty()) {
            // Check the final projected box against only the habitat cells
            // it touches. Protect the trunk plus the same 2 dm allowance
            // as beds::clear_stems, even at the corner of a rotated slab.
            let x = (lo.x - 2).max(0) as u32;
            let z = (lo.z - 2).max(0) as u32;
            let u = (hi.x + 2).min(self.width) as u32;
            let w = (hi.z + 2).min(self.depth) as u32;
            for j in z / 28..w.div_ceil(28) {
                for i in x / 28..u.div_ceil(28) {
                    if let Some(tree) = modding::range::TreeSite::in_cell(Some(map), i, j) {
                        if (x..u).contains(&tree.x) && (z..w).contains(&tree.z) {
                            return false;
                        }
                    }
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::prelude::Quat;
    use modding::range::RangeBlock;

    #[test]
    fn survey_siting_joints_cross_the_fall_line_but_leave_both_cores_clear() {
        use super::super::weathered::Cover;
        for down in [Vec2::X, Vec2::Y, Vec2::new(-0.6, 0.8)] {
            for span in [44., 77., 114.] {
                let mut cover = Cover::default();
                cover.mark(256, 256, span);
                for fraction in [0.42, 0.72] {
                    let child = span * fraction;
                    for side in [0.2, 0.7] {
                        let step = along_strike(down, span, child, side);
                        assert!(step.dot(down).abs() < 0.001);
                        let d = step.as_ivec2();
                        assert!(d.as_vec2().length() < (span + child) * 0.5);
                        assert!(cover.clear(256 + d.x, 256 + d.y, child));
                    }
                }
            }
        }
    }

    #[test]
    fn survey_siting_checks_rotated_lips_against_roads_ore_and_stems() {
        use modding::range::{RangeForest, RangeRoad, TreeSite};
        let mut map = RangeLayout::from_ron(include_str!(
            "../../../../../../data/range-cover.ron"
        )).unwrap();
        map.size = [320, 256, 192];
        map.clear_min = [0, 0];
        map.clear_max = [12, 12];
        map.zones.clear();
        map.blocks.clear();
        map.initial_debris.clear();
        map.roads.clear();
        map.forest_regions = Some(vec![RangeForest {
            min: [112, 112],
            max: [140, 140],
            density: 100,
            fade_at_edge: false,
            habitat: String::new(),
            tree_height: None,
        }]);
        let site = TreeSite::in_cell(Some(&map), 4, 4).unwrap();
        let (x, z) = (site.x as i32, site.z as i32);
        let mut pose = Transform::from_xyz(x as f32, 96., (z - 22) as f32)
            .with_scale(Vec3::new(48., 15., 8.));
        let extent = Vec3::splat(0.5);
        let sites = Clearance::land(&map);
        assert!(sites.clear(&map, &pose, extent, true));
        pose.rotation = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        assert!(sites.clear(&map, &pose, extent, false));
        assert!(!sites.clear(&map, &pose, extent, true));
        map.forest_regions = Some(Vec::new());
        assert!(sites.clear(&map, &pose, extent, true));
        map.roads.push(RangeRoad { width: 16, points: vec![[32, z], [208, z]] });
        assert!(!sites.clear(&map, &pose, extent, true));
        map.roads.clear();
        map.blocks.push(RangeBlock {
            min: [x, 71, z],
            max: [x + 2, 82, z + 2],
            material: 17,
        });
        let sites = Clearance::land(&map);
        assert!(!sites.clear(&map, &pose, extent, true));
        pose.rotation = Quat::IDENTITY;
        assert!(sites.clear(&map, &pose, extent, true));
    }

    #[test]
    fn survey_siting_respects_water_owners_and_track_edges_across_rows() {
        let mut map = RangeLayout::from_ron(include_str!(
            "../../../../../../data/range-cover.ron"
        )).unwrap();
        map.size = [480, 512, 288];
        map.blocks.clear();
        map.zones.clear();
        map.initial_debris.clear();
        map.clear_min = [20, 106];
        map.clear_max = [45, 148];
        for (x, material) in [(110, modding::water::MATERIAL), (210, 5)] {
            map.blocks.push(RangeBlock {
                min: [x, 71, 134],
                max: [x + 8, 82, 143],
                material,
            });
        }
        let mut sites = Clearance::land(&map);
        sites.rail([310, 135, 317, 142]);
        let extent = Vec3::splat(0.5);
        let mut pose = Transform::from_xyz(0., 80., 121.)
            .with_scale(Vec3::new(42., 15., 8.));
        for x in [114., 214., 314.] {
            pose.translation.x = x;
            pose.rotation = Quat::IDENTITY;
            assert!(sites.clear(&map, &pose, extent, false));
            pose.rotation = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
            assert!(!sites.clear(&map, &pose, extent, false));
        }
        pose.translation.x = 32.;
        assert!(!sites.clear(&map, &pose, extent, false));
        pose.translation = Vec3::new(430., 80., 260.);
        assert!(sites.clear(&map, &pose, extent, false));
        pose.translation.z += 10.;
        assert!(!sites.clear(&map, &pose, extent, false));
    }
}
