//! Close the split rail heads at a three-way turnout. Only the steel is
//! rounded. The support, voxel deck, section limits and train paths still
//! come from the simulation. Rebuild only when the static mesh changes.
use super::*;

const SPANS: usize = 6;
type Frame = (Vec3, Vec3);

#[derive(Clone, Copy)]
pub(super) struct Turnout {
    from_end: bool,
    trim: usize,
    frames: [Frame; SPANS + 1],
}

impl Turnout {
    pub(super) fn replaces(&self, segment: usize, count: usize) -> bool {
        let local = if self.from_end {
            count - segment - 1
        } else {
            segment
        };
        local < self.trim
    }

    pub(super) fn draw(&self, steel: &mut RawTriBuf, offset: f32, color: [f32; 4]) {
        for pair in self.frames.windows(2) {
            let [(a, ra), (b, rb)] = [pair[0], pair[1]];
            let lift = Vec3::Y * (0.35 + SLEEPER_H);
            steel.push_beam_tapered(
                a + ra * offset + lift,
                b + rb * offset + lift,
                ra,
                rb,
                Vec3::Y,
                RAIL_HEAD_W * 0.5,
                RAIL_HEAD_H,
                color,
                false,
            );
        }
    }
}

#[derive(Clone, Copy)]
struct Arm<'a> {
    sec: &'a PublishedRailSection,
    end: bool,
    away: Vec3,
}

fn along(arm: Arm, k: usize) -> Frame {
    let n = arm.sec.samples.len();
    let (p, r) = arm.sec.samples[if arm.end { n - 1 - k } else { k }];
    let right = Vec3::new(r[0] as f32, 0., r[2] as f32).normalize_or_zero();
    (
        Vec3::from_array(p.map(|v| v as f32)),
        if arm.end { -right } else { right },
    )
}

type Ends<'a> = BTreeMap<(u16, bool, [i32; 3]), Arm<'a>>;

// The small final section of the incoming edge can be shorter than the
// switch. Do not extend the blades over a missing or unfinished section.
fn supported<'a>(mut arm: Arm<'a>, length: f32, ends: &Ends<'a>) -> bool {
    let (origin, right) = along(arm, 0);
    for _ in 0..4 {
        let n = arm.sec.samples.len();
        for k in 0..n {
            let (p, r) = along(arm, k);
            if p.y != origin.y || right.dot(r) < 0.999 || (p - origin).dot(right).abs() > 1.5 {
                return false;
            }
            if (p - origin).dot(arm.away) >= length {
                return true;
            }
        }
        let far = arm.sec.samples[if arm.end { 0 } else { n - 1 }].0;
        let Some(&next) = ends.get(&(arm.sec.edge, arm.end, far)) else {
            return false;
        };
        if next.sec.lanes != arm.sec.lanes || next.sec.allied != arm.sec.allied {
            return false;
        }
        arm = next;
    }
    false
}

// Only tackle a level fork with an unambiguous through track. If the
// switch is damaged or the bend is too short to fit the outermost rail,
// keep the ordinary section geometry all the way to its final sample.
fn fit([a, b, branch]: [Arm; 3], pitch: f32, ends: &Ends) -> Option<Turnout> {
    if a.away.dot(b.away) > -0.999 || a.sec.lanes != branch.sec.lanes || b.sec.lanes != a.sec.lanes
    {
        return None;
    }
    let incoming = if a.away.dot(branch.away) < 0. { a } else { b };
    let fwd = -incoming.away;
    let cos = fwd.dot(branch.away);
    if !(0.42..0.98).contains(&cos) {
        return None;
    }
    let (origin, _) = along(branch, 0);
    let half = f32::from(branch.sec.lanes.saturating_sub(1)) * pitch * 0.5 + RAIL_GAUGE_HALF;
    let trim = 3;
    if branch.sec.samples.len() <= trim {
        return None;
    }
    let (tip, exit_right) = along(branch, trim);
    let length = tip.distance(origin);
    // Minimum radius of a quadratic Bezier with equal tangent runs.
    let radius = length * (1. + cos) / (2. * (1. - cos)).sqrt();
    if length < 8. || radius <= half + RAIL_HEAD_W || length > 64. {
        return None;
    }
    for k in 1..=trim {
        let (p, right) = along(branch, k);
        if p.y != origin.y
            || right.dot(exit_right) < 0.999
            || (p - origin).dot(exit_right).abs() > 1.5
        {
            return None;
        }
    }
    if !supported(incoming, length, ends) {
        return None;
    }
    let entry = origin - fwd * length;
    let frames = std::array::from_fn(|i| {
        let t = i as f32 / SPANS as f32;
        let p = entry.lerp(origin, t).lerp(origin.lerp(tip, t), t);
        let right = fwd.cross(Vec3::Y).lerp(exit_right, t).normalize();
        (p, right)
    });
    Some(Turnout {
        from_end: branch.end,
        trim,
        frames,
    })
}

pub(super) fn plan(pr: &PublishedRail, pitch: f32) -> BTreeMap<u32, Turnout> {
    let mut junctions: BTreeMap<_, Vec<_>> = pr
        .rail_nodes
        .iter()
        .filter(|n| n.degree == 3)
        .map(|n| ((n.allied, n.pos), Vec::new()))
        .collect();
    let mut plan = BTreeMap::new();
    if junctions.is_empty() {
        return plan;
    }
    let mut ends = Ends::new();
    for sec in &pr.sections {
        if sec.samples.len() < 2
            || sec.state != SectionState::Operational
            || sec.build_permille != 1000
            || sec.kind == SectionKind::Tunnel
        {
            continue;
        }
        for end in [false, true] {
            let k = if end { sec.samples.len() - 1 } else { 0 };
            let mut arm = Arm {
                sec,
                end,
                away: Vec3::ZERO,
            };
            let (origin, r) = along(arm, 0);
            let (p, _) = along(arm, 1);
            if p.y != origin.y || r.length_squared() < 0.99 {
                continue;
            }
            arm.away = Vec3::Y.cross(r);
            ends.insert((sec.edge, end, sec.samples[k].0), arm);
            if let Some(arms) = junctions.get_mut(&(sec.allied, sec.samples[k].0)) {
                arms.push(arm);
            }
        }
    }
    for arms in junctions.values() {
        let &[a, b, c] = arms.as_slice() else {
            continue;
        };
        if a.sec.edge == b.sec.edge || b.sec.edge == c.sec.edge || c.sec.edge == a.sec.edge {
            continue;
        }
        for tips in [[a, b, c], [b, c, a], [c, a, b]] {
            if let Some(turnout) = fit(tips, pitch, &ends) {
                plan.insert(tips[2].sec.id, turnout);
                break;
            }
        }
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use sim_core::blast::rail::PublishedRailNode;

    fn fixture(sign: i32, reversed: bool) -> PublishedRail {
        let mut pr = PublishedRail::default();
        pr.rail_nodes.push(PublishedRailNode {
            id: 1,
            pos: [760, 32, 680],
            tangent_milli: [1000, 0, 0],
            lanes: 3,
            allied: true,
            degree: 3,
            switch_target: 0,
        });
        let sec = |id, edge, xs: &[i32]| PublishedRailSection {
            id,
            edge,
            lanes: 3,
            allied: true,
            kind: SectionKind::Surface,
            state: SectionState::Operational,
            s0_cells: 0,
            s1_cells: 160,
            sample_stride_cells: 16,
            bbox_xz: [570, 600, 1024, 1010],
            build_permille: 1000,
            reserved_mask: 0,
            trench_depth: 0,
            has_roof: false,
            samples: xs
                .iter()
                .map(|&x| {
                    if edge == 2 {
                        ([760 + x, 32, 680 + sign * x], [-707 * sign, 0, 707])
                    } else {
                        ([x, 32, 680], [0, 0, 1000])
                    }
                })
                .collect(),
        };
        // Mimic the short remainder at the end of the bridge approach.
        pr.sections.push(sec(
            5,
            0,
            &[600, 616, 632, 648, 664, 680, 696, 712, 728, 740],
        ));
        pr.sections.push(sec(8, 0, &[740, 756, 760]));
        pr.sections.push(sec(14, 1, &[760, 776, 792, 808, 824]));
        let mut fork = sec(17, 2, &[0, 11, 22, 33, 45, 56]);
        if reversed {
            fork.samples.reverse();
            for (_, r) in &mut fork.samples {
                *r = r.map(|w| -w);
            }
        }
        pr.sections.push(fork);
        pr
    }

    #[test]
    fn rounded_turnout_conserves_gauge_in_both_orientations() {
        for sign in [-1, 1] {
            for reversed in [false, true] {
                let mut pr = fixture(sign, reversed);
                pr.sections.reverse();
                let t = plan(&pr, 40.)[&17];
                let rail_count = (0..5).filter(|&i| t.replaces(i, 5)).count();
                assert_eq!(rail_count, 3);
                assert!(t.replaces(if reversed { 4 } else { 0 }, 5));
                let (a, ra) = t.frames[0];
                let (b, rb) = t.frames[SPANS];
                assert_eq!(ra, Vec3::Z);
                assert_eq!(a.z, 680.);
                assert_eq!(b, Vec3::new(793., 32., 680. + 33. * sign as f32));
                let expected = Vec3::new(-(sign as f32), 0., 1.).normalize();
                assert!(rb.distance(expected) < 1e-5);
                let mut steel = RawTriBuf::default();
                for d in [-50., -30., -10., 10., 30., 50.] {
                    t.draw(&mut steel, d, [1.; 4]);
                    for f in t.frames.windows(2) {
                        let p = f[0].0 + f[0].1 * d;
                        let q = f[1].0 + f[1].1 * d;
                        assert!((q - p).dot(f[1].0 - f[0].0) > 0.);
                    }
                }
                assert_eq!(steel.positions.len(), 6 * SPANS * 16);
                for tri in steel.indices.chunks_exact(3) {
                    let p = |i: u32| Vec3::from_array(steel.positions[i as usize]);
                    let n = Vec3::from_array(steel.normals[tri[0] as usize]);
                    assert!((p(tri[1]) - p(tri[0])).cross(p(tri[2]) - p(tri[0])).dot(n) > 0.);
                }
            }
        }
    }

    #[test]
    fn turnout_needs_real_level_support_and_matching_width() {
        let mut pr = fixture(1, false);
        assert!(plan(&pr, 40.).contains_key(&17));
        pr.sections[0].state = SectionState::Broken;
        assert!(plan(&pr, 40.).is_empty());
        pr.sections[0].state = SectionState::Operational;
        pr.sections[3].lanes = 2;
        assert!(plan(&pr, 40.).is_empty());
        pr.sections[3].lanes = 3;
        pr.sections[3].samples[2].0[1] += 1;
        assert!(plan(&pr, 40.).is_empty());
        pr.sections[3].samples[2].0[1] -= 1;
        pr.sections[3].build_permille = 980;
        assert!(plan(&pr, 40.).is_empty());
    }
}
