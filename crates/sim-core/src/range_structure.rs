//! Structural attachment is independent of subsystem health and drive orders.
use super::*;
use voxel::topo::unit::{core_connectivity, joint_connectivity, UnitVol};

const SMALL_SEG_CAP: usize = 64;

enum SupportOrder {
    Identity(usize),
    Small { len: usize, order: [u8; SMALL_SEG_CAP] },
    Large(Vec<usize>),
}

impl SupportOrder {
    fn len(&self) -> usize {
        match *self {
            Self::Identity(n) => n,
            Self::Small { len, .. } => len,
            Self::Large(ref v) => v.len(),
        }
    }

    fn get(&self, idx: usize) -> usize {
        match *self {
            Self::Identity(_) => idx,
            Self::Small { order, .. } => usize::from(order[idx]),
            Self::Large(ref v) => v[idx],
        }
    }

    fn is_reordered(&self) -> bool {
        !matches!(self, Self::Identity(_))
    }
}

enum ChildSet {
    Small(u64),
    Large(Vec<bool>),
}

impl ChildSet {
    fn has(&self, i: usize) -> bool {
        match *self {
            Self::Small(bits) => i < SMALL_SEG_CAP && (bits & (1u64 << i)) != 0,
            Self::Large(ref v) => v.get(i).copied().unwrap_or(false),
        }
    }
}

enum SupportChain {
    Small { len: usize, nodes: [u8; SMALL_SEG_CAP] },
    Large(Vec<usize>),
}

impl SupportChain {
    fn len(&self) -> usize {
        match *self {
            Self::Small { len, .. } => len,
            Self::Large(ref v) => v.len(),
        }
    }

    fn get(&self, idx: usize) -> usize {
        match *self {
            Self::Small { nodes, .. } => usize::from(nodes[idx]),
            Self::Large(ref v) => v[idx],
        }
    }
}

fn build_support_plan(n: usize, parent_of: impl Fn(usize) -> usize) -> (SupportOrder, ChildSet) {
    let mut has_forward = false;
    let mut children = if n <= SMALL_SEG_CAP {
        ChildSet::Small(0)
    } else {
        ChildSet::Large(vec![false; n])
    };
    for i in 0..n {
        let p = parent_of(i);
        if p > 0 && p <= n {
            let p_idx = p - 1;
            if p_idx != i {
                match &mut children {
                    ChildSet::Small(bits) => *bits |= 1u64 << p_idx,
                    ChildSet::Large(v) => v[p_idx] = true,
                }
            }
            if p_idx > i {
                has_forward = true;
            }
        }
    }
    if !has_forward {
        return (SupportOrder::Identity(n), children);
    }
    if n <= SMALL_SEG_CAP {
        let mut order = [0u8; SMALL_SEG_CAP];
        let mut order_len = 0usize;
        // 0 = unvisited, 1 = visiting, 2 = emitted.
        let mut state = [0u8; SMALL_SEG_CAP];
        let mut stack = [0u8; SMALL_SEG_CAP];
        for start in 0..n {
            if state[start] == 2 {
                continue;
            }
            let mut sp = 0usize;
            let mut cur = start;
            while state[cur] == 0 {
                state[cur] = 1;
                stack[sp] = cur as u8;
                sp += 1;
                let p = parent_of(cur);
                if p == 0 || p > n {
                    break;
                }
                let next = p - 1;
                if next == cur {
                    break;
                }
                cur = next;
            }
            while sp > 0 {
                sp -= 1;
                let node = usize::from(stack[sp]);
                state[node] = 2;
                order[order_len] = node as u8;
                order_len += 1;
            }
        }
        (
            SupportOrder::Small {
                len: order_len,
                order,
            },
            children,
        )
    } else {
        let mut order = Vec::with_capacity(n);
        let mut state = vec![0u8; n];
        let mut stack = Vec::new();
        for start in 0..n {
            if state[start] == 2 {
                continue;
            }
            stack.clear();
            let mut cur = start;
            while state[cur] == 0 {
                state[cur] = 1;
                stack.push(cur);
                let p = parent_of(cur);
                if p == 0 || p > n {
                    break;
                }
                let next = p - 1;
                if next == cur {
                    break;
                }
                cur = next;
            }
            while let Some(node) = stack.pop() {
                state[node] = 2;
                order.push(node);
            }
        }
        (SupportOrder::Large(order), children)
    }
}

fn build_support_chain(
    start: usize,
    n: usize,
    mut next_parent: impl FnMut(usize) -> Option<usize>,
) -> SupportChain {
    if n <= SMALL_SEG_CAP {
        let mut nodes = [0u8; SMALL_SEG_CAP];
        let mut len = 0usize;
        let mut visited = 0u64;
        let mut cur = start;
        while cur < n {
            let bit = 1u64 << cur;
            if visited & bit != 0 {
                break;
            }
            visited |= bit;
            nodes[len] = cur as u8;
            len += 1;
            let Some(next) = next_parent(cur) else {
                break;
            };
            cur = next;
        }
        SupportChain::Small { len, nodes }
    } else {
        let mut nodes = Vec::new();
        let mut visited = vec![false; n];
        let mut cur = start;
        while cur < n && !visited[cur] {
            visited[cur] = true;
            nodes.push(cur);
            let Some(next) = next_parent(cur) else {
                break;
            };
            cur = next;
        }
        SupportChain::Large(nodes)
    }
}

// A finite weld around the authored pivot, clamped for pivots just
// outside the volume (the sole's ankle is above its top surface).
pub(super) fn pivot_seed(seg: &voxel::unit::Segment) -> (u8, u8, u8) {
    let v = &seg.body.vol;
    let pivot = [seg.attach.pivot.0, seg.attach.pivot.1, seg.attach.pivot.2];
    let dims = [v.nx, v.ny, v.nz];
    let [x, y, z]: [u8; 3] =
        std::array::from_fn(|a| pivot[a].min(dims[a].saturating_sub(1)).saturating_sub(1));
    (x, y, z)
}

impl RangeUnit {
    pub(super) fn socketed(&self, i: usize) -> bool {
        self.body.segments[i]
            .body
            .joints
            .as_deref()
            .is_some_and(|j| !j.mount().is_empty())
    }
    pub(super) fn support_parent(&self, i: usize) -> usize {
        let seg = &self.body.segments[i];
        seg.body
            .joints
            .as_deref()
            .and_then(|j| j.mount_parent)
            .map_or(usize::from(seg.attach.parent), usize::from)
    }
    pub(super) fn leg_gone(&self, leg: &voxel::unit::Leg) -> bool {
        self.seg_gone[leg.thigh as usize]
            || [Some(leg.shin), leg.foot]
                .into_iter()
                .flatten()
                .any(|i| self.seg_gone[i as usize] && self.socketed(i as usize))
    }
    fn segment_support(
        &self,
        i: usize,
        parent_loose: Option<&UnitVol>,
        scratch: &mut CoreBufs,
        seeds: &mut Vec<[u8; 3]>,
    ) -> voxel::topo::unit::CoreReport {
        let seg = &self.body.segments[i];
        let seed = pivot_seed(seg);
        let Some(j) = seg.body.joints.as_deref() else {
            return core_connectivity(&seg.body.vol, scratch, seed, 3);
        };
        if j.mount().is_empty() {
            return joint_connectivity(&seg.body.vol, scratch, seed, 3, &[], j);
        }
        let parent = self.support_parent(i);
        seeds.clear();
        // Both occupied endpoints must belong to a continuous path to the
        // root. A touching skin or a detached part waiting for room cannot
        // carry a downstream hinge.
        for &(p, q) in j.mount() {
            let [qx, qy, qz] = q.map(usize::from);
            if !seg.body.vol.get(qx, qy, qz) {
                continue;
            }
            let [x, y, z] = p.map(usize::from);
            let attached = if parent != 0 {
                !self.seg_gone[parent - 1]
                    && self.body.segments[parent - 1].body.vol.get(x, y, z)
                    && !parent_loose.is_some_and(|mask| mask.get(x, y, z))
            } else {
                let v = &self.body.vol;
                let w = (z * usize::from(v.ny) + y) * usize::from(v.words) + x / 64;
                self.connectivity
                    .reached_cols()
                    .get(w)
                    .is_some_and(|bits| bits & (1u64 << (x % 64)) != 0)
            };
            if attached {
                seeds.push(q);
            }
        }
        if seeds.len() < usize::from(j.mount_min.max(1)) {
            seeds.clear();
        }
        joint_connectivity(&seg.body.vol, scratch, seed, 0, seeds, j)
    }
    fn loose(&self, i: usize, scratch: &CoreBufs) -> UnitVol {
        let mut mask = self.body.segments[i].body.vol.clone();
        if !self.seg_gone[i] {
            for (w, r) in mask.cols.iter_mut().zip(scratch.reached_cols()) {
                *w &= !r;
            }
        }
        mask
    }
    pub(super) fn segment_loose_mask(&self, i: usize) -> UnitVol {
        // Cold single-frame query for loading a partial extraction or testing
        // a gun mount. Walk the support chain iteratively from the top-most
        // live ancestor down to `i` so forward carriers work and each link is
        // evaluated once with shared buffers.
        if self.seg_gone[i] {
            return self.body.segments[i].body.vol.clone();
        }
        let n = self.body.segments.len();
        let chain = build_support_chain(i, n, |cur| {
            if !self.socketed(cur) {
                return None;
            }
            let parent = self.support_parent(cur);
            if parent == 0 || parent > n || self.seg_gone[parent - 1] {
                return None;
            }
            Some(parent - 1)
        });
        let mut scratch = CoreBufs::new();
        let mut seeds = Vec::new();
        let mut parent_loose: Option<UnitVol> = None;
        for step in (0..chain.len()).rev() {
            let seg_idx = chain.get(step);
            let status =
                self.segment_support(seg_idx, parent_loose.as_ref(), &mut scratch, &mut seeds);
            if seg_idx == i {
                return self.loose(i, &scratch);
            }
            parent_loose = (status.detached > 0).then(|| self.loose(seg_idx, &scratch));
        }
        self.loose(i, &scratch)
    }
    fn collect_segment_support(&mut self, section_unit: Option<usize>) {
        let want_drive = self.has_segment_drive();
        if section_unit.is_none() && !want_drive {
            return;
        }
        let seg_count = self.body.segments.len();
        if seg_count == 0 {
            return;
        }
        let (order, children) = build_support_plan(seg_count, |i| self.support_parent(i));
        let reordered = order.is_reordered();
        let mut gears = [(0u32, 0u32); 8];
        let mut gear_len = 0usize;
        if want_drive {
            if let Some(j) = self.body.joints.as_deref() {
                let reached = self.connectivity.reached_cols();
                for g in j.drive() {
                    if gear_len < gears.len() {
                        gears[gear_len] = (g.count(reached), g.total());
                        gear_len += 1;
                    }
                }
            }
        }
        let root_gear_len = gear_len;
        let mut seg_gears = [(0usize, 0usize, 0u32, 0u32); 8];
        let mut seg_gear_len = 0usize;
        let needs_chain = want_drive
            && (0..seg_count).any(|i| {
                self.support_parent(i) != 0
                    && self.body.segments[i]
                        .body
                        .joints
                        .as_deref()
                        .is_some_and(|j| !j.drive().is_empty())
            });
        let mut scratch = CoreBufs::new();
        let mut seeds = Vec::new();
        // Process parent before child globally (identity fast path for ordered
        // rigs). Store only partial breaks; intact links need no volume copy.
        let mut partial: Vec<(usize, UnitVol)> = Vec::new();
        let mut shed_any = false;
        for step in 0..order.len() {
            let i = order.get(step);
            let has_drive = want_drive
                && self.body.segments[i]
                    .body
                    .joints
                    .as_deref()
                    .is_some_and(|j| !j.drive().is_empty());
            let has_child = children.has(i);
            let socketed = !self.seg_gone[i] && self.socketed(i);
            if section_unit.is_none() {
                if !has_drive && !(needs_chain && has_child) {
                    continue;
                }
            } else if !socketed && !has_drive && !has_child && self.seg_sections[i].is_some() {
                continue;
            }
            if !self.seg_gone[i] {
                let parent = self.support_parent(i);
                let loose = if parent != 0 {
                    partial.iter().find(|(p, _)| *p == parent).map(|p| &p.1)
                } else {
                    None
                };
                let status = self.segment_support(i, loose, &mut scratch, &mut seeds);
                if section_unit.is_some() && socketed && status.attached == 0 {
                    self.shed(i);
                    shed_any = true;
                }
                if has_drive {
                    let j = self.body.segments[i].body.joints.as_deref().unwrap();
                    let attached = !self.seg_gone[i] && status.attached > 0;
                    for (local_idx, g) in j.drive().iter().enumerate() {
                        let c = if attached {
                            g.count(scratch.reached_cols())
                        } else {
                            0
                        };
                        if reordered {
                            if root_gear_len + seg_gear_len < gears.len() {
                                seg_gears[seg_gear_len] = (i, local_idx, c, g.total());
                                seg_gear_len += 1;
                            }
                        } else if gear_len < gears.len() {
                            gears[gear_len] = (c, g.total());
                            gear_len += 1;
                        }
                    }
                }
                if section_unit.is_none() {
                    if needs_chain && has_child && (status.attached == 0 || status.detached > 0) {
                        let mask = if status.attached == 0 {
                            self.body.segments[i].body.vol.clone()
                        } else {
                            self.loose(i, &scratch)
                        };
                        partial.push((i + 1, mask));
                    }
                    continue;
                }
                if status.detached == 0 {
                    continue;
                }
            } else {
                if has_drive {
                    let j = self.body.segments[i].body.joints.as_deref().unwrap();
                    for (local_idx, g) in j.drive().iter().enumerate() {
                        if reordered {
                            if root_gear_len + seg_gear_len < gears.len() {
                                seg_gears[seg_gear_len] = (i, local_idx, 0, g.total());
                                seg_gear_len += 1;
                            }
                        } else if gear_len < gears.len() {
                            gears[gear_len] = (0, g.total());
                            gear_len += 1;
                        }
                    }
                }
                if section_unit.is_none() || self.body.segments[i].body.solid_count() == 0 {
                    continue;
                }
            }
            let mask = self.loose(i, &scratch);
            if !self.seg_gone[i] && has_child {
                partial.push((i + 1, mask.clone()));
            }
            if let Some(id) = section_unit {
                if self.seg_sections[i].is_none() {
                    self.seg_sections[i] = Some(crate::damage::SectionJob::new(id as u32, 0, mask));
                }
            }
        }
        if want_drive {
            if shed_any {
                self.refresh_segment_drive();
                return;
            }
            if reordered && seg_gear_len > 0 {
                seg_gears[..seg_gear_len]
                    .sort_unstable_by_key(|&(seg, local, _, _)| (seg, local));
                for &(_, _, c, total) in &seg_gears[..seg_gear_len] {
                    if gear_len < gears.len() {
                        gears[gear_len] = (c, total);
                        gear_len += 1;
                    }
                }
            }
            self.integrity_model
                .apply_linked_drive(&mut self.integrity, &gears[..gear_len]);
        }
    }
    pub(super) fn refresh_segment_sections(&mut self, id: usize) {
        self.collect_segment_support(Some(id));
    }
    pub(super) fn refresh_segment_drive(&mut self) {
        self.collect_segment_support(None);
    }
    pub(super) fn section_holds(&self, part: usize, cell: [u8; 3]) -> bool {
        let job = if part == 0 {
            self.section.as_ref()
        } else {
            self.seg_sections.get(part - 1).and_then(Option::as_ref)
        };
        job.is_some_and(|j| j.holds(cell))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect_order(order: &SupportOrder) -> Vec<usize> {
        (0..order.len()).map(|k| order.get(k)).collect()
    }

    #[test]
    fn ordered_rig_uses_identity_fast_path_and_tracks_children() {
        let parents = [0usize, 1, 2, 0];
        let (order, children) = build_support_plan(parents.len(), |i| parents[i]);
        assert!(!order.is_reordered());
        assert_eq!(collect_order(&order), vec![0, 1, 2, 3]);
        assert!(children.has(0));
        assert!(children.has(1));
        assert!(!children.has(2));
        assert!(!children.has(3));
    }

    #[test]
    fn walker04_forward_carriers_order_parents_before_children_and_flag_has_child() {
        // 30 segments (frames 1..=30): arms at seg 10,14,18,22 carried by frames 27,28,29,30.
        let mut parents = [0usize; 30];
        for (arm_seg, carrier_frame) in [(10usize, 27usize), (14, 28), (18, 29), (22, 30)] {
            parents[arm_seg] = carrier_frame;
            parents[arm_seg + 1] = arm_seg + 1;
            parents[arm_seg + 2] = arm_seg + 2;
            parents[arm_seg + 3] = arm_seg + 3;
        }
        let (order, children) = build_support_plan(parents.len(), |i| parents[i]);
        assert!(order.is_reordered());
        let seq = collect_order(&order);
        assert_eq!(seq.len(), 30);

        let mut pos = [0usize; 30];
        for (idx, &seg) in seq.iter().enumerate() {
            pos[seg] = idx;
        }
        for (seg, &p) in parents.iter().enumerate() {
            if p != 0 {
                assert!(
                    pos[p - 1] < pos[seg],
                    "carrier seg {} must precede child seg {}",
                    p - 1,
                    seg
                );
            }
        }
        for carrier_seg in 26..30 {
            assert!(children.has(carrier_seg));
        }
        for arm_seg in [10, 14, 18, 22] {
            assert!(children.has(arm_seg));
            assert!(children.has(arm_seg + 1));
            assert!(children.has(arm_seg + 2));
            assert!(!children.has(arm_seg + 3));
        }
    }

    #[test]
    fn multi_hop_forward_chain_and_defensive_cycles_are_safe() {
        // seg 0 -> seg 2 -> seg 1 -> seg 3 -> root
        let parents = [3usize, 4, 2, 0];
        let (order, children) = build_support_plan(parents.len(), |i| parents[i]);
        assert!(order.is_reordered());
        assert_eq!(collect_order(&order), vec![3, 1, 2, 0]);
        assert!(!children.has(0));
        assert!(children.has(1));
        assert!(children.has(2));
        assert!(children.has(3));

        // Defensive cycle (0 <-> 1) plus self (2) and out-of-range (3 -> 99) must not hang.
        let cyclic = [2usize, 1, 3, 99];
        let (cyc_order, _) = build_support_plan(cyclic.len(), |i| cyclic[i]);
        let mut sorted = collect_order(&cyc_order);
        sorted.sort_unstable();
        assert_eq!(sorted, vec![0, 1, 2, 3]);
    }

    #[test]
    fn large_rig_above_64_segments_orders_forward_carrier() {
        let mut parents = vec![0usize; 70];
        parents[5] = 69; // seg 5 carried by seg 68 (frame 69)
        parents[6] = 6; // seg 6 carried by seg 5 (frame 6)
        let (order, children) = build_support_plan(parents.len(), |i| parents[i]);
        assert!(order.is_reordered());
        let seq = collect_order(&order);
        assert_eq!(seq.len(), 70);
        let p68 = seq.iter().position(|&s| s == 68).unwrap();
        let p5 = seq.iter().position(|&s| s == 5).unwrap();
        let p6 = seq.iter().position(|&s| s == 6).unwrap();
        assert!(p68 < p5 && p5 < p6);
        assert!(children.has(68));
        assert!(children.has(5));
        assert!(!children.has(6));
    }

    #[test]
    fn support_chain_walks_forward_ancestors_and_stops_on_cycles() {
        // Forearm seg 11 -> upper arm seg 10 -> carrier seg 26 -> root.
        let mut parents = [0usize; 30];
        parents[10] = 27;
        parents[11] = 11;
        let chain = build_support_chain(11, parents.len(), |cur| {
            let p = parents[cur];
            (p != 0 && p <= parents.len()).then_some(p - 1)
        });
        let top_down: Vec<usize> = (0..chain.len()).rev().map(|k| chain.get(k)).collect();
        assert_eq!(top_down, vec![26, 10, 11]);

        // Cycle 0 -> 1 -> 0 terminates after visiting each link once.
        let cyc = [2usize, 1];
        let cyc_chain = build_support_chain(0, cyc.len(), |cur| Some(cyc[cur] - 1));
        assert_eq!(cyc_chain.len(), 2);
        assert_eq!(cyc_chain.get(0), 0);
        assert_eq!(cyc_chain.get(1), 1);
    }
}
