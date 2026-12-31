//! Place a single sandbox car on the same lane and bogies the worker uses.
//! The client holds a reference to the baked centre lines, never a cloned
//! network or a speculative unit. An order always rechecks its berth.
use super::{
    berth::Track, car_bogie_offsets, sample_lut, CarRole, ChordTables, RailNetwork, CHORD_STEP_CELLS,
};
use super::super::{placement::Validator, rail_step::car_length, BlastRange};
use fx::{rail::{heading_from_tangent, lane_center_offset}, Fx};
use fx::rail::ChordSample;
use phys::V3;
use modding::range::{RangeUnitKind, MAX_RANGE_UNITS};

/// Tables are ordered by edge id and each line by station, including ties.
pub(super) fn nearest(
    tables: &ChordTables,
    pos: [i32; 3],
    mut limits: impl FnMut(u16) -> Option<(Fx, i32)>,
) -> Option<(u16, Fx)> {
    let mut best: Option<(i64, u16, Fx)> = None;
    for (&id, line) in tables.iter() {
        let Some((end, radius)) = limits(id) else { continue };
        let r = i64::from(radius).abs();
        for (i, sample) in line.iter().enumerate() {
            let dx = i64::from(sample.pos[0].to_int_trunc()) - i64::from(pos[0]);
            let dy = i64::from(sample.pos[1].to_int_trunc()) - i64::from(pos[1]);
            let dz = i64::from(sample.pos[2].to_int_trunc()) - i64::from(pos[2]);
            if dx.abs() > r || dy.abs() > r || dz.abs() > r {
                continue;
            }
            let d2 = (dx * dx).saturating_add(dy * dy).saturating_add(dz * dz);
            if d2 <= r * r && best.is_none_or(|(d, _, _)| d2 < d) {
                let station = Fx::from_int((i as i32).saturating_mul(CHORD_STEP_CELLS));
                best = Some((d2, id, station.min(end)));
            }
        }
    }
    best.map(|(_, edge, s)| (edge, s))
}

/// Project onto each nearby chord in XZ, then compare the interpolated
/// deck height with the supplied hit. A lower crossing must not win just
/// because the cursor is over an outside lane of the upper deck.
fn project_deck(
    line: &[ChordSample], end: Fx, pos: [i32; 3], radius: i32,
) -> Option<(Fx, Fx, Fx)> {
    let at = vector(pos.map(Fx::from_int));
    let r = Fx::from_int(radius);
    let step = Fx::from_int(CHORD_STEP_CELLS);
    let mut best = None;
    for (i, pair) in line.windows(2).enumerate() {
        if [0, 2].into_iter().any(|k| {
            let a = pair[0].pos[k];
            let b = pair[1].pos[k];
            let p = Fx::from_int(pos[k]);
            p < a.min(b).sub(r) || p > a.max(b).add(r)
        }) { continue; }
        let a = vector(pair[0].pos);
        let d = vector(pair[1].pos).sub(a);
        let rel = at.sub(a);
        let horizontal = V3::new(d.x, Fx::ZERO, d.z);
        let len2 = horizontal.len_sq();
        if len2 <= Fx::ZERO { continue; }
        let t = rel.dot(horizontal).clamp(Fx::ZERO, len2).div(len2);
        let miss = rel.sub(d.scale(t));
        let level = miss.y.abs();
        if level > Fx::from_int(24) { continue; }
        let distance = miss.len_sq();
        if distance > r.mul(r) { continue; }
        let begin = Fx::from_int((i as i32).saturating_mul(CHORD_STEP_CELLS)).min(end);
        let station = begin.add(begin.add(step).min(end).sub(begin).mul(t));
        // Quantisation of published integer deck samples allows a few
        // cells of vertical variation on a single continuous grade.
        let key = (level.max(Fx::from_int(4)), distance, station);
        if best.is_none_or(|old| key < old) { best = Some(key); }
    }
    best
}

struct Site {
    edge: u16,
    nose: Fx,
    lane: u8,
    direction: i8,
    pose: ChordSample,
    body: Envelope,
}

/// Client-only promises live until the corresponding worker publication.
/// No unit index, train id, material or track reservation is allocated.
type Order = (RangeUnitKind, bool, [i32; 3], u8);
type Receipt = (u64, Order, Option<&'static str>);

/// Frames may be recycled or coalesced. Share a bounded receipt history
/// and only copy on the uncommon command, never for ordinary frame export.
#[derive(Default, Clone)]
pub(crate) struct RailReceipts(std::sync::Arc<std::collections::VecDeque<Receipt>>);

impl RailReceipts {
    pub(crate) fn record(&mut self, order: Order, failure: Option<&'static str>) {
        let receipts = std::sync::Arc::make_mut(&mut self.0);
        let next = receipts.back().map_or(1, |r| r.0.wrapping_add(1));
        if receipts.len() >= MAX_RANGE_UNITS {
            receipts.pop_front();
        }
        receipts.push_back((next, order, failure));
    }

    pub(crate) fn apply(&mut self, published: &Self, pending: &mut Vec<PendingSite>)
        -> Option<(u64, RangeUnitKind, &'static str)>
    {
        if std::sync::Arc::ptr_eq(&self.0, &published.0) { return None; }
        let previous = self.0.back().map_or(0, |r| r.0);
        let latest = published.0.back().map_or(0, |r| r.0);
        if latest.wrapping_sub(previous) > u64::MAX / 2 { return None; }
        let mut failure = None;
        if !pending.is_empty() {
            for &(seq, order, error) in published.0.iter() {
                let advance = seq.wrapping_sub(previous);
                if advance == 0 || advance > u64::MAX / 2 { continue; }
                let Some(index) = pending.iter().position(|p| p.sent && p.order == order) else {
                    continue;
                };
                pending.remove(index);
                if let Some(reason) = error { failure = Some((seq, order.0, reason)); }
                if pending.is_empty() { break; }
            }
        }
        self.clone_from(published);
        failure
    }
}

pub(crate) struct PendingSite {
    order: Order,
    pub(crate) sent: bool,
    lane: Option<(u16, u8)>,
    body: Envelope,
}

type Bounds = ([i32; 3], [i32; 3]);

fn vector([x, y, z]: [Fx; 3]) -> V3 {
    V3::new(x, y, z)
}

struct Envelope {
    axes: [V3; 3],
    corners: [V3; 8],
    bounds: Bounds,
}

impl Envelope {
    fn new(axes: [V3; 3], corners: [V3; 8]) -> Self {
        let mut min = [i32::MAX; 3];
        let mut max = [i32::MIN; 3];
        for p in corners {
            for (i, v) in [p.x, p.y, p.z].into_iter().enumerate() {
                min[i] = min[i].min(v.to_int_trunc());
                max[i] = max[i].max(-v.neg().to_int_trunc());
            }
        }
        Self { axes, corners, bounds: (min, max) }
    }

    fn oriented(bounds: Bounds, pose: ChordSample) -> Self {
        let axes = [pose.tangent, pose.up, pose.right].map(vector);
        Self::framed(bounds, vector(pose.pos), axes)
    }

    fn framed((lo, hi): Bounds, base: V3, axes: [V3; 3]) -> Self {
        let corners = std::array::from_fn(|k| {
            let mut point = base;
            for i in 0..3 {
                let v = if k & (1 << i) == 0 { lo[i] } else { hi[i] };
                point = point.add(axes[i].scale(Fx::from_int(v)));
            }
            point
        });
        Self::new(axes, corners)
    }

    fn aligned((lo, hi): Bounds) -> Self {
        let axes = [V3::new(Fx::ONE, Fx::ZERO, Fx::ZERO), V3::UP,
            V3::new(Fx::ZERO, Fx::ZERO, Fx::ONE)];
        let corners = std::array::from_fn(|k| vector(std::array::from_fn(|i| {
            Fx::from_int(if k & (1 << i) == 0 { lo[i] } else { hi[i] })
        })));
        Self::new(axes, corners)
    }

    fn near(&self, (lo, hi): Bounds) -> bool {
        let (a, b) = self.bounds;
        (0..3).all(|i| a[i] < hi[i] && lo[i] < b[i])
    }

    fn intersects(&self, other: &Self) -> bool {
        if !self.near(other.bounds) { return false; }
        // Face normals and edge cross-products form the complete set of
        // separating axes for two boxes. Keep projections relative so tiny
        // cross-products cannot lose precision at distant world coordinates.
        let origin = self.corners[0];
        let separates = |axis: V3| {
            if axis.len_sq() <= Fx::ZERO { return false; }
            let span = |body: &Self| {
                let d = |p: V3| p.sub(origin).dot(axis);
                let first = d(body.corners[0]);
                body.corners[1..].iter().fold((first, first), |(lo, hi), &p| {
                    let v = d(p);
                    (lo.min(v), hi.max(v))
                })
            };
            let (a, b) = span(self);
            let (c, d) = span(other);
            a >= d || c >= b
        };
        !self.axes.into_iter().chain(other.axes).any(separates)
            && !self.axes.into_iter().any(|u| other.axes.into_iter().any(|v| separates(u.cross(v))))
    }
}

const PICK_TRACK: &str = "Укажите рельсы выбранной стороны";

impl BlastRange {
    fn sandbox_site(
        &self,
        kind: RangeUnitKind,
        allied: bool,
        at: [i32; 3],
        yaw: u8,
    ) -> Result<Site, &'static str> {
        self.resolve_sandbox_site(kind, allied, at, yaw, &mut None)
    }

    fn resolve_sandbox_site(
        &self,
        kind: RangeUnitKind,
        allied: bool,
        at: [i32; 3],
        yaw: u8,
        hint: &mut Option<(ChordSample, u8)>,
    ) -> Result<Site, &'static str> {
        let role = CarRole::from_kind(kind).ok_or("Выберите локомотив или вагон")?;
        if self.layout.is_none() || self.occupied_unit_slots() >= MAX_RANGE_UNITS {
            return Err("Достигнут лимит юнитов или нет карты");
        }
        if (0..3).any(|a| at[a] < 0 || at[a] as u32 >= self.size()[a]) {
            return Err("Укажите путь в пределах карты");
        }
        // Non-production layouts append free units to the authored roster.
        // A dynamic car would permanently lock all further authoring there.
        if !self.mining.as_ref().is_some_and(|m| m.production().is_some()) {
            return Err("Откройте «Схватка» → «Песочница»");
        }
        let live = self.rails.as_ref();
        let view = self.published_rail.as_ref();
        let (tables, capacity) = if let Some(net) = live {
            (&net.chord_luts, net.available_train_id().is_some())
        } else if let Some(frame) = view {
            (&frame.chords, frame.room_for_train)
        } else {
            return Err(PICK_TRACK);
        };
        let track = |id: u16| -> Option<Track> {
            let i = usize::from(id);
            if let Some(net) = live {
                Some(Track::from(net.edges.get(i)?.as_ref()?))
            } else {
                *view?.tracks.get(i)?
            }
        };
        let tuning = self.rail_tuning();
        let pitch = tuning.lane_pitch_cells;
        let length = car_length(role, 2, tuning.deck_slot_len_cells);
        let span = Fx::from_int(length);
        // Use the same section bins as mining protection. The replica
        // publishes section ids in ascending order but omits vacant slots.
        let index = if let Some(net) = live {
            &net.foundations
        } else {
            &view.ok_or(PICK_TRACK)?.foundations
        };
        let nearby: std::collections::BTreeSet<_> = index.sections_near(at[0], at[2]).filter_map(|slot| {
            if let Some(net) = live {
                Some(net.sections.get(slot)?.as_ref()?.edge)
            } else {
                let list = &view?.sections;
                let at = list.binary_search_by_key(&(slot as u32), |p| p.id).ok()?;
                Some(list[at].edge)
            }
        }).collect();
        let passable = |id| {
            if let Some(net) = live {
                net.edge_passable(id)
            } else {
                view.is_some_and(|v| {
                    let mut parts = v.sections.iter().filter(|p| p.edge == id).peekable();
                    parts.peek().is_some() && parts.all(|p| p.state.passable())
                })
            }
        };
        // Compare the distance to a lane on each deck. A neighbouring
        // single track can have a closer axis than a wide mainline even
        // when the click is well inside the latter's outer lane.
        let (_, _, _, edge, s, lane, lateral) = nearby.into_iter().filter_map(|id| {
            let t = track(id)?;
            if t.allied != allied { return None; }
            let radius = i32::from(t.lanes) * pitch / 2 + 12;
            let line = tables.get(&id)?;
            let (height, _, station) = project_deck(line, t.total_len, at, radius)?;
            let hovered = sample_lut(line, t.total_len, station);
            let rel = vector(at.map(Fx::from_int)).sub(vector(hovered.pos));
            let right = vector(hovered.right);
            let across = rel.dot(right);
            let centre = |i| lane_center_offset(t.lanes, 1, i, Fx::from_int(pitch));
            let busy = |i: u8| t.lane_reservations[usize::from(i)].is_some();
            // Prefer a free neighbour only on an exact tie.
            let lane = (0..t.lanes).min_by_key(|&i| (centre(i).sub(across).abs(), busy(i), i))?;
            let lateral = centre(lane);
            let distance = rel.sub(right.scale(lateral)).len_sq();
            let usable = t.total_len >= span && !busy(lane) && passable(id);
            Some((height, distance, !usable, id, station, lane, lateral))
        }).min().ok_or(PICK_TRACK)?;
        let line = tables.get(&edge).ok_or(PICK_TRACK)?;
        let t = track(edge).ok_or(PICK_TRACK)?;
        if span > t.total_len {
            return Err("Укажите участок длиннее вагона");
        }
        // Q/E cycle between the two real headings on this track.
        let direction = if yaw & 1 == 0 { 1 } else { -1 };
        let half = Fx::from_int(length / 2);
        let nose = if direction > 0 {
            s.add(half).clamp(span, t.total_len)
        } else {
            s.sub(half).clamp(Fx::ZERO, t.total_len.sub(span))
        };
        let point = |back: Fx| {
            let at_s = if direction > 0 { nose.sub(back) } else { nose.add(back) };
            let mut sample = sample_lut(line, t.total_len, at_s);
            for i in 0..3 {
                sample.pos[i] = sample.pos[i].add(sample.right[i].mul(lateral));
            }
            sample
        };
        let (front, rear) = car_bogie_offsets(half, length, tuning.bogie_inset_cells);
        let pose = RailNetwork::bogie_sample(&point(front), &point(rear));
        *hint = Some((pose, lane));
        if !capacity {
            return Err("Достигнут лимит составов");
        }
        if !passable(edge) {
            return Err("Дождитесь завершения работ на пути");
        }
        if t.lane_reservations[usize::from(lane)].is_some() {
            return Err("Полоса занята. Укажите свободную полосу");
        }
        if self.battle.pending_rail_sites.iter().any(|p| p.lane == Some((edge, lane))) {
            return Err("Эту полосу уже выбрали. Дождитесь установки");
        }
        let body = self.check_rail_site(kind, &pose)?;
        Ok(Site { edge, nose, lane, direction, pose, body })
    }

    fn rail_body_blocked(&self, body: &Envelope) -> bool {
        self.units.iter().chain((!self.battle_mode()).then_some(&self.gun)).any(|u| {
            let bounds = u.bounds();
            if !body.near(bounds) { return false; }
            if matches!(u.kind, RangeUnitKind::RailDepot | RangeUnitKind::RailLoader) {
                // Match the occupied template bounds used by portal_body.
                // Modular depots vary only in Z, with walls at both limits.
                let (mut lo, mut hi) = Validator::default().runtime_bounds(u.kind, [0; 3], 0);
                if u.kind == RangeUnitKind::RailDepot {
                    let half = u.pose.centre[2].div(u.pose.scale).to_int_trunc();
                    lo[2] = -half;
                    hi[2] = half;
                }
                let axes = [u.pose.x, u.pose.y, u.pose.z];
                return body.intersects(&Envelope::framed((lo, hi), u.pose.base, axes));
            }
            if !u.kind.rail_car() {
                return body.intersects(&Envelope::aligned(bounds));
            }
            let vol = &u.body.vol;
            let high = [vol.nx, vol.ny, vol.nz].map(|v| Fx::from_int(i32::from(v)));
            let corners = std::array::from_fn(|k| {
                u.pose.world(std::array::from_fn(|i| if k & (1 << i) == 0 { Fx::ZERO } else { high[i] }))
            });
            body.intersects(&Envelope::new([u.pose.x, u.pose.y, u.pose.z], corners))
        }) || self.reserved_construction_bounds().any(|bounds| {
            body.near(bounds) && body.intersects(&Envelope::aligned(bounds))
        }) || self.battle.pending_rail_sites.iter().any(|p| body.intersects(&p.body))
    }

    // Registration can rotate the portal away from the user-supplied
    // quarter turn. Check that final body before assigning a roster slot.
    fn portal_body(
        &self, kind: RangeUnitKind, allied: bool, at: [i32; 3], yaw: u8,
    ) -> Result<Envelope, &'static str> {
        let body = if let Some(head) = self.sandbox_portal_heading(kind, allied, at) {
            let pose = fx::rail::frame_from_tangent(at.map(Fx::from_int),
                [fx::angle::cos(head), Fx::ZERO, fx::angle::sin(head)]);
            Envelope::oriented(Validator::default().runtime_bounds(kind, [0; 3], 0), pose)
        } else {
            Envelope::aligned(Validator::default().runtime_bounds(kind, at, yaw))
        };
        let (lo, hi) = body.bounds;
        if (0..3).any(|i| lo[i] < 1 || hi[i] >= self.size()[i] as i32 - 1) {
            return Err("Объект выходит за границы карты");
        }
        if self.rail_body_blocked(&body) {
            return Err("Место занято. Сдвиньте объект вдоль пути");
        }
        Ok(body)
    }

    pub(crate) fn check_portal_rotation(
        &self, kind: RangeUnitKind, allied: bool, at: [i32; 3], yaw: u8,
    ) -> Result<(), &'static str> {
        self.portal_body(kind, allied, at, yaw).map(|_| ())
    }

    /// Keep the two-cell track bed clear of the volume test. Test the
    /// same projected body on a grade as on the level, including sites
    /// reserved by engineers. A lane reservation by itself cannot exclude
    /// a tank or a newly built wall blocking the chosen spot.
    fn check_rail_site(
        &self, kind: RangeUnitKind, pose: &fx::rail::ChordSample,
    ) -> Result<Envelope, &'static str> {
        let (lo, hi) = Validator::default().runtime_bounds(kind, [0; 3], 0);
        let body = Envelope::oriented((lo, hi), *pose);
        let (a, b) = body.bounds;
        if (0..3).any(|i| a[i] < 1 || b[i] >= self.size()[i] as i32 - 1) {
            return Err("Вагон выходит за границы карты");
        }
        let blocked = self.rail_body_blocked(&body);
        if blocked {
            return Err("Путь занят. Сдвиньте вагон вдоль пути");
        }
        let begin = [a[0] as u32, a[2] as u32];
        let end = [b[0] as u32, b[2] as u32];
        let horizontal = pose.tangent[0].mul(pose.tangent[0])
            .add(pose.tangent[2].mul(pose.tangent[2]));
        if horizontal <= Fx::ZERO || pose.up[1] <= Fx::ZERO {
            return Err("Недопустимый уклон пути");
        }
        if self.world.column_box_ceiling(begin, end) > (a[1] + (2 - lo[1]).max(0)) as u32 {
            let low = lo.map(Fx::from_int);
            let high = hi.map(Fx::from_int);
            let rise = pose.tangent[1];
            let floor_offset = low[1].div(pose.up[1]).max(Fx::from_int(2));
            let roof_offset = high[1].div(pose.up[1]);
            // Match local_in: the vertical ray passes through the column
            // centre, and the local footprint excludes its upper edges.
            let half = Fx::from_ratio(1, 2);
            for z in a[2]..b[2] {
                for x in a[0]..b[0] {
                    let vx = Fx::from_int(x).add(half).sub(pose.pos[0]);
                    let vz = Fx::from_int(z).add(half).sub(pose.pos[2]);
                    let project = |d: [Fx; 3]| vx.mul(d[0]).add(vz.mul(d[2]));
                    let side = project(pose.right);
                    if side < low[2] || side >= high[2] { continue; }
                    // The vertical line through this column crosses the deck
                    // at station u. At h above the deck its local coordinates
                    // are (u + h * rise, h * up.y, side). Clip both ends,
                    // including the upper overhang on the downhill side.
                    let u = project(pose.tangent).div(horizontal);
                    let mut floor = floor_offset;
                    let mut roof = roof_offset;
                    let start = u.add(floor.mul(rise));
                    let stop = u.add(roof.mul(rise));
                    if start.min(stop) >= high[0] || start.max(stop) < low[0] {
                        continue;
                    }
                    if rise != Fx::ZERO {
                        if start < low[0] || start > high[0] {
                            floor = start.clamp(low[0], high[0]).sub(u).div(rise);
                        }
                        if stop < low[0] || stop > high[0] {
                            roof = stop.clamp(low[0], high[0]).sub(u).div(rise);
                        }
                    }
                    if floor >= roof { continue; }
                    let deck = pose.pos[1].add(u.mul(rise));
                    let bottom = deck.add(floor).to_int_trunc().max(a[1]);
                    let top = (-deck.add(roof).neg().to_int_trunc() - 1).min(b[1] - 1);
                    let cell = |h: i32| [x as u32, h as u32, z as u32];
                    if bottom <= top && self.world.any_solid_box(cell(bottom), cell(top)) {
                        return Err("Над рельсами препятствие. Сдвиньте вагон");
                    }
                }
            }
        }
        Ok(body)
    }

    pub(crate) fn preview_rail_order(
        &self, kind: RangeUnitKind, allied: bool, at: [i32; 3], yaw: u8,
    ) -> Result<PendingSite, &'static str> {
        if self.occupied_unit_slots() + self.battle.pending_rail_sites.len() >= MAX_RANGE_UNITS {
            return Err("Достигнут лимит юнитов");
        }
        if kind.rail_car() {
            let site = self.sandbox_site(kind, allied, at, yaw)?;
            return Ok(PendingSite { order: (kind, allied, at, yaw), sent: false, lane: Some((site.edge, site.lane)), body: site.body });
        }
        self.sandbox_static_check(kind, at, yaw)?;
        let body = self.portal_body(kind, allied, at, yaw)?;
        Ok(PendingSite { order: (kind, allied, at, yaw), sent: false, lane: None, body })
    }

    /// Return the resolved frame even when an occupied lane, construction
    /// or an obstruction prevents admission. This never reserves a berth.
    pub fn sandbox_car_hint(
        &self, kind: RangeUnitKind, allied: bool, at: [i32; 3], yaw: u8,
    ) -> (Option<(ChordSample, u8)>, Option<&'static str>) {
        let mut hint = None;
        let error = self.resolve_sandbox_site(kind, allied, at, yaw, &mut hint).err();
        (hint, error)
    }

    /// Match the centreline lookup used by register_depot and register_loader.
    /// These facilities attach from the side, unlike rolling stock.
    pub fn sandbox_portal_heading(
        &self, kind: RangeUnitKind, allied: bool, at: [i32; 3],
    ) -> Option<i32> {
        if !matches!(kind, RangeUnitKind::RailDepot | RangeUnitKind::RailLoader) {
            return None;
        }
        let reach = self.rail_tuning().loader_reach_cells;
        let sample = if let Some(net) = self.rails.as_ref() {
            let (edge, s) = net.nearest_track_point(at, Some(allied), reach)?;
            net.sample_edge_center(edge, s)?
        } else {
            let view = self.published_rail.as_ref()?;
            let (edge, s) = nearest(&view.chords, at, |id| {
                let t = view.tracks.get(usize::from(id))?.as_ref()?;
                (t.allied == allied).then_some((t.total_len, reach))
            })?;
            let t = view.tracks.get(usize::from(edge))?.as_ref()?;
            sample_lut(view.chords.get(&edge)?, t.total_len, s)
        };
        Some(heading_from_tangent(sample.tangent, 1))
    }

    /// Most recent rejection of a sent placement, for a once-per-receipt notice.
    pub fn rail_placement_failure(&self) -> Option<(u64, RangeUnitKind, &'static str)> {
        self.battle.rail_failure
    }

    pub fn sandbox_portal_preview(
        &self, kind: RangeUnitKind, allied: bool, at: [i32; 3], yaw: u8,
    ) -> Result<(), &'static str> {
        if !matches!(kind, RangeUnitKind::RailDepot | RangeUnitKind::RailLoader) {
            return Err("Выберите депо или погрузчик");
        }
        self.preview_rail_order(kind, allied, at, yaw).map(|_| ())
    }

    /// Bogie frame and zero-based lane for a pitched construction ghost.
    pub fn sandbox_rail_preview(
        &self, kind: RangeUnitKind, allied: bool, at: [i32; 3], yaw: u8,
    ) -> Result<(ChordSample, u8), &'static str> {
        self.sandbox_site(kind, allied, at, yaw).map(|s| (s.pose, s.lane))
    }

    /// Exact position and binary heading for the construction ghost.
    pub fn sandbox_rail_pose(
        &self, kind: RangeUnitKind, allied: bool, at: [i32; 3], yaw: u8,
    ) -> Result<([Fx; 3], i32), &'static str> {
        self.sandbox_rail_preview(kind, allied, at, yaw)
            .map(|(pose, _)| (pose.pos, heading_from_tangent(pose.tangent, 1)))
    }

    pub(crate) fn place_sandbox_car(
        &mut self, kind: RangeUnitKind, allied: bool, at: [i32; 3], yaw: u8,
    ) -> Result<usize, &'static str> {
        let site = self.sandbox_site(kind, allied, at, yaw)?;
        let id = self.units.len();
        // The existing sandbox command is the only free ingress. Normal
        // production still pays its deposit and never calls this function.
        self.spawn_free_car(kind, allied, site.edge, site.nose, site.direction, site.lane)?;
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fx::rail::frame_from_tangent;

    #[test]
    fn rail_sandbox_receipts_match_sent_orders_only_and_do_not_replay() {
        let order = (RangeUnitKind::RailWagon, true, [122, 17, 188], 1);
        let mut local = RailReceipts::default();
        let mut published = RailReceipts::default();
        let mut pending = vec![PendingSite {
            order, sent: false, lane: Some((4, 0)),
            body: Envelope::aligned(([0; 3], [1; 3])),
        }];
        published.record(order, Some("before send"));
        assert_eq!(local.apply(&published, &mut pending), None);
        assert_eq!(pending.len(), 1);
        pending[0].sent = true;
        let old = published.clone();
        for other in [
            (RangeUnitKind::RailLoco, true, order.2, 1),
            (order.0, false, order.2, 1),
            (order.0, true, [122, 18, 188], 1),
            (order.0, true, order.2, 0),
        ] {
            published.record(other, Some("different order"));
        }
        assert_eq!(local.apply(&published, &mut pending), None);
        assert_eq!(pending.len(), 1);
        assert_eq!(local.apply(&old, &mut pending), None);
        published.record(order, Some("late rejection"));
        assert_eq!(local.apply(&published, &mut pending), Some((6, order.0, "late rejection")));
        assert!(pending.is_empty());
        assert_eq!(local.apply(&published, &mut pending), None);
    }

    #[test]
    fn rail_sandbox_projects_fractional_station_and_selects_the_visible_deck() {
        let chord = |point: [i32; 3], dir: [i32; 3]| {
            frame_from_tangent(point.map(Fx::from_int), dir.map(Fx::from_int))
        };
        let grade = [
            chord([100, 80, 300], [6, 2, 0]),
            chord([106, 82, 300], [6, 2, 0]),
        ];
        let lower = [
            chord([103, 62, 316], [0, 0, 1]),
            chord([103, 62, 324], [0, 0, 1]),
        ];
        let at = [103, 81, 320];
        let upper_key = project_deck(&grade, Fx::from_int(6), at, 48).unwrap();
        let lower_key = project_deck(&lower, Fx::from_int(8), at, 48).unwrap();
        assert!(upper_key < lower_key);
        assert_eq!(upper_key.2, Fx::from_int(3));
        assert!(project_deck(&grade, Fx::from_int(6), [103, 16, 320], 48).is_none());
    }

    #[test]
    fn rail_sandbox_column_contacts_use_centres_and_exclude_the_top_of_a_grade() {
        use super::super::super::rail_tests::flat_rail_range;
        let mut sim = flat_rail_range([640, 160, 640], vec![], vec![]);
        let kind = RangeUnitKind::RailWagon;
        let (lo, hi) = Validator::default().runtime_bounds(kind, [0; 3], 0);
        let half = Fx::from_ratio(1, 2);
        let centre = Fx::from_int(320).add(half);
        let mut probe = |pose: ChordSample, y: u32, blocked| {
            assert!(sim.check_rail_site(kind, &pose).is_ok());
            sim.world.queue_edit(voxel::Edit::put(320, y, 320, 6));
            sim.world.flush();
            assert!(sim.world.solid(320, y, 320));
            assert_eq!(sim.check_rail_site(kind, &pose).is_err(), blocked);
            sim.world.queue_dig(320, y, 320);
            sim.world.flush();
        };
        // A ray exactly on the low side belongs to the body. A ray on
        // the high side does not, including for half-cell translations.
        for (side, blocked) in [(lo[2], true), (hi[2], false)] {
            let pos = [centre, Fx::from_int(64), centre.sub(Fx::from_int(side))];
            probe(frame_from_tangent(pos, [Fx::ONE, Fx::ZERO, Fx::ZERO]), 76, blocked);
        }
        for (side, blocked) in [(lo[2], true), (hi[2], false)] {
            let mut pose = frame_from_tangent(
                [centre, Fx::from_int(64), centre], [3, 0, -4].map(Fx::from_int),
            );
            let offset = Fx::from_int(side).add(Fx::from_ratio(1, 4));
            for i in [0, 2] {
                pose.pos[i] = centre.sub(offset.mul(pose.right[i]));
            }
            probe(pose, 76, blocked);
        }

        // Synthetic 3:4 pitch stresses fixed-point rounding independently
        // of the planner's grade limit. Put the highest corner exactly on
        // y=136 over the ray. The last occupied voxel below it is y=135.
        let run = Fx::from_ratio(4, 5);
        let rise = Fx::from_ratio(3, 5);
        let x = Fx::from_int(hi[0]);
        let y = Fx::from_int(hi[1]);
        let pose = ChordSample {
            pos: [
                centre.sub(run.mul(x)).add(rise.mul(y)),
                Fx::from_int(136).sub(rise.mul(x)).sub(run.mul(y)),
                centre,
            ],
            tangent: [run, rise, Fx::ZERO],
            up: [rise.neg(), run, Fx::ZERO],
            right: [Fx::ZERO, Fx::ZERO, Fx::ONE],
        };
        assert_eq!(Envelope::oriented((lo, hi), pose).bounds.1[1], 136);
        probe(pose, 136, false);
        probe(pose, 135, true);
    }

    #[test]
    fn rail_sandbox_checks_upper_corners_and_rejects_only_intersecting_boxes() {
        let pose = frame_from_tangent([200, 64, 200].map(Fx::from_int), [2, 1, 2].map(Fx::from_int));
        let body = Envelope::oriented(([-60, 0, -18], [60, 32, 18]), pose);
        let beside = ([160, 60, 236], [175, 90, 245]);
        assert!(body.near(beside));
        assert!(!body.intersects(&Envelope::aligned(beside)));
        assert!(body.intersects(&Envelope::aligned(([198, 70, 198], [202, 76, 202]))));
        assert!(!body.intersects(&Envelope::aligned(([198, 100, 198], [202, 105, 202]))));
        let (lo, hi) = body.bounds;
        for p in body.corners {
            for (i, c) in [p.x, p.y, p.z].into_iter().enumerate() {
                assert!(Fx::from_int(lo[i]) <= c && c <= Fx::from_int(hi[i]));
            }
        }
    }
}
