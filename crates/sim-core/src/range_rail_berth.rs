//! A signal holds one owner for a lane, but after a longitudinal split
//! several consists occupy disjoint intervals on it. Use their actual
//! extents when shunting. This is a command-time query with no saved state.
use super::{Berth, Fx, MAX_RAIL_LANES, RailNetwork, Train, TrainState};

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

impl RailNetwork {
    /// Follow the same signed path as sample_car_point. Never clamp newly
    /// added rolling stock to the origin of a track with too little room.
    fn footprints(&self, t: &Train, length: Fx, mut visit: impl FnMut(Footprint)) -> bool {
        let mut left = length;
        let head = (t.edge, t.dir, t.lane_offset);
        for (i, (id, dir, lane)) in std::iter::once(head)
            .chain(t.trail.iter().rev().copied())
            .enumerate()
        {
            let Some(edge) = self.edges.get(usize::from(id)).and_then(Option::as_ref) else {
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
        let Some(edge) = self
            .edges
            .get(usize::from(proposed.edge))
            .and_then(Option::as_ref)
        else {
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
        for t in self
            .trains
            .iter()
            .flatten()
            .filter(|t| t.on_track() && !parties.contains(&t.id))
        {
            let mut collision = false;
            self.footprints(t, t.occupied_length(), |actual| {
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
        self.admits_span(band, [t.id; 2])
    }

    /// A wider consist must still cover its old lanes on every edge.
    /// A short piece of trail can remain behind the last bogie while a
    /// junction blends. Its saved offset must also fit after the shunt.
    pub(super) fn joining_lanes(
        &self, t: &Train, width: u8, length: Fx, rear: u16,
    ) -> Option<LanePlan> {
        let extra = width.checked_sub(t.lanes)?;
        let mut spans = Vec::new();
        if !self.footprints(t, length, |p| spans.push(p)) {
            return None;
        }
        let mut plan = LanePlan {
            width,
            head: t.lane_offset,
            trail: t.trail.iter().map(|&(_, _, lane)| lane).collect(),
        };
        let path = std::iter::once((t.edge, t.dir, t.lane_offset))
            .chain(t.trail.iter().rev().copied());
        for (index, (id, _, old)) in path.enumerate() {
            let edge = self.edges.get(usize::from(id))?.as_ref()?;
            let first = old.saturating_sub(extra);
            let last = edge.lanes.min(MAX_RAIL_LANES).checked_sub(width)?.min(old);
            let lane = (first..=last).rev().find(|&lane| {
                if let Some(span) = spans.get(index) {
                    let next = Footprint { lane, width, ..*span };
                    self.admits_span(next, [t.id, rear])
                        && !spans[..index].iter().any(|&p| next.intersects(p))
                } else {
                    // History with no bogies left on it does not reserve
                    // fresh space. Never widen into a different route claim.
                    extra == 0 || edge.lane_reservations
                        [usize::from(lane)..usize::from(lane + width)]
                        .iter().all(|id| id.is_none_or(|id| id == t.id || id == rear))
                }
            })?;
            if let Some(span) = spans.get_mut(index) {
                span.lane = lane;
                span.width = width;
            }
            if index == 0 {
                plan.head = lane;
            } else {
                plan.trail[t.trail.len() - index] = lane;
            }
        }
        Some(plan)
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
        self.admits_span(span, [train; 2])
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
            self.footprints(t, t.occupied_length(), |p| spans.push((t.id, p)));
        }
        for (id, p) in spans {
            if let Some(edge) = self.edges[usize::from(p.edge)].as_mut() {
                edge.reserve_lanes_per_lane(id, p.lane, p.width);
            }
        }
    }
}
