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
    curve: TrackCurve,
    sections: usize,
    available: bool,
}

#[derive(Clone, Debug, Default)]
pub(super) struct PlanningGraph {
    nodes: Vec<Junction>,
    tangents: Vec<Axis>,
    lines: Vec<Straight>,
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
            if e.curves.len() != 1
                || !matches!(e.curves[0], TrackCurve::Line { .. })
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
            g.lines.push(Straight {
                edge,
                allied: e.allied,
                curve: e.curves[0],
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
    blocked: bool,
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
}

fn dot(a: Axis, b: Axis) -> Fx {
    a[0].mul(b[0]).add(a[1].mul(b[1])).add(a[2].mul(b[2]))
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
        // Projection in XZ, then the analytic grade at u. Snap to the nearest
        // world cell so the node and ALL three physical legs share an endpoint.
        let mut best = None;
        for l in self.lines.iter().filter(|l| l.allied == allied) {
            let TrackCurve::Line { start, end, .. } = l.curve else {
                continue;
            };
            if [0, 2].iter().any(|&i| {
                p[i] < start[i].min(end[i]).to_int_trunc() - 24
                    || p[i] > start[i].max(end[i]).to_int_trunc() + 25
            }) {
                continue;
            }
            let a = start.map(Fx::to_int_trunc);
            let b = end.map(Fx::to_int_trunc);
            let dx = b[0] - a[0];
            let dz = b[2] - a[2];
            let den = i64::from(dx).pow(2) + i64::from(dz).pow(2);
            let num =
                i64::from(dx) * i64::from(p[0] - a[0]) + i64::from(dz) * i64::from(p[2] - a[2]);
            if num <= 0 || num >= den {
                continue;
            }
            let u = Fx(((i128::from(num) << 32) / i128::from(den)) as i64);
            let (pos, _) = fx::rail::eval_curve(&l.curve, u);
            let q = pos.map(|f| f.add(Fx::from_ratio(1, 2)).to_int_trunc());
            let d = i64::from(q[0] - p[0]).pow(2) + i64::from(q[2] - p[2]).pow(2);
            if d >= closest || (q[1] - p[1]).abs() > 12 {
                continue;
            }
            closest = d;
            best = Some((l, q));
        }
        if let Some((line, q)) = best {
            if let TrackCurve::Line {
                start,
                end,
                smooth_grade,
            } = line.curve
            {
                let middle = q.map(Fx::from_int);
                let half = |start, end| {
                    bake_chain(
                        &[TrackCurve::Line {
                            start,
                            end,
                            smooth_grade,
                        }],
                        Fx::from_int(CHORD_STEP_CELLS),
                    )
                };
                let (la, a) = half(start, middle);
                let (lb, b) = half(middle, end);
                let limit = Fx::from_ratio(tuning.max_grade_permille as i32, 1000);
                let blocked = !line.available
                    || la.min(lb) < Fx::from_int(32)
                    || a.iter().chain(&b).any(|c| c.tangent[1].abs() > limit);
                if let Some(cs) = a.last() {
                    let len = tuning.section_len_cells.max(16);
                    let need = track_sections(la, len).len() + track_sections(lb, len).len();
                    ep.pos = q;
                    ep.cut = Some(Cut {
                        edge: line.edge,
                        at: ChordSample { pos: middle, ..*cs },
                        extra: need.saturating_sub(line.sections),
                        blocked,
                    });
                }
            }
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
        let track = track_geometry(size, t, &points, lanes).map_err(Geometry)?;
        let lut = &track.samples;
        let cuts = ends.iter().filter_map(|e| e.cut);
        let nodes = ends.iter().filter(|e| e.existing.is_none()).count();
        let count = track_sections(track.length, t.section_len_cells).len();
        // Stock bridge sleepers reach 16 cells to either side of every
        // centreline. Charts can keep older clipped prebuilt track. New
        // construction must fit even along the outside of a fillet.
        let reach = Fx::from_int(16)
            .add(lane_center_offset(lanes, 1, 0, Fx::from_int(t.lane_pitch_cells)).abs());
        let clipped = !prebuilt
            && lut.iter().any(|c| {
                [0, 2].into_iter().any(|axis| {
                    let span = c.right[axis].abs().mul(reach);
                    c.pos[axis] < span || c.pos[axis].add(span) >= Fx::from_int(size[axis] as i32)
                })
            });
        let issue = if clipped {
            Some(Geometry(TrackFault::Bounds))
        } else if cuts.clone().any(|c| c.blocked) {
            Some(Unavailable)
        } else if self.overlaps(ends[0], lut[0].tangent) {
            Some(StartOverlap)
        } else if self.overlaps(ends[1], lut[lut.len() - 1].tangent.map(Fx::neg)) {
            Some(EndOverlap)
        } else if matches!((ends[0].cut,ends[1].cut),(Some(a),Some(b)) if a.edge==b.edge) {
            // Do not apply a second split using a stale ID on the same host.
            Some(Unavailable)
        } else if self.nodes.len() + nodes > t.max_nodes {
            Some(NodeLimit)
        } else if self.edges + 1 + cuts.clone().count() > t.max_edges {
            Some(EdgeLimit)
        } else if self.sections + count + cuts.map(|c| c.extra).sum::<usize>() > t.max_sections {
            Some(SectionLimit)
        } else if !check_track_headroom_clear(
            size,
            t,
            lut,
            track.length,
            lanes,
            prebuilt,
            |x, y, z| world.solid(x, y, z),
        ) {
            Some(Headroom)
        } else {
            None
        };
        Ok(Plan { track, ends, issue })
    }
}

impl BlastRange {
    pub fn rail_preview(&self, waypoints: &[[i32; 3]], lanes: u8) -> RailPreview {
        use RailPlanIssue::*;
        let reject = |reason| RailPreview {
            issue: Some(reason),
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
        }
    }
}
