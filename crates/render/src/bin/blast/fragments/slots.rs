//! Persistent render identities and exact pose reuse. Physics owns every piece.
use super::{Entity, Handle, Mesh, Quat, StandardMaterial, Transform, Vec3};
use sim_core::{burst::Fragment, damage::V3};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    position: V3,
    basis: [V3; 3],
    mm: u16,
    shape: u64,
    section: bool,
}
impl Stamp {
    fn of(f: &Fragment) -> Self {
        Self {
            position: f.position,
            basis: f.basis,
            mm: f.mm,
            shape: f.shape,
            section: f.chunk.is_some(),
        }
    }
}

pub(super) struct Appearance {
    pub polygonal: bool,
    pub colours: Vec<(Handle<Mesh>, Vec<[f32; 4]>)>,
    pub materials: Vec<Handle<StandardMaterial>>,
}
pub(super) struct Slot {
    pub entity: Entity,
    pub key: (u64, bool),
    pub diagnostic: bool,
    pub colour: Option<[u8; 3]>,
    pub children: Vec<Entity>,
    pub appearance: Option<Box<Appearance>>,
    mesh: Option<render::model::FragmentMeshKey>,
    stamp: Stamp,
    prev_rot: Quat,
    current: Transform,
    shown: Transform,
}
impl Slot {
    pub fn new(
        entity: Entity,
        key: (u64, bool),
        f: &Fragment,
        current: Transform,
        shown: Transform,
    ) -> Self {
        Self {
            entity,
            key,
            diagnostic: false,
            colour: None,
            children: Vec::new(),
            appearance: None,
            mesh: mesh_key(f),
            stamp: Stamp::of(f),
            prev_rot: current.rotation,
            current,
            shown,
        }
    }
    pub fn sampled_pose(&self) -> (Transform, Quat) {
        (self.shown, self.prev_rot)
    }
    pub fn resume_rotation(&mut self, previous: Quat) {
        self.prev_rot = previous;
    }
    pub fn matches(&self, key: (u64, bool), f: &Fragment) -> bool {
        self.key == key && self.mesh == mesh_key(f)
    }
    /// Recompute the quaternion/scale only when authoritative geometry moved.
    /// Previous positions and alpha remain live, including pause and restart.
    /// Equal pictures return no update, avoiding Bevy's Changed<Transform> work.
    pub fn sample(
        &mut self,
        f: &Fragment,
        previous: Option<Vec3>,
        alpha: f32,
        make: impl FnOnce() -> Transform,
    ) -> Option<Transform> {
        let stamp = Stamp::of(f);
        if self.stamp != stamp {
            let prior_rot = self.current.rotation;
            self.current = make();
            self.prev_rot = if !f.resting && f.chunk.is_some() {
                prior_rot
            } else {
                self.current.rotation
            };
            self.stamp = stamp;
        } else if alpha >= 1.0 || f.resting || f.chunk.is_none() {
            self.prev_rot = self.current.rotation;
        }
        let rot_stationary = self.prev_rot == self.current.rotation;
        if self.shown == self.current
            && rot_stationary
            && previous.is_none_or(|p| p == self.current.translation)
        {
            return None;
        }
        let prev_rot = (!f.resting && f.chunk.is_some()).then_some(self.prev_rot);
        let next = interpolate_pose(self.current, previous, prev_rot, alpha);
        if next == self.shown {
            None
        } else {
            self.shown = next;
            Some(next)
        }
    }
}
fn mesh_key(f: &Fragment) -> Option<render::model::FragmentMeshKey> {
    f.chunk
        .is_none()
        .then_some((f.material, f.shape, f.side, f.paint))
}
pub(super) fn nlerp_quat(prev: Quat, curr: Quat, alpha: f32) -> Quat {
    let aligned_prev = if prev.dot(curr) < 0.0 { -prev } else { prev };
    let mixed = aligned_prev.lerp(curr, alpha);
    let len_sq = mixed.length_squared();
    if len_sq > 1e-12 {
        mixed / len_sq.sqrt()
    } else {
        curr
    }
}
pub(super) fn interpolate_pose(
    mut current: Transform,
    previous: Option<Vec3>,
    prev_rot: Option<Quat>,
    alpha: f32,
) -> Transform {
    current.translation = previous
        .unwrap_or(current.translation)
        .lerp(current.translation, alpha);
    if let Some(q0) = prev_rot {
        current.rotation = nlerp_quat(q0, current.rotation, alpha);
    }
    current
}
pub(super) fn interpolate(current: Transform, previous: Option<Vec3>, alpha: f32) -> Transform {
    interpolate_pose(current, previous, None, alpha)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fx::Fx;

    fn piece() -> Fragment {
        Fragment {
            id: 7,
            position: V3::new(Fx::from_int(8), Fx::ZERO, Fx::ZERO),
            velocity: V3::ZERO,
            material: 3,
            paint: None,
            mm: 100,
            basis: [
                V3::new(Fx::ONE, Fx::ZERO, Fx::ZERO),
                V3::new(Fx::ZERO, Fx::ONE, Fx::ZERO),
                V3::new(Fx::ZERO, Fx::ZERO, Fx::ONE),
            ],
            mass_g: 1,
            count: 1,
            shape: 1,
            side: 1,
            chunk: None,
            held: 0,
            resting: true,
        }
    }
    fn slot(f: &Fragment, current: Transform) -> Slot {
        Slot::new(Entity::from_bits(7), (0, false), f, current, current)
    }
    #[test]
    fn sleeping_piece_skips_pose_rebuild_and_transform_updates() {
        let f = piece();
        let current = Transform::from_xyz(8.0, 0.0, 0.0);
        let mut s = slot(&f, current);
        for alpha in [0.0, 0.25, 0.75, 1.0] {
            for previous in [None, Some(current.translation)] {
                assert!(s
                    .sample(&f, previous, alpha, || panic!("unchanged pose rebuilt"))
                    .is_none());
            }
        }
    }
    #[test]
    fn flying_and_just_landed_piece_preserve_every_interpolated_frame() {
        let mut f = piece();
        let mut current = Transform::from_xyz(8.0, 0.0, 0.0);
        let mut s = slot(&f, current);
        for tick in 0..4 {
            let previous = Some(current.translation);
            f.position.x = f.position.x.add(Fx::from_int(3));
            f.resting = tick == 3;
            current.translation.x += 3.0;
            for (frame, alpha) in [0.0, 0.2, 0.6, 1.0].into_iter().enumerate() {
                let next = s.sample(&f, previous, alpha, || {
                    assert_eq!(frame, 0, "same-tick quaternion rebuilt");
                    current
                });
                let expected = interpolate(current, previous, alpha);
                assert_eq!(next.unwrap_or(s.shown), expected);
            }
        }
        assert!(s
            .sample(&f, None, 1.0, || panic!("resting rebuild"))
            .is_none());
    }
    #[test]
    fn same_tick_pose_rotation_and_scale_changes_are_not_lost() {
        let mut f = piece();
        let current = Transform::from_xyz(8.0, 0.0, 0.0);
        let mut s = slot(&f, current);
        for change in 0..4 {
            match change {
                0 => f.position.y = Fx::ONE,
                1 => f.basis.swap(0, 2),
                2 => f.mm = 200,
                _ => f.shape = 3,
            }
            let expected = Transform::from_xyz(8.0, change as f32 + 1.0, 0.0);
            assert_eq!(s.sample(&f, None, 1.0, || expected), Some(expected));
        }
    }
    #[test]
    fn extra_inventory_does_not_rebuild_a_saturated_pile_pose() {
        let mut f = piece();
        f.shape = u64::MAX;
        f.side = 4;
        f.count = 64;
        let mut s = slot(&f, Transform::default());
        f.count = 4096;
        f.mass_g *= 64;
        assert!(s.matches((0, false), &f));
        assert!(s
            .sample(&f, None, 1.0, || panic!("inventory is not geometry"))
            .is_none());
    }
    #[test]
    fn pause_and_previous_tick_changes_update_picture_without_rebuilding_pose() {
        let f = piece();
        let current = Transform::from_xyz(8.0, 0.0, 0.0);
        let mut s = slot(&f, current);
        for (previous, alpha) in [
            (Some(Vec3::ZERO), 0.25),
            (Some(Vec3::ZERO), 1.0),
            (Some(Vec3::splat(2.0)), 0.5),
            (None, 1.0),
        ] {
            let next = s.sample(&f, previous, alpha, || panic!("unchanged physics rebuilt"));
            assert_eq!(
                next.unwrap_or(s.shown),
                interpolate(current, previous, alpha)
            );
        }
    }
    #[test]
    fn reset_or_merge_reusing_an_id_rebuilds_changed_mesh_and_finish() {
        let f = piece();
        let s = slot(&f, Transform::default());
        assert!(s.matches((0, false), &f));
        for change in 0..4 {
            let mut next = piece();
            match change {
                0 => next.material = 2,
                1 => next.shape = 3,
                2 => next.side = 2,
                _ => next.paint = Some([0, 1, 2]),
            }
            assert!(!s.matches((0, false), &next));
        }
        assert!(!s.matches((123, false), &f));
        assert!(!s.matches((0, true), &f));
    }
    #[test]
    fn airborne_detached_section_nlerps_rotation_across_hemisphere_sign_flips() {
        use sim_core::{
            burst::chunk::{Chunk, Shape},
            damage::Frame,
        };
        let template = voxel::unit::tank();
        let cell = [template.core.0, template.core.1, template.core.2];
        let mut shape = Shape::default();
        shape.add(cell, template.turret_y);
        let frame = Frame::new(&template, V3::ZERO, 0, V3::UP);
        let mut f = piece();
        f.resting = false;
        f.chunk = Some(Box::new(Chunk::new(0, 1, vec![cell], [frame; 2], shape)));

        let q0 = Quat::IDENTITY;
        let start = Transform::from_xyz(0.0, 10.0, 0.0).with_rotation(q0);
        let mut s = slot(&f, start);

        // Opposite-hemisphere representation (-q1) of a +60 deg yaw must take the short arc.
        let q1_pos = Quat::from_rotation_y(std::f32::consts::FRAC_PI_3);
        let q1_neg = -q1_pos;
        f.basis.swap(0, 2);
        f.position.x = Fx::from_int(4);
        let end = Transform::from_xyz(4.0, 10.0, 0.0).with_rotation(q1_neg);

        let mid = s
            .sample(&f, Some(start.translation), 0.5, || end)
            .expect("interpolated section frame");
        assert!((mid.translation - Vec3::new(2.0, 10.0, 0.0)).length() < 1e-5);
        // F3 replaces the entity midway through this tick. Rendering the
        // next subframe must continue the original short arc.
        let (shown, previous_rotation) = s.sampled_pose();
        assert_eq!(shown, mid);
        let mut replacement = Slot::new(Entity::from_bits(8), s.key, &f, end, shown);
        replacement.resume_rotation(previous_rotation);
        assert_eq!(
            replacement.sample(&f, Some(start.translation), 0.75, || panic!("pose changed")),
            s.sample(&f, Some(start.translation), 0.75, || panic!("pose changed"))
        );
        let expected_mid = Quat::from_rotation_y(std::f32::consts::FRAC_PI_6);
        assert!(
            mid.rotation.dot(expected_mid).abs() > 0.999,
            "hemisphere flip caused reverse spin: got {:?}",
            mid.rotation
        );
    }
}
