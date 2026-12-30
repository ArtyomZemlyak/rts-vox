//! The enclosing colony restores the two timing values from its own seed.
use super::*;
use modding::range::MAX_RANGE_UNITS;
use modding::range_colony::MAX_NODES;

#[cfg(test)]
#[path = "range_symbiosis_capacity_tests.rs"]
mod capacity_tests;

fn local(s: &mut Scan<'_>) -> Local {
    [s.u8(), s.u8(), s.u8()]
}

fn neighbours(a: Local, b: Local) -> bool {
    (0..3).map(|i| u32::from(a[i].abs_diff(b[i]))).sum::<u32>() == 1
}

impl Assaults {
    pub(in crate::blast) fn save(&self, b: &mut Blob) {
        b.u32(u32::from_le_bytes(*b"SYM2"));
        b.u32(self.unit_cursor as u32);
        b.u32(self.node_cursor as u32);
        b.u32(self.serial);
        b.u32(self.active.len() as u32);
        b.u32(self.recent.len() as u32);
        b.u32(self.cooldown.len() as u32);
        for &(id, ticks) in &self.cooldown {
            b.u32(id as u32);
            b.u16(ticks);
        }
        for a in self.active.iter().chain(&self.recent) {
            b.u16(a.ttl);
            if let Some(f) = a.receipt_rim {
                b.u8(f.dir);
                for v in f.cell {
                    b.u8(v);
                }
            } else {
                b.u8(u8::MAX);
            }
            b.u8(a.deferred);
            b.u32(a.anchor_node.map_or(u32::MAX, |i| i as u32));
            b.u32(a.id as u32);
            b.u32(a.part as u32);
            b.u8(match a.kind {
                AttackKind::Bind => 0,
                AttackKind::Bore => 1,
                AttackKind::Seize => 2,
            });
            for c in a.anchor {
                b.i32(c);
            }
            b.u16(a.wait);
            b.u16(a.lock);
            b.bool(a.captured);
            b.u32(a.skin.len() as u32);
            for f in &a.skin {
                for c in f.cell {
                    b.u8(c);
                }
                b.u8(f.dir);
            }
            b.u32(a.drilled as u32);
            b.u32(a.route.len() as u32);
            for p in &a.route {
                for &c in p {
                    b.u8(c);
                }
            }
        }
    }

    pub(in crate::blast) fn load(s: &mut Scan<'_>) -> Option<Self> {
        if s.u32() != u32::from_le_bytes(*b"SYM2") {
            return None;
        }
        let mut result = Self {
            unit_cursor: s.u32() as usize,
            node_cursor: s.u32() as usize,
            serial: s.u32(),
            ..Self::default()
        };
        let count = s.u32() as usize;
        let recent = s.u32() as usize;
        let blocked = s.u32() as usize;
        if count > ACTIVE
            || recent > ACTIVE
            || blocked > ACTIVE
            || result.unit_cursor >= MAX_RANGE_UNITS
            || result.node_cursor > MAX_NODES as usize
        {
            return None;
        }
        for _ in 0..blocked {
            let id = s.u32() as usize;
            let ticks = s.u16();
            if id >= MAX_RANGE_UNITS
                || !(1..=RETRY).contains(&ticks)
                || result.cooldown.iter().any(|&(other, _)| id == other)
            {
                return None;
            }
            result.cooldown.push((id, ticks));
        }
        for i in 0..count + recent {
            let ttl = s.u16();
            let receipt_rim = match s.u8() {
                u8::MAX => None,
                dir @ 0..=5 => Some(Face {
                    dir,
                    cell: local(s),
                }),
                _ => return None,
            };
            let deferred = s.u8();
            let anchor_node = match s.u32() {
                u32::MAX => None,
                v if v < MAX_NODES => Some(v as usize),
                _ => return None,
            };
            if (i >= count) != (ttl > 0)
                || ttl > CONFIRM
                || deferred >= MAX_DEFER
                || (ttl > 0 && anchor_node.is_some())
            {
                return None;
            }
            let id = s.u32() as usize;
            let part = s.u32() as usize;
            let kind = match s.u8() {
                0 => AttackKind::Bind,
                1 => AttackKind::Bore,
                2 => AttackKind::Seize,
                _ => return None,
            };
            if id >= MAX_RANGE_UNITS
                || part > u8::MAX as usize
                || (part != 0 && !matches!(kind, AttackKind::Bind))
                || result
                    .active
                    .iter()
                    .chain(&result.recent)
                    .any(|a| a.id == id)
                || result.cooldown.iter().any(|&(other, _)| other == id)
            {
                return None;
            }
            let anchor = [s.i32(), s.i32(), s.i32()];
            let wait = s.u16();
            let lock = s.u16();
            let captured = match s.u8() {
                0 => false,
                1 => true,
                _ => return None,
            };
            let len = s.u32() as usize;
            if !(1..=SURFACE).contains(&len) || len > s.left() / 4 {
                return None;
            }
            let mut skin = Vec::with_capacity(len);
            for _ in 0..len {
                let face = Face {
                    cell: local(s),
                    dir: s.u8(),
                };
                if face.dir >= 6 || skin.contains(&face) {
                    return None;
                }
                skin.push(face);
            }
            let drilled = s.u32() as usize;
            let len = s.u32() as usize;
            if len > TUNNEL
                || len > s.left() / 3
                || drilled > len
                || (drilled == len && len > 0 && !(ttl == 1 && kind == AttackKind::Bore))
                || (ttl > 0 && !captured && ttl != 1)
                || (ttl > 0 && kind == AttackKind::Bore && (len == 0 || drilled != len))
                || (kind == AttackKind::Seize && (ttl > 0) != captured)
                || (matches!(kind, AttackKind::Bind) && len != 0)
                || (captured && lock == 0)
                || (lock != 0 && (!matches!(kind, AttackKind::Seize) || drilled + 1 != len))
            {
                return None;
            }
            let mut route = Vec::with_capacity(len);
            for _ in 0..len {
                let p = local(s);
                if route.last().is_some_and(|&q| !neighbours(q, p)) || route.contains(&p) {
                    return None;
                }
                route.push(p);
            }
            if route
                .first()
                .is_some_and(|&p| skin.last().map(|f| f.cell) != Some(p))
            {
                return None;
            }
            if receipt_rim.is_some_and(|f| {
                !captured
                    || drilled == 0
                    || skin[0].cell != route[0]
                    || shift(f.cell, f.dir) != Some(route[0])
            }) {
                return None;
            }
            let destination = if ttl == 0 {
                &mut result.active
            } else {
                &mut result.recent
            };
            destination.push(Strand {
                ttl,
                receipt_rim,
                deferred,
                anchor_node,
                id,
                part,
                kind,
                anchor,
                skin,
                route,
                drilled,
                wait,
                lock,
                captured,
            });
        }
        s.ok().then_some(result)
    }

    pub(in crate::blast) fn validate(&self, r: &BlastRange, mode: Attack, allied: bool) -> bool {
        if let Some(seed) = r.layout.as_ref().and_then(|l| l.colony) {
            if seed.allied != allied
                || std::mem::discriminant(&mode) != std::mem::discriminant(&seed.attack)
                || self.step_ticks != seed.step_ticks
                || self.seize_ticks != seed.seize_ticks
                || self.node_cursor > seed.max_nodes as usize
                || self.active.iter().chain(&self.recent).any(|a| {
                    a.anchor_node.is_some_and(|i| i >= seed.max_nodes as usize)
                })
            {
                return false;
            }
        }
        if matches!(mode, Attack::Off)
            && (!self.active.is_empty()
                || !self.recent.is_empty()
                || !self.cooldown.is_empty()
                || self.serial != 0)
        {
            return false;
        }
        if !(1..=1200).contains(&self.step_ticks)
            || !(1..=1200).contains(&self.seize_ticks)
            || self.unit_cursor >= r.units.len().max(1)
        {
            return false;
        }
        if self.cooldown.iter().any(|&(id, _)| id >= r.units.len()) {
            return false;
        }
        self.active.iter().chain(&self.recent).all(|a| {
            let Some(u) = r.units.get(a.id) else {
                return false;
            };
            let Some(body) = (if a.part == 0 {
                Some(&u.body)
            } else {
                u.body.segments.get(a.part - 1).map(|s| &s.body)
            }) else {
                return false;
            };
            if !matches!(
                (&mode, a.kind),
                (Attack::Mixed, _)
                    | (Attack::Bind, AttackKind::Bind)
                    | (Attack::Bore, AttackKind::Bore)
                    | (Attack::Seize, AttackKind::Seize)
            ) || a.captured != (r.allied(a.id) == allied)
                || r.unit_def(a.id).is_none()
            {
                return false;
            }
            let [x, y, z] = a.anchor.map(|v| v as u32);
            if !eligible(u.kind)
                || a.anchor.iter().any(|&v| v < 0)
                || !r.world.inside(x, y, z)
                || a.wait >= self.step_ticks
                || a.lock > self.seize_ticks
                || a.captured != (a.lock == self.seize_ticks)
                || a.skin.iter().any(|f| !inside(body, f.cell))
                || a.receipt_rim.is_some_and(|f| {
                    !inside(body, f.cell) || !same_frame(body, a.skin[0].cell, f.cell)
                })
                || a.route
                    .iter()
                    .any(|&p| !inside(body, p) || !same_frame(body, a.skin[0].cell, p))
                || a.route.last().is_some_and(|&p| !in_core(body, p))
                || (matches!(a.kind, AttackKind::Seize)
                    && a.route[..a.drilled].iter().any(|&p| in_core(body, p)))
                || (a.ttl == 0 && a.route[..a.drilled].iter().any(|&p| occupied(body, p)))
            {
                return false;
            }
            // Faces on a common grid edge differ by two half-cell steps.
            // Verification is independent of damage that has already removed them.
            let centre = |f: Face| -> Cell {
                std::array::from_fn(|i| i32::from(f.cell[i]) * 2 + DIRS[f.dir as usize][i])
            };
            a.skin.windows(2).all(|w| {
                let (p, q) = (centre(w[0]), centre(w[1]));
                same_frame(body, w[0].cell, w[1].cell)
                    && (0..3).map(|i| p[i].abs_diff(q[i])).sum::<u32>() == 2
                    && w[0].dir != (w[1].dir ^ 1)
            })
        })
    }
}
