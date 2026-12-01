use super::{COLORS, CONTACT, FootPhase, Frame, OVERLAY, Pair, Stage, ring};
use bevy::prelude::*;

pub(crate) const COUNT: usize = 3;
pub(super) type Samples<'a> = [Option<[&'a Frame; 2]>; COUNT];
pub(super) const OPACITY: [f32; COUNT] = [0.58, 0.37, 0.22];

pub(super) fn samples(pair: &Pair, tick: u32) -> Samples<'_> {
    let stride = (pair.rate.saturating_add(2) / 5).max(1);
    let mut ceiling = tick.saturating_sub(1);
    std::array::from_fn(|index| {
        let requested = tick.checked_sub(stride.saturating_mul(index as u32 + 1))?;
        let floor = requested.saturating_sub(stride - 1).max(pair.first());
        let mut search = requested.min(ceiling);
        while search >= floor {
            let [a, b] = pair.frames(search);
            if a.tick < floor || b.tick < floor {
                break;
            }
            if a.tick == b.tick {
                ceiling = a.tick.saturating_sub(1);
                return Some([a, b]);
            }
            search = a.tick.min(b.tick);
        }
        None
    })
}

pub(super) fn anchor(poses: [&Frame; 2], slot: usize, stage: &Stage) -> Option<Vec3> {
    let landmark = |frame: &Frame| {
        if let Some(id) = stage.focus_foot {
            let leg = frame.leg(id)?;
            (leg.severed == 0).then(|| Vec3::from(leg.knee_mm))
        } else {
            Some(frame.pelvis_mm())
        }
    };
    if slot != OVERLAY {
        return landmark(poses[slot]);
    }
    match poses.map(landmark) {
        [Some(a), Some(b)] => Some((a + b) * 0.5),
        [a, b] => a.or(b),
    }
}

pub(super) fn draw<C: GizmoConfigGroup>(
    gizmos: &mut Gizmos<C>,
    pair: &Pair,
    stage: &Stage,
    snapshots: &Samples<'_>,
    side: usize,
) {
    let point = |mm| pair.point(mm);
    for (index, poses) in snapshots.iter().enumerate().rev() {
        let Some(poses) = poses else { continue };
        let frame = poses[side];
        let opacity = OPACITY[index];
        let ink = COLORS[side].with_alpha(opacity);
        if stage.focus_foot.is_none() {
            for (a, b) in frame
                .legs
                .iter()
                .zip(frame.legs.iter().cycle().skip(1))
                .take(if frame.legs.len() == 2 {
                    1
                } else {
                    frame.legs.len()
                })
            {
                gizmos.line(point(a.hip_mm), point(b.hip_mm), ink);
            }
        }
        for leg in &frame.legs {
            if leg.severed != 0 || stage.focus_foot.is_some_and(|id| id != leg.leg) {
                continue;
            }
            let knee = point(leg.knee_mm);
            let ankle = point(leg.ankle_mm);
            if !stage.close_up {
                gizmos.line(point(leg.hip_mm), knee, ink);
            }
            gizmos.line(knee, ankle, ink);
            if stage.layers[2] && matches!(leg.phase(), FootPhase::Contact) {
                let [x, _, z] = leg.ankle_mm;
                let ground = point([x, leg.foot_floor_mm.unwrap_or(frame.ground_y_mm) + 23., z]);
                ring(gizmos, ground, 0.11, CONTACT.with_alpha(opacity), 12);
            }
        }
    }
}
