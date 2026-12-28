//! Read-only construction planning. No trains, ledger or voxel data cross the
//! frame boundary here. The worker re-plans against its own live graph.
use super::super::{battle, BlastRange};
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RailPlanIssue {
    Geometry(TrackFault),
    Headroom,
    StartOverlap,
    EndOverlap,
    NodeLimit,
    EdgeLimit,
    SectionLimit,
    Unavailable,
    BattleEnded,
}

impl RailPlanIssue {
    pub(super) fn message(self) -> &'static str {
        match self {
            Self::Geometry(f) => f.message(),
            Self::Headroom => "track headroom obstructed — excavate trench or tunnel first",
            Self::StartOverlap => "track overlaps existing branch at start junction",
            Self::EndOverlap => "track overlaps existing branch at end junction",
            Self::NodeLimit => "node capacity reached",
            Self::EdgeLimit => "edge capacity reached",
            Self::SectionLimit => "section capacity reached",
            Self::Unavailable => "junction requires a free, intact straight section",
            Self::BattleEnded => "battle ended",
        }
    }
}

#[derive(Debug, Default)]
pub struct RailPreview {
    pub samples: Vec<ChordSample>,
    pub cost_iu: u64,
    pub bridge: bool,
    pub issue: Option<RailPlanIssue>,
    pub issue_at: Option<[i32; 3]>,
}

type Point = [i32; 3];
type Axis = [Fx; 3];

#[derive(Clone, Debug)]
struct Junction {
    id: u16,
    pos: Point,
    allied: bool,
    legs: std::ops::Range<usize>,
}

#[derive(Clone, Debug)]
struct Straight {
    edge: u16,
    allied: bool,
    parts: std::ops::Range<usize>,
    sections: usize,
    available: bool,
}

#[derive(Clone, Debug, Default)]
pub(super) struct PlanningGraph {
    nodes: Vec<Junction>,
    tangents: Vec<Axis>,
    lines: Vec<Straight>,
    curves: Vec<TrackCurve>,
    edges: usize,
    sections: usize,
}

impl RailNetwork {
    pub(super) fn planning_graph(&self) -> PlanningGraph {
        let mut g = PlanningGraph {
            sections: self.sections.iter().flatten().count(),
            ..PlanningGraph::default()
        };
        for (id, node) in self.nodes.iter().enumerate() {
            let Some(n) = node else { continue };
            let id = id as u16;
            let begin = g.tangents.len();
            for &eid in &n.edges {
                let Some(Some(e)) = self.edges.get(usize::from(eid)) else {
                    continue;
                };
                let Some(lut) = self.chord_luts.get(&eid) else {
                    continue;
                };
                if e.a == id {
                    if let Some(s) = lut.first() {
                        g.tangents.push(s.tangent)
                    }
                } else if e.b == id {
                    if let Some(s) = lut.last() {
                        g.tangents.push(s.tangent.map(Fx::neg))
                    }
                }
            }
            g.nodes.push(Junction {
                id,
                pos: n.pos,
                allied: n.allied,
                legs: begin..g.tangents.len(),
            });
        }
        let mut used = BTreeSet::new();
        for t in self
            .trains
            .iter()
            .flatten()
            .filter(|t| !matches!(t.state, TrainState::DerailSettled))
        {
            used.insert(t.edge);
            used.extend(t.trail.iter().map(|x| x.0));
            used.extend(t.route.iter().map(|x| x.edge));
            used.extend(t.schedule.iter().map(|x| x.edge));
        }
        for (id, e) in self.edges.iter().enumerate() {
            let Some(e) = e else { continue };
            g.edges += 1;
            if !e
                .curves
                .iter()
                .any(|c| matches!(c, TrackCurve::Line { .. }))
                || e.total_len < Fx::from_int(72)
            {
                continue;
            }
            let edge = id as u16;
            // Splitting used to rebuild damaged or flooded sections as healthy.
            // A split is allowed only on a complete and unreserved host.
            let available = e.dynamic_span_idx.is_none()
                && !used.contains(&edge)
                && e.sections.iter().all(|&sid| {
                    self.sections
                        .get(sid as usize)
                        .and_then(Option::as_ref)
                        .is_some_and(|s| s.state == SectionState::Operational)
                });
            let first = g.curves.len();
            g.curves.extend_from_slice(&e.curves);
            g.lines.push(Straight {
                edge,
                allied: e.allied,
                parts: first..g.curves.len(),
                sections: e.sections.len(),
                available,
            });
        }
        g
    }
}

#[derive(Clone, Copy)]
pub(super) struct Cut {
    pub edge: u16,
    pub at: ChordSample,
    extra: usize,
    pub part: usize,
    pub u: Fx,
    issue: Option<RailPlanIssue>,
}

#[derive(Clone, Copy)]
pub(super) struct Endpoint {
    pub pos: Point,
    pub existing: Option<u16>,
    pub cut: Option<Cut>,
}

pub(super) struct Plan {
    pub track: TrackGeometry,
    pub ends: [Endpoint; 2],
    pub issue: Option<RailPlanIssue>,
    pub issue_at: Option<[i32; 3]>,
}

fn dot(a: Axis, b: Axis) -> Fx {
    a[0].mul(b[0]).add(a[1].mul(b[1])).add(a[2].mul(b[2]))
}

/// Reuse every untouched interval, including its circular fillets. The two
/// new endpoints meet at an integer simulation cell. Sampling a grade in
/// its original parameter avoids introducing a second S-curve on either
/// side of the switch. Spread the sub-cell correction over the whole leg.
pub(super) fn split_curves(
    chain: &[TrackCurve],
    part: usize,
    u: Fx,
    at: Axis,
) -> Option<[Vec<TrackCurve>; 2]> {
    let curve = chain.get(part)?;
    let TrackCurve::Line {
        start,
        end,
        smooth_grade,
    } = *curve
    else {
        return None;
    };
    let (on, _) = fx::rail::eval_curve(curve, u);
    let mut left = chain[..part].to_vec();
    let mut right = Vec::new();
    let bend = smooth_grade && start[1] != end[1];
    let half = |out: &mut Vec<TrackCurve>, a: Axis, b: Axis, before: bool| {
        if a == b {
            return;
        }
        let mut last = a;
        // Bound chord error on long ramps while retaining exact planar lines.
        let pieces = if bend {
            (end[1].sub(start[1]).abs().to_int_trunc() / 5 + 5).clamp(5, 24)
        } else {
            1
        };
        for k in 1..=pieces {
            let next = if k == pieces {
                b
            } else {
                let f = Fx::from_ratio(k, pieces);
                let t = if before {
                    u.mul(f)
                } else {
                    u.add(Fx::ONE.sub(u).mul(f))
                };
                let (point, _) = fx::rail::eval_curve(curve, t);
                let weight = if before { f } else { Fx::ONE.sub(f) };
                std::array::from_fn(|dim| point[dim].add(at[dim].sub(on[dim]).mul(weight)))
            };
            if last != next {
                out.push(TrackCurve::Line {
                    start: last,
                    end: next,
                    smooth_grade: false,
                });
            }
            last = next;
        }
    };
    half(&mut left, start, at, true);
    half(&mut right, at, end, false);
    right.extend_from_slice(&chain[part + 1..]);
    // The snapshot decoder accepts at most 256 curves per edge.
    (left.len() <= 256 && right.len() <= 256 && !left.is_empty() && !right.is_empty())
        .then_some([left, right])
}

impl PlanningGraph {
    fn endpoint(&self, p: Point, allied: bool, tuning: &RailTuning) -> Endpoint {
        let mut ep = Endpoint {
            pos: p,
            existing: None,
            cut: None,
        };
        let mut closest = 24i64.pow(2) + 1;
        for n in self.nodes.iter().filter(|n| n.allied == allied) {
            let d = (0..3)
                .map(|i| (i64::from(p[i]) - i64::from(n.pos[i])).pow(2))
                .sum::<i64>();
            if d < closest {
                ep.pos = n.pos;
                ep.existing = Some(n.id);
                closest = d;
            }
        }
        if ep.existing.is_some() {
            return ep;
        }
        // Check only line intervals. A tangent on an arc or a crossing at
        // a different height is not necessarily a connected switch.
        let mut best = None;
        for line in self.lines.iter().filter(|l| l.allied == allied) {
            let chain = &self.curves[line.parts.clone()];
            for (index, curve) in chain.iter().enumerate() {
                let TrackCurve::Line { start, end, .. } = *curve else {
                    continue;
                };
                if [0, 2].iter().any(|&i| {
                    p[i] < start[i].min(end[i]).to_int_trunc() - 24
                        || p[i] > start[i].max(end[i]).to_int_trunc() + 25
                }) {
                    continue;
                }
                // Preserve the sub-cell endpoints of fillets in the projection.
                let delta = |i: usize| i128::from(end[i].sub(start[i]).0 >> 22);
                let point = |i: usize| i128::from(Fx::from_int(p[i]).sub(start[i]).0 >> 22);
                let (dx, dz) = (delta(0), delta(2));
                let den = dx * dx + dz * dz;
                let num = dx * point(0) + dz * point(2);
                if den == 0 || num < 0 || num > den {
                    continue;
                }
                let u = Fx(((num << 32) / den) as i64);
                let (pos, _) = fx::rail::eval_curve(curve, u);
                let q = pos.map(|v| v.add(Fx::from_ratio(1, 2)).to_int_trunc());
                let d = i64::from(q[0] - p[0]).pow(2) + i64::from(q[2] - p[2]).pow(2);
                if d >= closest || (q[1] - p[1]).abs() > 12 {
                    continue;
                }
                closest = d;
                best = Some((line, index, u, q));
            }
        }
        if let Some((line, part, u, q)) = best {
            let middle = q.map(Fx::from_int);
            let curves = &self.curves[line.parts.clone()];
            let mut cut = Cut {
                edge: line.edge,
                part,
                u,
                at: fx::rail::frame_from_tangent(middle, [Fx::ONE, Fx::ZERO, Fx::ZERO]),
                extra: 0,
                issue: Some(RailPlanIssue::Unavailable),
            };
            if let Some([left, right]) = split_curves(curves, part, u, middle) {
                let step = Fx::from_int(CHORD_STEP_CELLS);
                let (la, a) = bake_chain(&left, step);
                let (lb, b) = bake_chain(&right, step);
                let limit = Fx::from_ratio(tuning.max_grade_permille as i32, 1000);
                let issue = if !line.available || la.min(lb) < Fx::from_int(32) {
                    Some(RailPlanIssue::Unavailable)
                } else if a.iter().chain(&b).any(|c| c.tangent[1].abs() > limit) {
                    Some(RailPlanIssue::Geometry(TrackFault::Grade))
                } else {
                    None
                };
                if let Some(cs) = a.last() {
                    let len = tuning.section_len_cells.max(16);
                    let need = track_sections(la, len).len() + track_sections(lb, len).len();
                    cut.at = ChordSample { pos: middle, ..*cs };
                    cut.extra = need.saturating_sub(line.sections);
                    cut.issue = issue;
                }
            }
            ep.pos = q;
            ep.cut = Some(cut);
        }
        ep
    }

    fn overlaps(&self, e: Endpoint, tan: Axis) -> bool {
        let min = Fx::from_ratio(965, 1000);
        if let Some(cut) = e.cut {
            return dot(tan, cut.at.tangent).abs() > min;
        }
        e.existing
            .and_then(|id| self.nodes.iter().find(|n| n.id == id))
            .is_some_and(|n| {
                self.tangents[n.legs.clone()]
                    .iter()
                    .any(|&t| dot(t, tan) > min)
            })
    }

    pub(super) fn plan(
        &self,
        world: &World,
        t: &RailTuning,
        raw: &[Point],
        lanes: u8,
        allied: bool,
        prebuilt: bool,
    ) -> Result<Plan, RailPlanIssue> {
        use RailPlanIssue::*;
        let size = [world.nx, world.ny, world.nz];
        validate_points(size, t, raw, lanes).map_err(Geometry)?;
        let mut points = raw.to_vec();
        let last = points.len() - 1;
        let ends = [
            self.endpoint(raw[0], allied, t),
            self.endpoint(raw[last], allied, t),
        ];
        points[0] = ends[0].pos;
        points[last] = ends[1].pos;
        let track = measure_track(size, t, &points, lanes).map_err(Geometry)?;
        let lut = &track.samples;
        let cuts = ends.iter().filter_map(|e| e.cut);
        let nodes = ends.iter().filter(|e| e.existing.is_none()).count();
        let count = track_sections(track.length, t.section_len_cells).len();
        // Stock bridge sleepers reach 16 cells to either side of every
        // centreline. Charts can keep older clipped prebuilt track. New
        // construction must fit even along the outside of a fillet.
        let reach = Fx::from_int(16)
            .add(lane_center_offset(lanes, 1, 0, Fx::from_int(t.lane_pitch_cells)).abs());
        let clipped = (!prebuilt)
            .then(|| {
                lut.iter().find(|c| {
                    [0, 2].into_iter().any(|axis| {
                        let span = c.right[axis].abs().mul(reach);
                        c.pos[axis] < span
                            || c.pos[axis].add(span) >= Fx::from_int(size[axis] as i32)
                    })
                })
            })
            .flatten();
        let mut issue_at = None;
        let issue = if let Some(steep) = steep_point(&track, t) {
            issue_at = Some(steep);
            Some(Geometry(TrackFault::Grade))
        } else if let Some(outside) = clipped {
            issue_at = Some(outside.pos.map(Fx::to_int_trunc));
            Some(Geometry(TrackFault::Bounds))
        } else if let Some((why, at)) = ends
            .iter()
            .find_map(|end| end.cut.and_then(|c| c.issue).map(|why| (why, end.pos)))
        {
            issue_at = Some(at);
            Some(why)
        } else if self.overlaps(ends[0], lut[0].tangent) {
            issue_at = Some(ends[0].pos);
            Some(StartOverlap)
        } else if self.overlaps(ends[1], lut[lut.len() - 1].tangent.map(Fx::neg)) {
            issue_at = Some(ends[1].pos);
            Some(EndOverlap)
        } else if matches!((ends[0].cut,ends[1].cut),(Some(a),Some(b)) if a.edge==b.edge) {
            // Do not apply a second split using a stale ID on the same host.
            issue_at = Some(ends[1].pos);
            Some(Unavailable)
        } else if self.nodes.len() + nodes > t.max_nodes {
            Some(NodeLimit)
        } else if self.edges + 1 + cuts.clone().count() > t.max_edges {
            Some(EdgeLimit)
        } else if self.sections + count + cuts.map(|c| c.extra).sum::<usize>() > t.max_sections {
            Some(SectionLimit)
        } else {
            let (clear, at) =
                checked_headroom(size, t, lut, track.length, lanes, prebuilt, |x, y, z| {
                    world.solid(x, y, z)
                });
            issue_at = at;
            (!clear).then_some(Headroom)
        };
        Ok(Plan {
            track,
            ends,
            issue,
            issue_at,
        })
    }
}

impl BlastRange {
    pub fn rail_preview(&self, waypoints: &[[i32; 3]], lanes: u8) -> RailPreview {
        use RailPlanIssue::*;
        let reject = |reason| RailPreview {
            issue: Some(reason),
            issue_at: match reason {
                Geometry(TrackFault::Radius) if waypoints.len() == 3 => Some(waypoints[1]),
                Geometry(TrackFault::TooShort | TrackFault::Loop) => waypoints.last().copied(),
                Geometry(TrackFault::Bounds) => waypoints
                    .iter()
                    .copied()
                    .find(|&p| !track_point_inside(self.size, p)),
                _ => None,
            },
            ..Default::default()
        };
        if self.battle_mode()
            && matches!(
                self.battle.phase,
                battle::Phase::Victory | battle::Phase::Defeat
            )
        {
            return reject(BattleEnded);
        }
        if !(2..=3).contains(&waypoints.len()) {
            return reject(Geometry(TrackFault::MissingPoints));
        }
        let tuning = self.rail_tuning();
        let local;
        let graph = if let Some(net) = &self.rails {
            local = net.planning_graph();
            &local
        } else if let Some(frame) = &self.published_rail {
            &frame.planning
        } else {
            local = PlanningGraph::default();
            &local
        };
        let plan = match graph.plan(&self.world, tuning, waypoints, lanes, true, false) {
            Ok(plan) => plan,
            Err(issue) => return reject(issue),
        };
        let (cost_iu, bridge) = quote_track(
            tuning,
            lanes,
            &plan.track.samples,
            plan.track.length,
            |x, y, z| rail_support_y(&self.world, tuning, x, y, z),
        );
        RailPreview {
            samples: plan.track.samples,
            cost_iu,
            bridge,
            issue: plan.issue,
            issue_at: plan.issue_at,
        }
    }
}

#[cfg(test)]
#[test]
fn rail_preview_grades_keep_the_parent_ramp_on_both_sides_of_a_switch() {
    let a = [80, 16, 128].map(Fx::from_int);
    let b = [1080, 68, 128].map(Fx::from_int);
    let line = TrackCurve::Line {
        start: a,
        end: b,
        smooth_grade: true,
    };
    let split = [330, 24, 128].map(Fx::from_int);
    let [l, r] = split_curves(&[line], 0, Fx::from_ratio(1, 4), split).unwrap();
    let mut legs = Vec::from(l.as_slice());
    legs.extend_from_slice(&r);
    let step = Fx::from_int(CHORD_STEP_CELLS);
    let allowed = Fx::from_ratio(80, 1000);
    let steep = TrackCurve::Line {
        start: split,
        end: b,
        smooth_grade: true,
    };
    assert!(bake_chain(&[steep], step)
        .1
        .iter()
        .any(|v| v.tangent[1] > allowed));
    assert_eq!(bake_chain(&l, step).1.last().unwrap().pos, split);
    assert_eq!(bake_chain(&r, step).1[0].pos, split);
    for s in bake_chain(&legs, step).1 {
        let u = s.pos[0].sub(a[0]).div(Fx::from_int(1000));
        let (ideal, _) = fx::rail::eval_curve(&line, u);
        assert!(s.pos[1].sub(ideal[1]).abs() < Fx::from_ratio(1, 2));
        assert!(s.tangent[1].abs() <= allowed);
    }
}
