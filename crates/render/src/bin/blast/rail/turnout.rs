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

// A fixed amber locator and a directional inlay. These markers describe the
// manual switch position only. Block colours remain reserved for track status.
pub(super) const SWITCH_COLOR: [f32; 4] = [2.35, 1.4, 0.19, 1.];

/// Sample the outgoing centreline beyond the rounded blades (3 x 16 dm).
/// A short last section often ends at the node. Work in edge arc coordinates
/// so the arrow can fall on the preceding section, in either edge direction.
fn arrow_frame(
    node: &sim_core::blast::rail::PublishedRailNode,
    sections: &[&PublishedRailSection],
) -> Option<(Vec3, Vec3, f32)> {
    let first = sections.iter().min_by_key(|s| s.s0_cells)?;
    let last = sections.iter().max_by_key(|s| s.s1_cells)?;
    let at_start = first.samples.first()?.0 == node.pos;
    let at_end = last.samples.last()?.0 == node.pos;
    if at_start == at_end || first.s0_cells != 0 || last.s1_cells <= 0 {
        return None;
    }
    let length = last.s1_cells as f32;
    // Adjacent junctions can both select the same short edge. Keep their
    // arrows on opposite sides of the midpoint, even when they face each other.
    let reach = (length / 3.).min(72.);
    let at = if at_end { length - reach } else { reach };
    let section = sections.iter().find(|s| {
        s.s0_cells as f32 <= at && at < s.s1_cells as f32
    })?;
    if section.allied != node.allied || !section.state.passable() || section.has_roof
        || section.build_permille != 1000 || section.sample_stride_cells <= 0
    {
        return None;
    }
    let stride = section.sample_stride_cells as f32;
    let local = at - section.s0_cells as f32;
    let i = (local / stride) as usize;
    let start = i as f32 * stride;
    let span = stride.min((section.s1_cells - section.s0_cells) as f32 - start);
    let a = Vec3::from_array(section.samples.get(i)?.0.map(|v| v as f32));
    let b = Vec3::from_array(section.samples.get(i + 1)?.0.map(|v| v as f32));
    let direction = if at_end { a - b } else { b - a };
    if span <= 0. || direction.with_y(0.).length_squared() < 0.01 {
        return None;
    }
    let scale = (length / 120.).min(1.);
    Some((a.lerp(b, (local - start) / span), direction.normalize(), scale))
}

fn arrow(signals: &mut RawTriBuf, centre: Vec3, forward: Vec3, scale: f32) {
    let right = forward.cross(Vec3::Y).normalize();
    let up = right.cross(forward);
    let face = centre + Vec3::Y * (DECK_LIFT + SLEEPER_H + RAIL_HEAD_H + 1.2);
    let point = |(x, z): (f32, f32)| face + (forward * x + right * z) * scale;
    // A raised, filled arrow with a dark border stays
    // legible across concrete, polished heads and strong sunlight alike.
    let outer = [
        (-18., -5.), (-18., 5.), (-1., 5.), (-1., 13.),
        (18., 1.), (18., -1.), (-1., -13.), (-1., -5.),
    ].map(point);
    let inner = [
        (-16., -3.), (-16., 3.), (1., 3.), (1., 9.5),
        (15., 0.5), (15., -0.5), (1., -9.5), (1., -3.),
    ].map(point);
    let rim = [0.039, 0.041, 0.052, 1.];
    for i in 0..8 {
        let j = (i + 1) % 8;
        let a = outer[i];
        let b = outer[j];
        signals.push_quad([a, b, inner[j], inner[i]], up, rim);
        let lift = up * 0.8;
        signals.push_quad([a - lift, b - lift, b, a], (b - a).cross(up), rim);
    }
    for ids in [[0usize, 1, 2, 7], [3, 4, 5, 6]] {
        signals.push_quad(ids.map(|i| inner[i]), up, SWITCH_COLOR);
    }
}

pub(super) fn draw_switch_arrows(pr: &PublishedRail, signals: &mut RawTriBuf) {
    let mut runs = BTreeMap::new();
    for node in &pr.rail_nodes {
        if let Some(id) = node.switch_edge {
            runs.entry(id).or_insert_with(Vec::new);
        }
    }
    if runs.is_empty() {
        return;
    }
    for section in &pr.sections {
        if let Some(parts) = runs.get_mut(&section.edge) {
            parts.push(section);
        }
    }
    for node in &pr.rail_nodes {
        let Some(id) = node.switch_edge else { continue };
        if let Some((centre, direction, scale)) = arrow_frame(node, &runs[&id]) {
            arrow(signals, centre, direction, scale);
        }
    }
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
            switch_edge: Some(0),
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
    fn rail_switch_arrows_follow_real_slots_after_demolition_and_on_replica() {
        let mut layout = modding::range::RangeLayout::from_ron(
            include_str!("../../../../../../data/range-cover.ron"),
        ).unwrap();
        layout.size = [768, 128, 768];
        layout.ground_level = 16;
        layout.units.clear();
        layout.blocks.clear();
        layout.shields.clear();
        layout.course = None;
        layout.clear_min = [16; 2];
        layout.clear_max = [752; 2];
        let hub = [384, 16, 384];
        layout.rails = [
            [[128, 16, 384], hub], [hub, [640, 16, 384]],
            [hub, [384, 16, 640]], [[384, 16, 128], hub],
        ].map(|ends| modding::rail::RangeRailLine {
            waypoints: ends.to_vec(), lanes: 1, allied: true, prebuilt: true,
        }).to_vec();
        let mut sim = BlastRange::with_layout(config(false, false), layout).unwrap();
        let publish = |s: &BlastRange| s.rails.as_ref().unwrap().publish(&s.matter.economy.ledger);
        let node = publish(&sim).rail_nodes.iter().find(|n| n.pos == hub).unwrap().id;
        let check = |pr: &PublishedRail, selected: u16, expected: Vec3| {
            let n = pr.rail_nodes.iter().find(|n| n.id == node).unwrap();
            assert_eq!(n.switch_edge, Some(selected));
            let parts: Vec<_> = pr.sections.iter().filter(|s| s.edge == selected).collect();
            let (centre, dir, _) = arrow_frame(n, &parts).unwrap();
            let origin = Vec3::from_array(hub.map(|x| x as f32));
            assert!(dir.dot(expected) > 0.999);
            assert!((centre - origin - expected * 72.).length() < 1.);
            let mut buf = RawTriBuf::default();
            draw_switch_arrows(pr, &mut buf);
            super::super::tests::assert_strictly_outward_winding(&buf, "manual switch");
            assert!(buf.positions.iter().all(|&p| (Vec3::from_array(p) - origin).dot(expected) > 50.));
        };
        assert!(sim.rails.as_mut().unwrap().toggle_switch(node, Some(0)));
        let a = rail_signature_live(&sim).unwrap();
        check(&publish(&sim), 0, Vec3::NEG_X);
        assert!(sim.rails.as_mut().unwrap().toggle_switch(node, Some(2)));
        let b = rail_signature_live(&sim).unwrap();
        assert_eq!(a.0, b.0);
        assert_ne!(a.1, b.1);
        let mut pr = publish(&sim);
        pr.sections.reverse();
        check(&pr, 2, Vec3::Z);
        pr.sections.retain(|s| s.edge != 2);
        let mut missing = RawTriBuf::default();
        draw_switch_arrows(&pr, &mut missing);
        assert!(missing.is_empty(), "missing edge must not select a neighbour");

        // Removing slot zero shifts the remaining IDs. Slot 2 now means edge 3.
        assert!(sim.rails.as_mut().unwrap().demolish_edge(0, true, &mut []));
        check(&publish(&sim), 3, Vec3::NEG_Z);
        // Dropping the active edge leaves just two tracks, hence no switch.
        let mut removed = sim.rails.as_ref().unwrap().clone();
        assert!(removed.demolish_edge(3, true, &mut []));
        let two = removed.publish(&sim.matter.economy.ledger);
        assert!(two.rail_nodes.iter().all(|n| n.switch_edge.is_none()));
        let mut gone = RawTriBuf::default();
        draw_switch_arrows(&two, &mut gone);
        assert!(gone.is_empty());

        sim.set_replica_mode(true);
        let replica = sim.published_rail.as_ref().unwrap();
        check(replica, 3, Vec3::NEG_Z);
    }

    #[test]
    fn rail_switch_arrows_clear_each_other_on_a_short_shared_grade() {
        let mut pr = fixture(1, false);
        let sec = pr.sections.iter_mut().find(|s| s.edge == 1).unwrap();
        sec.s1_cells = 64;
        for (i, (p, _)) in sec.samples.iter_mut().enumerate() {
            p[1] += i as i32;
        }
        let mut a = pr.rail_nodes[0].clone();
        a.switch_edge = Some(1);
        let mut b = a.clone();
        b.pos = sec.samples.last().unwrap().0;
        let parts = [&*sec];
        let (p, fwd, scale) = arrow_frame(&a, &parts).unwrap();
        let (q, back, _) = arrow_frame(&b, &parts).unwrap();
        assert!(fwd.y > 0. && back.y < 0.);
        assert!(p.x + 18. * scale < q.x - 18. * scale);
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
