//! Exact clipping of an authored cell. For neighbouring slopes the exposed
//! band may change sign halfway along the edge, so clip it at the crossing.
use super::Vec3;
fn height(code: u8, p: Vec3) -> f32 {
    let [a, b, c] = voxel::unit::cut_plane(code).map(|k| k as f32);
    (a * p.x + b * p.z + c) * 0.5
}

pub(super) fn clip(
    points: [Vec3; 4],
    origin: Vec3,
    axis: usize,
    plus: bool,
    code: u8,
    adjacent: Option<u8>,
) -> Option<[Vec3; 4]> {
    if axis == 1 {
        return Some(if plus {
            points.map(|mut p| {
                p.y = origin.y + height(code, p - origin);
                p
            })
        } else {
            points
        });
    }
    let along = 2 - axis;
    // Opposite corners bound the original face or a single paint quadrant.
    // These planes have slopes 0 or ±1. Their half-height crossings lie
    // exactly on quadrant boundaries.
    let lo = points[0].min(points[2]) - origin;
    let hi = points[0].max(points[2]) - origin;
    let mut bottom = [lo.y; 2];
    let mut top = [0.; 2];
    for j in 0..2 {
        let mut p = Vec3::ZERO;
        p[axis] = u8::from(plus) as f32;
        p[along] = [lo[along], hi[along]][j];
        top[j] = height(code, p).min(hi.y);
        p[axis] = 1. - p[axis];
        if let Some(neighbour) = adjacent {
            bottom[j] = height(neighbour, p).max(lo.y);
        }
    }
    let span = [top[0] - bottom[0], top[1] - bottom[1]];
    if span[0] <= 0. && span[1] <= 0. {
        return None;
    }
    Some(points.map(|mut p| {
        let j = usize::from(p[along] - origin[along] > lo[along]);
        if span[j] < 0. {
            let at = span[0] / (span[0] - span[1]);
            p[along] = origin[along] + lo[along] + at * (hi[along] - lo[along]);
            p.y = origin.y + top[0] + (top[1] - top[0]) * at;
        } else {
            p.y = origin.y
                + if p.y > origin.y + lo.y {
                    top[j]
                } else {
                    bottom[j]
                };
        }
        p
    }))
}
