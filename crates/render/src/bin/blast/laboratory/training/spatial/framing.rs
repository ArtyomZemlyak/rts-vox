use super::{FootPhase, Frame, OVERLAY, Pair, Stage, history};
use bevy::prelude::*;

#[derive(Clone, Copy)]
pub(super) struct Fit {
    pub(super) centre: Vec3,
    pub(super) height: f32,
}

#[derive(Clone, Copy)]
struct Bounds {
    low: Vec3,
    high: Vec3,
}

impl Bounds {
    fn add(&mut self, point: Vec3) {
        self.low = self.low.min(point);
        self.high = self.high.max(point);
    }

    fn joined(mut self, other: Self) -> Self {
        self.add(other.low);
        self.add(other.high);
        self
    }

    fn fit(self, rotation: Quat, aspect: f32, minimum: f32) -> Fit {
        let span = self.high - self.low;
        Fit {
            centre: rotation * ((self.high + self.low) * 0.5),
            height: (1.35 * span.y.max(span.x / aspect.max(0.4)) + 0.16).max(minimum),
        }
    }
}

fn bounds(pair: &Pair, frame: &Frame, foot: Option<usize>, to_camera: Quat, goals: bool) -> Bounds {
    let point = |mm| to_camera * pair.point(mm);
    let single = |mm| Bounds {
        low: point(mm),
        high: point(mm),
    };
    if let Some(leg) = foot.and_then(|id| frame.leg(id)) {
        if leg.severed != 0 {
            return single(leg.hip_mm);
        }
        let [x, _, z] = leg.ankle_mm;
        let mut bounds = single(leg.ankle_mm);
        bounds.add(point(leg.knee_mm));
        bounds.add(point([
            x,
            leg.foot_floor_mm.unwrap_or(frame.ground_y_mm),
            z,
        ]));
        if let Some(goal) = leg
            .swing_goal_mm
            .filter(|_| goals && matches!(leg.phase(), FootPhase::Swing(_)))
        {
            let from = leg.swing_from_mm.unwrap_or(leg.ankle_mm);
            bounds.add(point(from));
            bounds.add(point(goal));
            let midpoint = Vec3::from(from).lerp(Vec3::from(goal), 0.5)
                + Vec3::Y * leg.swing_clearance_mm.unwrap_or_default();
            bounds.add(point(midpoint.to_array()));
        }
        return bounds;
    }
    let [x, _, z] = frame.root_mm;
    let mut bounds = single([x, frame.ground_y_mm, z]);
    for leg in &frame.legs {
        bounds.add(point(leg.hip_mm));
        if leg.severed == 0 {
            bounds.add(point(leg.knee_mm));
            bounds.add(point(leg.ankle_mm));
        }
    }
    bounds
}

pub(super) fn fit(
    pair: &Pair,
    poses: [&Frame; 2],
    stage: &Stage,
    rotation: Quat,
    aspect: [f32; 3],
    history: &history::Samples<'_>,
) -> [Fit; 3] {
    let foot = stage.focus_foot.filter(|_| stage.close_up);
    let minimum = if foot.is_some() { 1.55 } else { 3.15 };
    let to_camera = rotation.inverse();
    let mut extents = poses.map(|pose| bounds(pair, pose, foot, to_camera, true));
    for snapshots in history.iter().flatten() {
        for (side, pose) in snapshots.iter().enumerate() {
            if stage
                .focus_foot
                .is_some_and(|id| pose.leg(id).is_none_or(|leg| leg.severed != 0))
            {
                continue;
            }
            extents[side] =
                extents[side].joined(bounds(pair, pose, stage.focus_foot, to_camera, false));
        }
    }
    let [a, b] = extents;
    let mut fit_a = a.fit(rotation, aspect[0], minimum);
    let mut fit_b = b.fit(rotation, aspect[1], minimum);
    let shared_height = fit_a.height.max(fit_b.height);
    fit_a.height = shared_height;
    fit_b.height = shared_height;
    [
        fit_a,
        fit_b,
        a.joined(b).fit(rotation, aspect[OVERLAY], minimum),
    ]
}

pub(super) fn scale_length(height: f32) -> f32 {
    if height < 1.25 {
        0.25
    } else if height < 3.3 {
        0.5
    } else if height < 7. {
        1.
    } else if height < 15. {
        2.
    } else {
        5.
    }
}
