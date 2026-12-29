//! A signal holds one owner for a lane, but after a longitudinal split
//! several consists occupy disjoint intervals on it. Use their actual
//! extents when shunting. This is a command-time query with no saved state.
use super::{Berth, Fx, MAX_RAIL_LANES, PublishedRail, PublishedTrain, RailEdge, RailNetwork, Train, TrainState};

#[derive(Clone, Copy)]
struct Footprint {
    edge: u16,
    lane: u8,
    width: u8,
    begin: Fx,
    end: Fx,
}

impl Footprint {
    fn new(edge: u16, lane: u8, width: u8, nose: Fx, dir: i8, length: Fx) -> Self {
        let back = if dir >= 0 {
            nose.sub(length)
        } else {
            nose.add(length)
        };
        Self {
            edge,
            lane,
            width,
            begin: nose.min(back),
            end: nose.max(back),
        }
    }

    fn covers(self, lane: usize) -> bool {
        (usize::from(self.lane)..usize::from(self.lane) + usize::from(self.width)).contains(&lane)
    }

    fn intersects(self, other: Self) -> bool {
        self.edge == other.edge
            && self.begin < other.end
            && other.begin < self.end
            && (self.covers(usize::from(other.lane)) || other.covers(usize::from(self.lane)))
    }
}

impl Train {
    /// The position of the last centre uses a truncated half length.
    /// Include the remaining half, also for an odd number of cells.
    pub(super) fn occupied_length(&self) -> Fx {
        self.cars.last().map_or(Fx::ZERO, |c| {
            c.offset_s
                .add(Fx::from_int(c.length_cells - c.length_cells / 2))
        })
    }

    fn on_track(&self) -> bool {
        !matches!(
            self.state,
            TrainState::Derailing | TrainState::DerailSettled
        )
    }
}

/// Keep lane placement and history together until all checks (and any
/// payment) succeed. Trail entries are stored oldest first.
pub(super) struct LanePlan {
    width: u8,
    pub(super) head: u8,
    trail: Vec<u8>,
}

impl LanePlan {
    pub(super) fn install(self, t: &mut Train) {
        debug_assert_eq!(self.trail.len(), t.trail.len());
        t.lanes = self.width;
        t.lane_offset = self.head;
        for (entry, lane) in t.trail.iter_mut().zip(self.trail) {
            entry.2 = lane;
        }
    }
}

/// Derived only for the read-only frame. Positions remain in Q32.32,
/// including on curved track where two truncations can change the gap.
#[derive(Clone, Debug)]
pub(super) struct Coupling {
    s: Fx,
    length: Fx,
    trail: Vec<(u16, i8, u8)>,
    ends: Option<[[Fx; 3]; 2]>,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Track {
    pub(super) allied: bool,
    pub(super) lanes: u8,
    pub(super) total_len: Fx,
    pub(super) lane_reservations: [Option<u16>; MAX_RAIL_LANES as usize],
}

impl From<&RailEdge> for Track {
    fn from(e: &RailEdge) -> Self {
        Self { allied: e.allied, lanes: e.lanes, total_len: e.total_len, lane_reservations: e.lane_reservations }
    }
}

impl RailNetwork {
    fn ends(&self, t: &Train) -> Option<[[Fx; 3]; 2]> {
        if !t.on_track() || t.vel != Fx::ZERO { return None; }
        Some([
            self.sample_car_point(t, Fx::ZERO)?.0.pos,
            self.sample_car_point(t, t.occupied_length())?.0.pos,
        ])
    }

    pub(super) fn publish_coupling(&self, t: &Train) -> Coupling {
        Coupling {
            s: t.s, length: t.occupied_length(), trail: t.trail.clone(), ends: self.ends(t),
        }
    }
}

/// UI can localize a refusal without interpreting command error strings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RailCouplingIssue {
    SameTrain, Lead, Rear, Hostile, CarLimit, Width, Distance, Level, Space, Tail, Selection,
}

impl RailCouplingIssue {
    pub(super) fn message(self) -> &'static str {
        match self {
            Self::SameTrain => "cannot couple train to itself",
            Self::Lead => "lead train must be stopped",
            Self::Rear => "rear train must be stopped",
            Self::Hostile => "cannot couple hostile trains",
            Self::CarLimit => "combined consist exceeds max cars",
            Self::Width => "combined consist wider than track",
            Self::Distance | Self::Level => "trains too far apart to couple",
            Self::Space => "no free lanes for coupled consist",
            Self::Tail | Self::Selection => "no compatible train",
        }
    }
}

/// Both views use the same lane solver. Keep moving occupants and
/// unoccupied route claims, even when neither can be selected for coupling.
#[derive(Clone, Copy)]
pub(crate) enum Traffic<'a> {
    Live(&'a RailNetwork),
    Replica(&'a PublishedRail),
}

#[derive(Clone, Copy)]
struct Run<'a> {
    id: u16,
    edge: u16,
    dir: i8,
    lane_offset: u8,
    lanes: u8,
    s: Fx,
    length: Fx,
    trail: &'a [(u16, i8, u8)],
}

impl<'a> From<&'a Train> for Run<'a> {
    fn from(t: &'a Train) -> Self {
        Self { id: t.id, edge: t.edge, dir: t.dir, lane_offset: t.lane_offset,
            lanes: t.lanes, s: t.s, length: t.occupied_length(), trail: &t.trail }
    }
}

impl<'a> From<&'a PublishedTrain> for Run<'a> {
    fn from(t: &'a PublishedTrain) -> Self {
        Self { id: t.id, edge: t.edge, dir: t.dir, lane_offset: t.lane_offset,
            lanes: t.lanes, s: t.coupling.s, length: t.coupling.length, trail: &t.coupling.trail }
    }
}

#[derive(Clone, Copy)]
struct Stopped<'a> {
    run: Run<'a>,
    allied: bool,
    cars: usize,
    first: usize,
    ends: [[Fx; 3]; 2],
}

impl<'a> Traffic<'a> {
    fn track(self, id: u16) -> Option<Track> {
        let i = usize::from(id);
        match self {
            Self::Live(n) => n.edges.get(i)?.as_ref().map(Track::from),
            Self::Replica(p) => *p.tracks.get(i)?,
        }
    }

    fn runs(self) -> impl Iterator<Item = Run<'a>> {
        let (live, replica) = match self {
            Self::Live(n) => (n.trains.as_slice(), &[][..]),
            Self::Replica(p) => (&[][..], p.trains.as_slice()),
        };
        live.iter().flatten().filter(|t| t.on_track()).map(Run::from)
            .chain(replica.iter().filter(|t| !matches!(t.state,
                TrainState::Derailing | TrainState::DerailSettled)).map(Run::from))
    }

    fn stopped(self, id: u16) -> Option<Stopped<'a>> {
        Some(match self {
            Self::Live(n) => {
                let t = n.trains.get(usize::from(id))?.as_ref()?;
                Stopped { run: t.into(), allied: t.allied, cars: t.cars.len(),
                    first: t.cars.first()?.unit_id, ends: n.ends(t)? }
            }
            Self::Replica(p) => {
                let t = &p.trains[p.trains.binary_search_by_key(&id, |t| t.id).ok()?];
                if !t.stopped || matches!(t.state, TrainState::Derailing | TrainState::DerailSettled) {
                    return None;
                }
                Stopped { run: t.into(), allied: t.allied, cars: t.car_units.len(),
                    first: *t.car_units.first()?, ends: t.coupling.ends? }
            }
        })
    }

    /// Signed distance from the last car to the rear nose. Walk every
    /// retained leg, including the other side of an exact junction.
    fn rank(
        self, a: Stopped<'_>, b: Stopped<'_>, explicit: bool,
    ) -> Result<(u8, i128), RailCouplingIssue> {
        let lead = a.run;
        let rear = b.run;
        let mut travelled = Fx::ZERO;
        let mut shared = false;
        let mut best = None;
        let head = (lead.edge, lead.dir, lead.lane_offset);
        for (i, (edge, dir, lane)) in std::iter::once(head)
            .chain(lead.trail.iter().rev().copied()).enumerate()
        {
            let track = self.track(edge).ok_or(RailCouplingIssue::Space)?;
            let start = if i == 0 { lead.s } else if dir >= 0 { track.total_len } else { Fx::ZERO };
            let span = if dir >= 0 { start } else { track.total_len.sub(start) };
            if rear.edge == edge {
                shared = true;
                let ds = if dir >= 0 { start.sub(rear.s) } else { rear.s.sub(start) };
                let offset = travelled.add(ds);
                let behind = offset.sub(lead.length);
                let range = Fx::from_int(180);
                // Explicit shunts also allow neighbours beside the train's
                // head. A short chord on a folded edge never bypasses arc length.
                let distance = if explicit {
                    behind.abs().min(offset.abs())
                } else {
                    behind
                };
                if (explicit || rear.dir == dir) && distance >= Fx::ZERO && distance <= range {
                    let key = (lane.abs_diff(rear.lane_offset), i128::from(distance.0));
                    best = Some(best.map_or(key, |prev: (u8, i128)| prev.min(key)));
                }
            }
            travelled = travelled.add(span);
        }
        if shared || !explicit { return best.ok_or(RailCouplingIssue::Distance); }

        let [nose, tail] = a.ends;
        let point = b.ends[0];
        let clearance = Fx::from_int(self.tuning().clearance_height_cells);
        if tail[1].sub(point[1]).abs() >= clearance { return Err(RailCouplingIssue::Level); }
        let near = |p: [Fx; 3]| -> Option<i128> {
            let dx = i128::from(p[0].0) - i128::from(point[0].0);
            let dz = i128::from(p[2].0) - i128::from(point[2].0);
            let limit = i128::from(Fx::from_int(220).0);
            if dx.abs() > limit || dz.abs() > limit { return None; }
            let distance_sq = dx * dx + dz * dz;
            (distance_sq <= limit * limit).then_some(distance_sq)
        };
        // Keep explicit side-by-side shunts on level parallel tracks.
        // A lower nose alone can never lift a wagon onto an upper tail.
        let by_nose = if nose[1].sub(point[1]).abs() < clearance { near(nose) } else { None };
        let distance = near(tail).into_iter().chain(by_nose).min()
            .ok_or(RailCouplingIssue::Distance)?;
        // The lane delta of any through-path match is strictly smaller.
        // Squared horizontal distances only compete with other shunts.
        Ok((MAX_RAIL_LANES, distance))
    }

    fn tuning(self) -> &'a super::RailTuning {
        match self { Self::Live(n) => &n.tuning, Self::Replica(p) => &p.tuning }
    }

    fn plan(self, lead: Stopped<'_>, rear: Stopped<'_>) -> Option<LanePlan> {
        let width = lead.run.lanes.max(rear.run.lanes);
        let length = lead.run.length.add(Fx::from_int(self.tuning().coupler_gap_cells))
            .add(rear.run.length);
        self.joining_lanes(lead.run, width, length, rear.run.id)
    }

    pub(super) fn join(self, lead: u16, rear: u16) -> Result<LanePlan, RailCouplingIssue> {
        if lead == rear { return Err(RailCouplingIssue::SameTrain); }
        let lead = self.stopped(lead).ok_or(RailCouplingIssue::Lead)?;
        let rear = self.stopped(rear).ok_or(RailCouplingIssue::Rear)?;
        if lead.allied != rear.allied { return Err(RailCouplingIssue::Hostile); }
        if lead.cars + rear.cars > usize::from(self.tuning().max_cars_per_train) {
            return Err(RailCouplingIssue::CarLimit);
        }
        if lead.run.lanes.max(rear.run.lanes) > self.track(lead.run.edge).map_or(0, |e| e.lanes) {
            return Err(RailCouplingIssue::Width);
        }
        self.rank(lead, rear, true)?;
        self.plan(lead, rear).ok_or(RailCouplingIssue::Space)
    }

    pub(crate) fn can_join(self, lead: u16, rear: u16) -> bool {
        self.stopped(lead).is_some_and(|a| a.allied) && self.join(lead, rear).is_ok()
    }

    /// Empty selection means the shortcut. Never fall back to an unselected
    /// train when the player explicitly chose two or more consists.
    pub(crate) fn partner(
        self, lead: u16, selected: &[u16], eligible: impl Fn(usize) -> bool,
    ) -> Result<u16, RailCouplingIssue> {
        let a = self.stopped(lead).ok_or(RailCouplingIssue::Lead)?;
        if !a.allied { return Err(RailCouplingIssue::Hostile); }
        // With an explicit pair there is nothing to rank against. Use
        // the exact command preflight so the caller can explain refusal.
        if let &[rear] = selected {
            return self.join(lead, rear).map(|_| rear);
        }
        let explicit = !selected.is_empty();
        let mut choices = self.runs().filter_map(|r| {
            if r.id == lead || (explicit && !selected.contains(&r.id)) { return None; }
            let b = self.stopped(r.id)?;
            if !b.allied || a.cars + b.cars > usize::from(self.tuning().max_cars_per_train)
                || (!explicit && !eligible(b.first))
            {
                return None;
            }
            Some((self.rank(a, b, explicit).ok()?, r.id))
        }).collect::<Vec<_>>();
        choices.sort_unstable();
        choices.into_iter().find_map(|(_, id)| self.plan(a, self.stopped(id)?).map(|_| id))
            .ok_or(if explicit { RailCouplingIssue::Selection } else { RailCouplingIssue::Tail })
    }

    /// Follow the same signed path as sample_car_point. Never clamp newly
    /// added rolling stock to the origin of a track with too little room.
    fn footprints(&self, t: Run<'_>, length: Fx, mut visit: impl FnMut(Footprint)) -> bool {
        let mut left = length;
        let head = (t.edge, t.dir, t.lane_offset);
        for (i, (id, dir, lane)) in std::iter::once(head)
            .chain(t.trail.iter().rev().copied())
            .enumerate()
        {
            let Some(edge) = self.track(id) else {
                return false;
            };
            let nose = if i == 0 {
                t.s
            } else if dir >= 0 {
                edge.total_len
            } else {
                Fx::ZERO
            };
            let room = if dir >= 0 {
                nose
            } else {
                edge.total_len.sub(nose)
            };
            let used = left.min(room).max(Fx::ZERO);
            if i == 0 || used > Fx::ZERO {
                visit(Footprint::new(id, lane, t.lanes, nose, dir, used));
            }
            left = left.sub(used);
            if left <= Fx::ZERO {
                return true;
            }
        }
        false
    }

    fn admits_span(&self, proposed: Footprint, parties: [u16; 2]) -> bool {
        let Some(edge) = self.track(proposed.edge) else {
            return false;
        };
        let end = usize::from(proposed.lane) + usize::from(proposed.width);
        if proposed.begin < Fx::ZERO
            || proposed.end > edge.total_len
            || proposed.width == 0
            || end > usize::from(edge.lanes.min(MAX_RAIL_LANES))
        {
            return false;
        }

        // Preserve claims on the next edge of someone else's route. When
        // the owner really stands here, use its interval instead. Also test
        // the bodies that did not win the one-owner signal tie-break.
        let mut claims = edge.lane_reservations;
        for t in self.runs().filter(|t| !parties.contains(&t.id)) {
            let mut collision = false;
            self.footprints(t, t.length, |actual| {
                if actual.edge != proposed.edge {
                    return;
                }
                collision |= proposed.intersects(actual);
                for (i, owner) in claims.iter_mut().enumerate() {
                    if *owner == Some(t.id) && actual.covers(i) {
                        *owner = None;
                    }
                }
            });
            if collision {
                return false;
            }
        }
        claims[usize::from(proposed.lane)..end]
            .iter()
            .all(|id| id.is_none_or(|id| parties.contains(&id)))
    }

    /// Every widened window contains the lanes it occupied before the
    /// shunt. Two overlapping visits to the same edge cannot swap sides.
    /// Place the higher lane first, as far up as it fits. That maximises
    /// space for all lower neighbours, even when a loop crosses itself.
    fn joining_lanes(
        &self, t: Run<'_>, width: u8, length: Fx, rear: u16,
    ) -> Option<LanePlan> {
        let extra = width.checked_sub(t.lanes)?;
        let mut spans = Vec::new();
        if !self.footprints(t, length, |p| spans.push((spans.len(), p))) {
            return None;
        }
        let mut plan = LanePlan {
            width,
            head: t.lane_offset,
            trail: t.trail.iter().map(|&(_, _, lane)| lane).collect(),
        };
        // The last bogie can clear the switch before its lateral blend is
        // complete. The remaining path holds no block, but widening must
        // still fit the interpolated lanes without entering a claimed route.
        // Only the signal step retires this history when the blend finishes.
        let blend = (t.trail.len() + 1).checked_sub(spans.len())?;
        for (lane, &(id, _, old)) in plan.trail[..blend].iter_mut().zip(t.trail) {
            let edge = self.track(id)?;
            let first = old.saturating_sub(extra);
            let last = edge.lanes.min(MAX_RAIL_LANES).checked_sub(width)?.min(old);
            *lane = (first..=last).rev().find(|&off| {
                extra == 0 || edge.lane_reservations[usize::from(off)..usize::from(off + width)]
                    .iter().all(|id| id.is_none_or(|owner| owner == t.id || owner == rear))
            })?;
        }

        // Keep route order in the plan. Only the search order changes.
        if extra > 0 {
            spans.sort_unstable_by_key(|&(i, p)| (std::cmp::Reverse(p.lane), i));
        }
        for k in 0..spans.len() {
            let (index, span) = spans[k];
            let edge = self.track(span.edge)?;
            let first = span.lane.saturating_sub(extra);
            let last = edge.lanes.min(MAX_RAIL_LANES).checked_sub(width)?.min(span.lane);
            let lane = (first..=last).rev().find(|&lane| {
                let next = Footprint { lane, width, ..span };
                !spans[..k].iter().any(|&(_, p)| next.intersects(p))
                    && self.admits_span(next, [t.id, rear])
            })?;
            spans[k].1 = Footprint { lane, width, ..span };
            if index == 0 {
                plan.head = lane;
            } else {
                let j = plan.trail.len().checked_sub(index)?;
                plan.trail[j] = lane;
            }
        }
        Some(plan)
    }
}

impl RailNetwork {
    pub(super) fn joining_lanes(
        &self, t: &Train, width: u8, length: Fx, rear: u16,
    ) -> Option<LanePlan> {
        Traffic::Live(self).joining_lanes(t.into(), width, length, rear)
    }

    /// A signal covers a whole edge. A shunt on a shared edge only needs
    /// free space alongside this stopped consist. Keep future route claims.
    pub(super) fn alongside(&self, t: &Train, lane: u8, width: u8) -> bool {
        let Some(edge) = self.edges.get(usize::from(t.edge)).and_then(Option::as_ref) else {
            return false;
        };
        let room = if t.dir >= 0 {
            t.s
        } else {
            edge.total_len.sub(t.s)
        };
        let length = t.occupied_length().min(room);
        let band = Footprint::new(t.edge, lane, width, t.s, t.dir, length);
        Traffic::Live(self).admits_span(band, [t.id; 2])
    }

    /// Narrowing a stopped train cannot introduce a fresh conflict with a
    /// disjoint occupant of its original lane. A tail spanning a junction
    /// is refused separately, before the first roster edit.
    pub(super) fn fits_tail(&self, train: u16, tail: &Berth, length: Fx) -> bool {
        let span = Footprint::new(
            tail.edge,
            tail.lane_offset,
            tail.lanes,
            tail.s,
            tail.dir,
            length,
        );
        Traffic::Live(self).admits_span(span, [train; 2])
    }

    /// No slot may appear empty between two commands in the same tick.
    /// Keep unrelated route reservations. Refill any holes from the
    /// surviving occupants in the same stable order as step_signals.
    pub(super) fn reseat_trains(&mut self, changed: [u16; 2]) {
        for edge in self.edges.iter_mut().flatten() {
            for id in changed {
                edge.release_train(id);
            }
        }
        let mut spans = Vec::new();
        for t in self.trains.iter().flatten().filter(|t| t.on_track()) {
            Traffic::Live(self).footprints(t.into(), t.occupied_length(), |p| spans.push((t.id, p)));
        }
        for (id, p) in spans {
            if let Some(edge) = self.edges[usize::from(p.edge)].as_mut() {
                edge.reserve_lanes_per_lane(id, p.lane, p.width);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route_with_tracks(tracks: impl IntoIterator<Item = (u8, Option<u16>)>) -> PublishedRail {
        let tracks = tracks.into_iter().map(|(lanes, owner)| Some(Track {
            allied: true, lanes, total_len: Fx::from_int(200),
            lane_reservations: [owner; MAX_RAIL_LANES as usize],
        })).collect::<Vec<_>>();
        PublishedRail { tracks: tracks.into(), ..PublishedRail::default() }
    }

    #[test]
    fn rail_coupling_waits_for_the_switch_blend_but_never_reserves_a_spent_edge() {
        // A short platform fits on the new edge. Neither a narrow previous
        // turnout nor a claimed neighbour may be widened through the blend.
        for old_width in [1, 2] {
            let tracks = route_with_tracks([(old_width, Some(7)), (2, None)]);
            let traffic = Traffic::Replica(&tracks);
            let mut t = Run {
                id: 0, edge: 1, dir: 1, lane_offset: 1, lanes: 1, s: Fx::from_int(100),
                length: Fx::from_int(40), trail: &[(0, 1, 0)],
            };
            assert!(traffic.joining_lanes(t, 2, Fx::from_int(90), 1).is_none());
            assert!(traffic.joining_lanes(t, 1, Fx::from_int(90), 1).is_some());
            // The old lane is no longer a constraint once step_signals
            // retires the lateral transition, even if its owner is still 7.
            t.s = Fx::from_int(106);
            t.trail = &[];
            let plan = traffic.joining_lanes(t, 2, Fx::from_int(90), 1).unwrap();
            assert_eq!(plan.head, 0);
            assert!(plan.trail.is_empty());
            assert_eq!(traffic.track(0).unwrap().lane_reservations[0], Some(7));
        }
    }

    #[test]
    fn rail_coupling_finds_adjacent_windows_on_a_folded_route_in_both_orders() {
        // The first and last 150 cells on edge 0 overlap longitudinally.
        // Visit lanes 1 and 2, then widen. The only windows are 0..2, 2..4.
        for (front, back) in [(1, 2), (2, 1)] {
            let path = [(0, 1, back), (1, 1, 0)];
            let t = Run {
                id: 0, edge: 0, dir: 1, lane_offset: front, lanes: 1, s: Fx::from_int(150),
                length: Fx::from_int(450), trail: &path,
            };
            let tracks = route_with_tracks([(4, None), (2, None)]);
            let traffic = Traffic::Replica(&tracks);
            let plan = traffic.joining_lanes(t, 2, Fx::from_int(500), 1).unwrap();
            assert_eq!((plan.head, &plan.trail[..]), if front == 1 {
                (0, &[2, 0][..])
            } else {
                (2, &[0, 0][..])
            });
            let narrow = route_with_tracks([(3, None), (2, None)]);
            assert!(Traffic::Replica(&narrow).joining_lanes(t, 2, Fx::from_int(500), 1).is_none());
        }
    }

    #[test]
    fn rail_coupling_ranks_the_nearer_level_end_and_never_lifts_a_car() {
        let tracks = route_with_tracks([(1, None), (1, None)]);
        let traffic = Traffic::Replica(&tracks);
        let mut a = Stopped {
            run: Run {
                id: 0, edge: 0, dir: 1, lane_offset: 0, lanes: 1, s: Fx::from_int(200),
                length: Fx::from_int(200), trail: &[],
            },
            first: 0, cars: 1, allied: true, ends: [[Fx::ZERO; 3]; 2],
        };
        let mut b = a;
        b.run.edge = 1;
        b.run.id = 1;
        a.ends[0][0] = Fx::from_int(10);
        a.ends[1][0] = Fx::from_int(210);
        let near = i128::from(Fx::from_int(10).0);
        assert_eq!(traffic.rank(a, b, true), Ok((MAX_RAIL_LANES, near * near)));
        a.ends[1][1] = Fx::from_int(traffic.tuning().clearance_height_cells);
        assert_eq!(traffic.rank(a, b, true), Err(RailCouplingIssue::Level));
    }

    #[test]
    fn rail_coupling_arc_takes_priority_over_a_short_chord_and_keeps_switch_boundaries() {
        let track = Track {
            allied: true, lanes: 2, total_len: Fx::from_int(700),
            lane_reservations: [None; MAX_RAIL_LANES as usize],
        };
        let published = PublishedRail {
            tracks: vec![Some(track), Some(track), Some(track)].into(),
            ..PublishedRail::default()
        };
        let traffic = Traffic::Replica(&published);
        let lead = Stopped {
            run: Run {
                id: 0, edge: 2, dir: 1, lane_offset: 0, lanes: 1, s: Fx::from_int(600),
                length: Fx::from_int(100), trail: &[(1, -1, 1)],
            },
            first: 0, cars: 1, allied: true, ends: [[Fx::ZERO; 3]; 2],
        };
        // An edge folded back beside itself. Its chord is only 100 cells
        // but the rear nose is 500 down the arc from the last car.
        let mut rear = lead;
        rear.run.id = 1;
        rear.run.s = Fx::ZERO;
        rear.ends[0][0] = Fx::from_int(100);
        assert_eq!(traffic.rank(lead, rear, true), Err(RailCouplingIssue::Distance));
        assert_eq!(traffic.rank(lead, rear, false), Err(RailCouplingIssue::Distance));

        // A reversed entry at the exact joint has zero gap. Advancing the
        // lead by a fraction cannot move the selection to another edge.
        let mut head = lead;
        head.run.s = head.run.length;
        rear.run.edge = 1;
        rear.run.dir = -1;
        rear.run.lane_offset = 1;
        assert_eq!(traffic.rank(head, rear, false), Ok((0, 0)));
        head.run.s = head.run.s.add(Fx::from_ratio(1, 4));
        rear.run.s = Fx::from_ratio(3, 4);
        assert_eq!(traffic.rank(head, rear, false), Ok((0, i128::from(Fx::ONE.0))));
        rear.run.dir = 1;
        assert_eq!(traffic.rank(head, rear, false), Err(RailCouplingIssue::Distance));
    }
}
