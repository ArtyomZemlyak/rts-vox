//! Place a single sandbox car on the same lane and bogies the worker uses.
//! The client holds a reference to the baked centre lines, never a cloned
//! network or a speculative unit. An order always rechecks its berth.
use super::{
    berth::Track, car_bogie_offsets, sample_lut, CarRole, ChordTables, RailNetwork, CHORD_STEP_CELLS,
};
use super::super::{placement::Validator, rail_step::car_length, BlastRange};
use fx::{rail::{heading_from_tangent, lane_center_offset}, Fx};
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
            let dz = i64::from(sample.pos[2].to_int_trunc()) - i64::from(pos[2]);
            if dx.abs() > r || dz.abs() > r {
                continue;
            }
            let d2 = (dx * dx).saturating_add(dz * dz);
            if d2 <= r * r && best.is_none_or(|(d, _, _)| d2 < d) {
                let station = Fx::from_int((i as i32).saturating_mul(CHORD_STEP_CELLS));
                best = Some((d2, id, station.min(end)));
            }
        }
    }
    best.map(|(_, edge, s)| (edge, s))
}

struct Site {
    edge: u16,
    nose: Fx,
    direction: i8,
    centre: [Fx; 3],
    head: i32,
}

const PICK_TRACK: &str = "Укажите рельсы выбранной стороны. Для прокладки пути нажмите J";

impl BlastRange {
    fn sandbox_site(
        &self,
        kind: RangeUnitKind,
        allied: bool,
        at: [i32; 3],
        yaw: u8,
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
        if !self.mining.as_ref().is_some_and(|m| m.production().is_some()) && self.spawned.is_empty() {
            return Err("Для свободной расстановки поездов откройте «Схватка» → «Песочница»");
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
        if !capacity {
            return Err("Достигнут лимит составов");
        }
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
        let (edge, s) = nearest(tables, at, |id| {
            let t = track(id)?;
            (t.allied == allied).then_some((t.total_len, i32::from(t.lanes) * pitch / 2 + 12))
        }).ok_or(PICK_TRACK)?;
        let line = tables.get(&edge).ok_or(PICK_TRACK)?;
        let t = track(edge).ok_or(PICK_TRACK)?;
        let ready = if let Some(net) = live {
            net.edge_passable(edge)
        } else {
            view.is_some_and(|v| {
                let mut parts = v.sections.iter().filter(|p| p.edge == edge).peekable();
                parts.peek().is_some() && parts.all(|p| p.state.passable())
            })
        };
        if !ready {
            return Err("Дождитесь окончания строительства или ремонта пути");
        }
        let lane = (0..t.lanes).find(|&i| t.lane_reservations[usize::from(i)].is_none())
            .ok_or("Все полосы заняты. Укажите свободный участок")?;
        let lateral = lane_center_offset(t.lanes, 1, lane, Fx::from_int(pitch));
        let length = car_length(role, 2, tuning.deck_slot_len_cells);
        let span = Fx::from_int(length);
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
        let head = heading_from_tangent(pose.tangent, 1);
        self.check_rail_site(kind, &pose)?;
        Ok(Site { edge, nose, direction, centre: pose.pos, head })
    }

    /// Keep the two-cell track bed clear of the volume test. Test the
    /// same projected body on a grade as on the level, including sites
    /// reserved by engineers. A lane reservation by itself cannot exclude
    /// a tank or a newly built wall blocking the chosen spot.
    fn check_rail_site(
        &self, kind: RangeUnitKind, pose: &fx::rail::ChordSample,
    ) -> Result<(), &'static str> {
        let (lo, hi) = Validator::default().runtime_bounds(kind, [0; 3], 0);
        let extent = |i: usize| Fx::from_int(hi[i].max(-lo[i]));
        let p = pose.pos.map(Fx::to_int_trunc);
        let reach = |axis: usize| {
            pose.tangent[axis].abs().mul(extent(0))
                .add(pose.right[axis].abs().mul(extent(2)))
                .add(pose.up[axis].abs().mul(extent(1))).to_int_trunc()
        };
        let dx = reach(0);
        let dz = reach(2);
        let dy = pose.tangent[1].abs().mul(extent(0)).to_int_trunc();
        let a = [p[0]-dx, p[1]-dy, p[2]-dz];
        let b = [p[0]+dx, p[1]+reach(1), p[2]+dz];
        if (0..3).any(|i| a[i] < 1 || b[i] >= self.size()[i] as i32 - 1) {
            return Err("Вагон выходит за границы карты");
        }
        let blocked = self.units.iter().map(|u| u.bounds())
            .chain((!self.battle_mode()).then_some(&self.gun).map(|u| u.bounds()))
            .chain(self.reserved_construction_bounds())
            .any(|(min, max)| (0..3).all(|i| a[i] < max[i] && min[i] < b[i]));
        if blocked {
            return Err("Путь занят техникой или строением. Сдвиньте вагон вдоль пути");
        }
        let begin = [a[0] as u32, a[2] as u32];
        let end = [b[0] as u32, b[2] as u32];
        if self.world.column_box_ceiling(begin, end) > (a[1]+2) as u32 {
            for z in a[2]..=b[2] {
                for x in a[0]..=b[0] {
                    let vx = Fx::from_int(x).sub(pose.pos[0]);
                    let vz = Fx::from_int(z).sub(pose.pos[2]);
                    let project = |d: [Fx; 3]| vx.mul(d[0]).add(vz.mul(d[2]));
                    let along = project(pose.tangent);
                    if along.abs() > extent(0) || project(pose.right).abs() > extent(2) {
                        continue;
                    }
                    let y = pose.pos[1].add(along.mul(pose.tangent[1])).to_int_trunc();
                    let cell = |h: i32| [x as u32, h as u32, z as u32];
                    if self.world.any_solid_box(cell(y+2), cell((y+hi[1]).min(b[1]))) {
                        return Err("Над рельсами препятствие. Укажите открытый участок");
                    }
                }
            }
        }
        Ok(())
    }

    /// Exact position and binary heading for the construction ghost.
    pub fn sandbox_rail_pose(
        &self, kind: RangeUnitKind, allied: bool, at: [i32; 3], yaw: u8,
    ) -> Result<([Fx; 3], i32), &'static str> {
        self.sandbox_site(kind, allied, at, yaw).map(|s| (s.centre, s.head))
    }

    pub(crate) fn place_sandbox_car(
        &mut self, kind: RangeUnitKind, allied: bool, at: [i32; 3], yaw: u8,
    ) -> Result<usize, &'static str> {
        let site = self.sandbox_site(kind, allied, at, yaw)?;
        let id = self.units.len();
        // The existing sandbox command is the only free ingress. Normal
        // production still pays its deposit and never calls this function.
        self.spawn_rail_train_at(allied, 1, site.edge, site.nose, site.direction, &[(kind,1,2)])?;
        Ok(id)
    }
}
