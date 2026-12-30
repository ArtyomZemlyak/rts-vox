//! A downhill sediment footprint on the survey grid, not a water simulation.
use super::{smoothstep, Vec3};

const BLOCKED: u8 = 255;
const SOURCE: u8 = 254;

// The survey pitch is 16 dm. On level ground a full-strength deposit runs
// out in eight cells. A descending channel carries it farther. The two
// raster passes approximate the strongest incident supply, never summing
// overlapping hills into a saturated plateau.
pub(super) fn runoff(
    run: &mut [u8],
    nx: usize,
    cols: &[[u16; 4]],
    normals: &[Vec3],
    rock: &[f32],
    verge: &[f32],
) {
    let mut any = false;
    for (i, v) in run.iter_mut().enumerate() {
        let [h, mat, water, flags] = cols[i];
        if !matches!(mat, 1 | 6 | 7 | 10) || water > h || flags & 2 != 0 || verge[i] <= 2. {
            *v = BLOCKED;
            continue;
        }
        // A flat shelf, even of exposed bedrock, is not an erosion source.
        let face = smoothstep(0.045, 0.235, 1. - normals[i].y);
        *v = (SOURCE as f32 * face * (0.64 + 0.36 * rock[i])).round() as u8;
        any |= *v > 0;
    }
    if !any {
        return;
    }
    let n = run.len();
    for reverse in [false, true] {
        for j in 0..n {
            let i = if reverse { n - 1 - j } else { j };
            if run[i] >= SOURCE {
                continue;
            }
            let mut best = run[i];
            let mut take = |k: usize, diagonal: bool| {
                if run[k] == BLOCKED || run[k] <= best || cols[k][0] < cols[i][0] {
                    return;
                }
                let loss = match (cols[k][0] - cols[i][0] >= 3, diagonal) {
                    (true, false) => 12,
                    (true, true) => 17,
                    (false, false) => 32,
                    (false, true) => 45,
                };
                best = best.max(run[k].saturating_sub(loss));
            };
            let x = i % nx;
            if reverse && x + 1 < nx {
                take(i + 1, false);
            } else if !reverse && x > 0 {
                take(i - 1, false);
            }
            if j >= nx {
                let row = if reverse { i + nx } else { i - nx };
                take(row, false);
                // Never leak across the corner of a pad or a narrow road.
                if run[row] != BLOCKED {
                    if x > 0 && run[i - 1] != BLOCKED {
                        take(row - 1, true);
                    }
                    if x + 1 < nx && run[i + 1] != BLOCKED {
                        take(row + 1, true);
                    }
                }
            }
            run[i] = best;
        }
    }
}

pub(super) fn deposit(run: u8, ny: f32, shore: f32, conc: f32, open: f32) -> (f32, f32) {
    if run == 0 || run == BLOCKED {
        return (0., 0.);
    }
    let feed = f32::from(run) / SOURCE as f32;
    let level = smoothstep(0.73, 0.97, ny) * (1. - shore);
    let coarse = smoothstep(0.53, 0.95, feed);
    let hold = (0.72 + 0.32 * conc + 0.46 * (1. - open)).clamp(0.2, 1.);
    let fines = smoothstep(0., 0.52, feed) * (1. - coarse) * level * hold;
    (coarse * level, fines)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line<const N: usize>(cols: [[u16; 4]; N], source: usize, width: usize) -> [u8; N] {
        let mut run = [0; N];
        let mut normal = [Vec3::Y; N];
        if source < N {
            normal[source] = Vec3::new(0.8, 0.6, 0.);
        }
        runoff(&mut run, width, &cols, &normal, &[1.; N], &[80.; N]);
        run
    }

    #[test]
    fn downhill_tail_is_bounded_and_reversible() {
        let mut cols = [[20, 7, 0, 0]; 12];
        cols[0] = [45, 6, 0, 0];
        assert_eq!(line(cols, 12, 12), [0; 12]);
        let run = line(cols, 0, 12);
        assert_eq!(run, [254, 242, 210, 178, 146, 114, 82, 50, 18, 0, 0, 0]);
        assert_eq!(run, line(cols, 0, 1));
        cols.reverse();
        let mut other = line(cols, 11, 12);
        other.reverse();
        assert_eq!(run, other);
        let (grit, dry) = deposit(run[1], 1., 0., 0., 1.);
        let (dust, damp) = deposit(run[4], 1., 0., 0., 1.);
        assert!(grit > 0.95 && dry < 0.05 && dust < 0.1 && damp > 0.65);
        assert_eq!(deposit(run[4], 1., 1., 0., 1.), (0., 0.));
    }

    #[test]
    fn barriers_stop_runoff_even_at_a_corner() {
        let hill = [44, 6, 0, 0];
        let dirt = [15, 1, 0, 0];
        for wall in [[15, 17, 0, 0], [15, 2, 0, 0], [15, 7, 16, 0], [15, 7, 0, 2]] {
            let run = line([hill, wall, wall, dirt], 0, 2);
            assert_eq!(run, [SOURCE, BLOCKED, BLOCKED, 0]);
            assert_eq!(deposit(run[1], 1., 0., 0., 1.), (0., 0.));
        }
        assert_eq!(line([hill, dirt, [16, 7, 0, 0]], 0, 3)[2], 0);
    }
}
