//! Bind mechanical connections to immutable rest grids, once per design.
//! These are topology only. The normal ledger, edits, section work,
//! fragmentation and contacts remain the sole owners of physical matter.
use super::{RangeUnit, RangeUnitKind};
use modding::assembly::{Assembly, Grid};
use std::sync::{Arc, OnceLock};
use voxel::impact::Cell;
use voxel::topo::joints::Joints;
use voxel::topo::unit::{joint_connectivity, CoreBufs};
use voxel::unit::UnitBody;

pub(super) type Plan = Vec<(usize, Arc<Joints>)>;

fn local(b: &UnitBody, frame: usize) -> Result<&UnitBody, String> {
    if frame == 0 {
        return Ok(b);
    }
    b.segments
        .get(frame - 1)
        .map(|s| &s.body)
        .ok_or_else(|| "unknown joint frame".into())
}

fn bind_grid(root: &UnitBody, grid: &Grid) -> Result<Arc<Joints>, String> {
    let frame = usize::from(grid.frame);
    let b = local(root, frame)?;
    let v = &b.vol;
    let dims = [v.nx, v.ny, v.nz];
    if b.mm != grid.mm || v.solid_and_hash().1 != grid.shape {
        return Err(format!("assembly {} needs a new bake", grid.base));
    }
    let mut owners = vec![0; v.voxels()];
    let mut names = vec![grid.base.clone()];
    for (name, boxes) in &grid.parts {
        let id = names.len() as u8;
        names.push(name.clone());
        for &(lo, hi) in boxes {
            if !(0..3).all(|a| lo[a] < hi[a] && hi[a] <= dims[a]) {
                return Err("assembly box outside grid".into());
            }
            for z in lo[2]..hi[2] {
                for y in lo[1]..hi[1] {
                    let row =
                        (usize::from(z) * usize::from(v.ny) + usize::from(y)) * usize::from(v.nx);
                    for slot in &mut owners[row + usize::from(lo[0])..row + usize::from(hi[0])] {
                        if *slot != 0 {
                            return Err("overlapping assembly boxes".into());
                        }
                        *slot = id;
                    }
                }
            }
        }
    }
    let mut bound = Joints::bind(v, names, owners, grid.pins.clone(), grid.sockets.clone())?;
    bound.release_base = grid.release_base;
    if !grid.retention.is_empty() {
        bound.bind_retention(v, &grid.retention)?;
    }
    if !grid.drive.is_empty() {
        bound.bind_drive(v, &grid.drive)?;
    }
    let j = Arc::new(bound);
    if frame != 0 {
        let a = &root.segments[frame - 1].attach;
        let parent = local(root, usize::from(a.parent))?;
        let pv = &parent.vol;
        let at = [a.at.0, a.at.1, a.at.2];
        let pivot = [a.pivot.0, a.pivot.1, a.pivot.2];
        for &(p, q) in j.mount() {
            let dist: i32 = (0..3)
                .map(|i| {
                    (i32::from(p[i]) - i32::from(q[i]) - i32::from(at[i]) + i32::from(pivot[i]))
                        .abs()
                })
                .sum();
            if usize::from(a.parent) >= frame
                || parent.mm != b.mm
                || dist != 1
                || p[0] >= pv.nx
                || p[1] >= pv.ny
                || p[2] >= pv.nz
                || !pv.get(usize::from(p[0]), usize::from(p[1]), usize::from(p[2]))
            {
                return Err(
                    "joint sockets need adjacent occupied cells in parent and child".into(),
                );
            }
        }
        let sockets: Vec<Cell> = j.mount().iter().map(|&(_, q)| q).collect();
        let seed = super::structure::pivot_seed(&root.segments[frame - 1]);
        let report = joint_connectivity(
            v,
            &mut CoreBufs::new(),
            seed,
            if sockets.is_empty() { 3 } else { 0 },
            &sockets,
            &j,
        );
        if !report.core_alive || report.detached != 0 {
            return Err(format!("unsupported segment {}", grid.base));
        }
    } else {
        let probe = joint_connectivity(v, &mut CoreBufs::new(), b.core, b.core_size, &[], &j);
        if !probe.core_alive || probe.detached != 0 {
            return Err(format!("unsupported hull {}", grid.base));
        }
    }
    Ok(j)
}

fn compile(root: &UnitBody, spec: &Assembly) -> Result<Plan, String> {
    if !spec.valid() {
        return Err("invalid assembly plan".into());
    }
    for g in spec.grids.iter().filter(|g| g.frame != 0) {
        let p = root
            .segments
            .get(usize::from(g.frame) - 1)
            .ok_or("unknown assembly child frame")?
            .attach
            .parent;
        if !spec.grids.iter().any(|parent| parent.frame == p) {
            return Err("joint parent missing from assembly".into());
        }
    }
    spec.grids
        .iter()
        .map(|g| Ok((usize::from(g.frame), bind_grid(root, g)?)))
        .collect()
}

fn apply(body: &mut UnitBody, plan: &[(usize, Arc<Joints>)]) {
    for &(frame, ref joints) in plan {
        let local = if frame == 0 {
            &mut *body
        } else {
            &mut body.segments[frame - 1].body
        };
        local.joints = Some(joints.clone());
    }
}

#[cfg(feature = "foundry")]
pub(super) fn foundry_plan(
    body: &UnitBody,
    def: &modding::foundry::Body,
) -> Result<Plan, String> {
    foundry_joints::compile(body, def)
}

pub(super) fn imported(body: &mut UnitBody, spec: &Assembly) -> Result<(), String> {
    let plan = compile(body, spec)?;
    apply(body, &plan);
    Ok(())
}

fn body_matches_spec(root: &UnitBody, spec: &Assembly) -> bool {
    if !spec.valid() {
        return false;
    }
    spec.grids.iter().all(|g| {
        local(root, usize::from(g.frame))
            .is_ok_and(|b| b.mm == g.mm && b.vol.solid_and_hash().1 == g.shape)
    })
}

fn classic_skoba_fallback_plan(body: &UnitBody, spec: Option<&Assembly>, form: u8) -> Plan {
    let base = spec
        .and_then(|s| s.grids.iter().find(|g| g.frame == 0))
        .map(|g| format!("{}:form{form}", g.base))
        .unwrap_or_else(|| format!("skoba:form{form}"));
    let bound = Joints::bind(
        &body.vol,
        vec![base],
        vec![0; body.vol.voxels()],
        Vec::new(),
        Vec::new(),
    )
    .expect("classic skoba variant fallback joints");
    let probe = joint_connectivity(
        &body.vol,
        &mut CoreBufs::new(),
        body.core,
        body.core_size,
        &[],
        &bound,
    );
    assert!(
        probe.core_alive && probe.detached == 0,
        "unsupported classic skoba variant {form} hull"
    );
    vec![(0, Arc::new(bound))]
}

fn classic_skoba_plan_for_body(body: &UnitBody, spec: &Assembly, form: u8) -> Plan {
    if form == 0 || body_matches_spec(body, spec) {
        let mut plan = compile(body, spec).expect("registered mechanical joints");
        stock_rig::extend_plan(body, &mut plan).expect("stock rig mechanical joints");
        return plan;
    }
    classic_skoba_fallback_plan(body, Some(spec), form)
}

/// Classic (non-Foundry) stock joint plan for `SkobaDrone` form `0` (open),
/// `1` (compact), or `2` (cargo).
///
/// `modding::assembly::stock(RangeUnitKind::SkobaDrone)` and `stock_rig` only
/// carry a single open-form schema (shape-locked to form `0`) and lack schemas
/// for compact and cargo variants. Each form slot initializes from its own
/// canonical `voxel::unit::skoba*` body so linking a compact or cargo drone
/// first never fails or poisons the open-form cache. When a variant does not
/// match the stock open schema, this falls back to a cached single-part
/// monolithic root `Joints` bound to the variant's own grid (no pins, sockets,
/// retention, or drive): physically consistent with classic unjointed hull
/// connectivity while never applying open joints to a mismatching variant and
/// keeping linked state intact across `0 -> 1/2 -> 0` form swaps.
pub(in crate::blast) fn classic_skoba_plan(form: u8) -> Option<&'static [(usize, Arc<Joints>)]> {
    static SKOBA_CACHE: [OnceLock<Plan>; 3] = [const { OnceLock::new() }; 3];
    let idx = usize::from(form);
    if idx >= SKOBA_CACHE.len() {
        return None;
    }
    let spec = modding::assembly::stock(RangeUnitKind::SkobaDrone)?;
    let plan = SKOBA_CACHE[idx].get_or_init(|| {
        let body = match form {
            0 => voxel::unit::skoba(),
            1 => voxel::unit::skoba_drone(true),
            2 => voxel::unit::skoba_with_cargo(),
            _ => unreachable!("validated Skoba form"),
        };
        classic_skoba_plan_for_body(&body, spec, form)
    });
    Some(plan.as_slice())
}

impl RangeUnit {
    /// Only call on newly instantiated stock bodies. Arbitrary user bodies
    /// bring their own validated data even when they use the same unit kind.
    pub(super) fn link_stock(&mut self) {
        // Pre-84 construction sites continue printing the clipped, unjointed
        // hull. Restore reconstructs that same grid without a stock rig.
        // Neither the current classic plan nor the Foundry plan fits it.
        if self.kind == RangeUnitKind::GrebenStorage && !self.full_greben() {
            return;
        }
        #[cfg(feature = "foundry")]
        {
            let plan = if self.kind == RangeUnitKind::SkobaDrone {
                super::foundry::skoba_plan(self.skoba_form)
            } else {
                super::foundry::plan(self.kind)
            };
            if let Some(plan) = plan {
                apply(&mut self.body, plan);
                if plan.iter().any(|(_, j)| !j.drive().is_empty()) {
                    self.update_response();
                }
                return;
            }
        }
        if self.kind == RangeUnitKind::SkobaDrone {
            let Some(plan) = classic_skoba_plan(self.skoba_form) else {
                return;
            };
            apply(&mut self.body, plan);
            if plan.iter().any(|(_, j)| !j.drive().is_empty()) {
                self.update_response();
            }
            return;
        }
        static CACHE: [OnceLock<Plan>; RangeUnitKind::COUNT] =
            [const { OnceLock::new() }; RangeUnitKind::COUNT];
        let Some(spec) = modding::assembly::stock(self.kind) else {
            return;
        };
        if let Some(root) = spec.grids.iter().find(|g| g.frame == 0) {
            if self.body.mm != root.mm || self.body.vol.solid_and_hash().1 != root.shape {
                return;
            }
        }
        let plan = CACHE[self.kind.index()].get_or_init(|| {
            let mut plan = compile(&self.body, spec).expect("registered mechanical joints");
            stock_rig::extend_plan(&self.body, &mut plan).expect("stock rig mechanical joints");
            plan
        });
        apply(&mut self.body, plan);
        if plan.iter().any(|(_, j)| !j.drive().is_empty()) {
            self.update_response();
        }
    }
}

#[cfg(feature = "foundry")]
#[path = "range_foundry_joints.rs"]
mod foundry_joints;

#[path = "range_stock_rig.rs"]
mod stock_rig;

#[cfg(test)]
#[path = "range_assembly_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "range_assembly_cost.rs"]
mod cost;

#[cfg(test)]
mod skoba_classic_tests {
    use super::*;

    #[test]
    fn classic_skoba_variant_fallback_is_load_order_independent() {
        // Resolve compact and cargo before open to guard against classic cache
        // load-order failures.
        let p1 = classic_skoba_plan(1);
        let p2 = classic_skoba_plan(2);
        let p0 = classic_skoba_plan(0);
        assert!(classic_skoba_plan(3).is_none());

        let compact = voxel::unit::skoba_drone(true);
        let cargo = voxel::unit::skoba_with_cargo();
        let fb1 = classic_skoba_fallback_plan(&compact, None, 1);
        let fb2 = classic_skoba_fallback_plan(&cargo, None, 2);
        assert_eq!(fb1.len(), 1);
        assert_eq!(fb1[0].0, 0);
        assert!(fb1[0].1.drive().is_empty());
        assert_eq!(fb2.len(), 1);
        assert_eq!(fb2[0].0, 0);
        assert!(fb2[0].1.drive().is_empty());

        if let Some(spec) = modding::assembly::stock(RangeUnitKind::SkobaDrone) {
            let open = voxel::unit::skoba();
            assert!(body_matches_spec(&open, spec));
            assert!(!body_matches_spec(&compact, spec));
            assert!(!body_matches_spec(&cargo, spec));

            let p0 = p0.expect("classic open skoba plan");
            let p1 = p1.expect("classic compact skoba fallback plan");
            let p2 = p2.expect("classic cargo skoba fallback plan");
            assert!(!Arc::ptr_eq(&p0[0].1, &p1[0].1));
            assert!(!Arc::ptr_eq(&p0[0].1, &p2[0].1));
            assert!(!Arc::ptr_eq(&p1[0].1, &p2[0].1));
        } else {
            assert!(p0.is_none());
            assert!(p1.is_none());
            assert!(p2.is_none());
        }

        if let Some(other_spec) = RangeUnitKind::ALL.into_iter().find_map(modding::assembly::stock)
        {
            assert!(!body_matches_spec(&compact, other_spec));
            assert!(!body_matches_spec(&cargo, other_spec));
            let c1 = classic_skoba_plan_for_body(&compact, other_spec, 1);
            let c2 = classic_skoba_plan_for_body(&cargo, other_spec, 2);
            assert_eq!(c1.len(), 1);
            assert_eq!(c2.len(), 1);
            assert!(c1[0].1.drive().is_empty());
            assert!(c2[0].1.drive().is_empty());
        }
    }
}
