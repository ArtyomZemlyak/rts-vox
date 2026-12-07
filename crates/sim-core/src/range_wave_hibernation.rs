//! Domain-local wave hibernation for deferred `Explosion` contacts (`ADR-918`).
//!
//! When an explosion's capture and frontier heap (`wave.finished()`) are complete
//! and a full fair contact pass (`budget >= pending.len()`) leaves every pending
//! cell parked at the exact same deferred `(contact_cursor, body_cursor)` with
//! zero voxel, claim, dent, unit, or energy mutations, subsequent ticks skip
//! parallel `advance_frontier` / `read_contacts` and serial narrow-phase body/world
//! queries while the wave's domain-local chunk/dig/claim digests, pool room (if a
//! room/claim refusal occurred), and frozen contact-slot unit geometry remain
//! unchanged. `WaveHibernationSaved` is persisted in conditional snapshot envelope
//! `92`, and `restore()` quietly rebases the derived digests to the loaded world.
use super::*;

const HIB_REFUSED_BODY_ROOM: u8 = 1 << 0;
const HIB_REFUSED_GROUND_ROOM: u8 = 1 << 1;
const HIB_REFUSED_CLAIM_LIMIT: u8 = 1 << 2;
const HIB_SAVED_GROUND_NONZERO: u8 = 1 << 3;
const HIB_ALL_FLAGS: u8 = HIB_REFUSED_BODY_ROOM
    | HIB_REFUSED_GROUND_ROOM
    | HIB_REFUSED_CLAIM_LIMIT
    | HIB_SAVED_GROUND_NONZERO;

#[inline]
fn fnv_mix(h: u64, v: u64) -> u64 {
    (h ^ v).wrapping_mul(0x1000_0000_01b3)
}

#[derive(Clone)]
struct ContactUnitStamp {
    actor: u32,
    geom_rev: u64,
    root_edit_rev: u64,
    seg_edit_revs: Vec<u64>,
    seg_gone: Vec<bool>,
    damage_and_section_digest: u64,
}

impl ContactUnitStamp {
    fn of(actor: usize, u: &RangeUnit) -> Self {
        Self {
            actor: actor as u32,
            geom_rev: u.geom_rev,
            root_edit_rev: u.body.edit_rev(),
            seg_edit_revs: u.body.segments.iter().map(|s| s.body.edit_rev()).collect(),
            seg_gone: u.seg_gone.clone(),
            damage_and_section_digest: Self::compute_damage_and_section_digest(u),
        }
    }

    fn compute_damage_and_section_digest(u: &RangeUnit) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        h = fnv_mix(h, u.revision);
        h = fnv_mix(h, u.dents.len() as u64);
        for (&cell, &work) in &u.dents {
            let packed =
                u64::from(cell[0]) | (u64::from(cell[1]) << 8) | (u64::from(cell[2]) << 16);
            h = fnv_mix(h, packed);
            h = fnv_mix(h, u64::from(work));
        }
        h = fnv_mix(h, u.seg_dents.len() as u64);
        for (&(seg, cell), &work) in &u.seg_dents {
            let packed = u64::from(seg)
                | (u64::from(cell[0]) << 8)
                | (u64::from(cell[1]) << 16)
                | (u64::from(cell[2]) << 24);
            h = fnv_mix(h, packed);
            h = fnv_mix(h, u64::from(work));
        }
        let has_sections = u.section.is_some() || u.seg_sections.iter().any(Option::is_some);
        h = fnv_mix(h, u64::from(has_sections));
        if has_sections {
            let mut blob = fx::blob::Blob::new();
            blob.bool(u.section.is_some());
            if let Some(job) = &u.section {
                job.save_cut(&mut blob);
            }
            for job in &u.seg_sections {
                blob.bool(job.is_some());
                if let Some(job) = job {
                    job.save_cut(&mut blob);
                }
            }
            for &b in &blob.v {
                h = fnv_mix(h, u64::from(b));
            }
        }
        h
    }

    fn matches(&self, u: &RangeUnit) -> bool {
        self.geom_rev == u.geom_rev
            && self.root_edit_rev == u.body.edit_rev()
            && self.seg_gone == u.seg_gone
            && self.seg_edit_revs.len() == u.body.segments.len()
            && self
                .seg_edit_revs
                .iter()
                .zip(&u.body.segments)
                .all(|(&rev, seg)| rev == seg.body.edit_rev())
            && self.damage_and_section_digest == Self::compute_damage_and_section_digest(u)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WaveHibernationSaved {
    pub flags: u8,
    pub saved_room: u32,
    pub saved_ground_room: u32,
    pub adm_body_unaffordable: u64,
    pub adm_body_deferred: u64,
    pub adm_ground_unaffordable: u64,
    pub adm_ground_deferred: [u64; 3],
    pub adm_ground_frame: u64,
    pub adm_wave_geometry_013: [u64; 3],
    pub adm_wave_ground_only: [u64; 2],
    pub energy_and_tuning_digest: u64,
}

impl WaveHibernationSaved {
    pub(crate) const WIRE_BYTES: usize = 1 + 4 + 4 + 13 * 8;

    #[inline]
    pub(crate) fn refused_body_room(&self) -> bool {
        self.flags & HIB_REFUSED_BODY_ROOM != 0
    }
    #[inline]
    pub(crate) fn refused_ground_room(&self) -> bool {
        self.flags & HIB_REFUSED_GROUND_ROOM != 0
    }
    #[inline]
    pub(crate) fn refused_claim_limit(&self) -> bool {
        self.flags & HIB_REFUSED_CLAIM_LIMIT != 0
    }
    #[inline]
    pub(crate) fn saved_ground_nonzero(&self) -> bool {
        self.flags & HIB_SAVED_GROUND_NONZERO != 0
    }

    pub(crate) fn save(&self, b: &mut fx::blob::Blob) {
        b.u8(self.flags);
        b.u32(self.saved_room);
        b.u32(self.saved_ground_room);
        b.u64(self.adm_body_unaffordable);
        b.u64(self.adm_body_deferred);
        b.u64(self.adm_ground_unaffordable);
        for v in self.adm_ground_deferred {
            b.u64(v);
        }
        b.u64(self.adm_ground_frame);
        for v in self.adm_wave_geometry_013 {
            b.u64(v);
        }
        for v in self.adm_wave_ground_only {
            b.u64(v);
        }
        b.u64(self.energy_and_tuning_digest);
    }

    pub(crate) fn load(s: &mut fx::blob::Scan) -> Option<Self> {
        if s.left() < Self::WIRE_BYTES {
            return None;
        }
        let flags = s.u8();
        if flags & !HIB_ALL_FLAGS != 0 {
            return None;
        }
        let saved_room = s.u32();
        let saved_ground_room = s.u32();
        let expected_ground = u32::from(flags & HIB_SAVED_GROUND_NONZERO != 0);
        if (flags & HIB_REFUSED_BODY_ROOM == 0 && saved_room != 0)
            || (flags & HIB_REFUSED_CLAIM_LIMIT == 0 && expected_ground != 0)
            || saved_ground_room != expected_ground
        {
            return None;
        }
        Some(Self {
            flags,
            saved_room,
            saved_ground_room,
            adm_body_unaffordable: s.u64(),
            adm_body_deferred: s.u64(),
            adm_ground_unaffordable: s.u64(),
            adm_ground_deferred: std::array::from_fn(|_| s.u64()),
            adm_ground_frame: s.u64(),
            adm_wave_geometry_013: std::array::from_fn(|_| s.u64()),
            adm_wave_ground_only: std::array::from_fn(|_| s.u64()),
            energy_and_tuning_digest: s.u64(),
        })
    }
}

#[derive(Clone)]
pub(crate) struct WaveHibernation {
    pub(crate) saved: WaveHibernationSaved,
    world_domain_digest: u64,
    claim_domain_digest: u64,
    roster_size_digest: u64,
    contact_units: Vec<ContactUnitStamp>,
}

pub(crate) struct WaveHibernationProbe {
    pending_len: usize,
    world_queued: usize,
    transfers_queued: usize,
    wave_queued: usize,
    dents_len: usize,
    changed_len: usize,
    claims_len: usize,
    energy_before: u64,
    adm_before: matter::AdmissionProfile,
    cursors_before: Vec<([i32; 3], (usize, usize))>,
}

impl WaveHibernationProbe {
    pub(super) fn begin(
        e: &Explosion,
        w: &World,
        dents: &SurfaceWork,
        changed: &[[i32; 3]],
        m: &matter::Matter,
    ) -> Self {
        let mut cursors_before: Vec<([i32; 3], (usize, usize))> = e
            .pending
            .iter()
            .enumerate()
            .map(|(idx, hit)| {
                let cur = if idx == 0 {
                    (e.contact_cursor, e.body_cursor)
                } else {
                    e.contact_resumes
                        .get(&hit.cell)
                        .copied()
                        .unwrap_or_default()
                };
                (hit.cell, cur)
            })
            .collect();
        cursors_before.sort_unstable_by_key(|&(cell, _)| cell);
        Self {
            pending_len: e.pending.len(),
            world_queued: w.queued(),
            transfers_queued: w.transfers_queued(),
            wave_queued: e.queued,
            dents_len: dents.len(),
            changed_len: changed.len(),
            claims_len: m.debris.claims(),
            energy_before: m.remaining_mj,
            adm_before: m.admission,
            cursors_before,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn finish(
        self,
        e: &mut Explosion,
        w: &World,
        all_units: &[RangeUnit],
        dents: &SurfaceWork,
        changed: &[[i32; 3]],
        c: &ExplosionConfig,
        m: &matter::Matter,
        saved_room: u32,
    ) {
        if e.step_mutated
            || e.capturing()
            || !e.wave.finished()
            || e.pending.is_empty()
            || e.pending.len() != self.pending_len
            || w.queued() != self.world_queued
            || w.transfers_queued() != self.transfers_queued
            || e.queued != self.wave_queued
            || dents.len() != self.dents_len
            || changed.len() != self.changed_len
            || m.debris.claims() != self.claims_len
            || m.remaining_mj != self.energy_before
        {
            return;
        }
        let adm_after = m.admission;
        if adm_after.body[0] != self.adm_before.body[0]
            || adm_after.ground[0] != self.adm_before.ground[0]
            || adm_after.pulverized != self.adm_before.pulverized
        {
            return;
        }
        for (idx, hit) in e.pending.iter().enumerate() {
            let cur = if idx == 0 {
                (e.contact_cursor, e.body_cursor)
            } else {
                e.contact_resumes
                    .get(&hit.cell)
                    .copied()
                    .unwrap_or_default()
            };
            let Ok(pos) = self
                .cursors_before
                .binary_search_by_key(&hit.cell, |&(cell, _)| cell)
            else {
                return;
            };
            if self.cursors_before[pos].1 != cur {
                return;
            }
        }
        let reserve = if m.ground_waits { 0 } else { m.hull_reserve };
        let raw_ground_room = saved_room.saturating_sub(reserve);
        let adm_body_deferred = adm_after.body[2] - self.adm_before.body[2];
        let adm_ground_deferred = [
            adm_after.ground[2] - self.adm_before.ground[2],
            adm_after.ground[3] - self.adm_before.ground[3],
            adm_after.ground[4] - self.adm_before.ground[4],
        ];
        let mut flags = 0u8;
        if adm_body_deferred > 0 {
            flags |= HIB_REFUSED_BODY_ROOM;
        }
        if adm_ground_deferred[0] > 0 {
            flags |= HIB_REFUSED_GROUND_ROOM;
        }
        if adm_ground_deferred[1] > 0 {
            flags |= HIB_REFUSED_CLAIM_LIMIT;
            if raw_ground_room > 0 {
                flags |= HIB_SAVED_GROUND_NONZERO;
            }
        }
        // Canonicalize room fields when unused so unrelated pool/thermal fluctuations
        // on dig-blocked waves never change `WaveHibernationSaved` or `state_hash()`.
        let canonical_room = if flags & HIB_REFUSED_BODY_ROOM != 0 {
            saved_room
        } else {
            0
        };
        let canonical_ground_room = u32::from(flags & HIB_SAVED_GROUND_NONZERO != 0);
        let saved = WaveHibernationSaved {
            flags,
            saved_room: canonical_room,
            saved_ground_room: canonical_ground_room,
            adm_body_unaffordable: adm_after.body[1] - self.adm_before.body[1],
            adm_body_deferred,
            adm_ground_unaffordable: adm_after.ground[1] - self.adm_before.ground[1],
            adm_ground_deferred,
            adm_ground_frame: adm_after.ground[5] - self.adm_before.ground[5],
            adm_wave_geometry_013: [
                adm_after.wave_geometry[0] - self.adm_before.wave_geometry[0],
                adm_after.wave_geometry[1] - self.adm_before.wave_geometry[1],
                adm_after.wave_geometry[3] - self.adm_before.wave_geometry[3],
            ],
            adm_wave_ground_only: std::array::from_fn(|k| {
                adm_after.wave_ground_only[k] - self.adm_before.wave_ground_only[k]
            }),
            energy_and_tuning_digest: compute_energy_and_tuning_digest(e, c, m, m.remaining_mj),
        };
        e.rebase_hibernation_from_saved(saved, w, m, all_units);
    }
}

fn compute_energy_and_tuning_digest(
    e: &Explosion,
    c: &ExplosionConfig,
    m: &matter::Matter,
    wave_energy: u64,
) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    h = fnv_mix(h, wave_energy);
    h = fnv_mix(h, e.body_energy_mj.unwrap_or(u64::MAX));
    h = fnv_mix(h, u64::from(e.nuclear_ground));
    h = fnv_mix(h, u64::from(c.energy));
    h = fnv_mix(h, u64::from(c.material_energy_j));
    h = fnv_mix(h, u64::from(c.fragment_box));
    h = fnv_mix(h, u64::from(c.soil_resistance));
    h = fnv_mix(h, u64::from(c.concrete_resistance));
    h = fnv_mix(h, u64::from(c.steel_resistance));
    h = fnv_mix(h, u64::from(c.soil_depth_cost));
    h = fnv_mix(h, u64::from(c.soil_fracture_milli));
    h = fnv_mix(h, u64::from(c.material_resistance.is_some()));
    if let Some(mr) = c.material_resistance {
        for v in mr {
            h = fnv_mix(h, u64::from(v));
        }
    }
    h = fnv_mix(h, u64::from(c.soil_crater.is_some()));
    if let Some(sc) = c.soil_crater {
        for v in [
            sc.spread,
            sc.step,
            sc.layer,
            sc.deep_half_width,
            sc.middle_half_width,
            sc.middle_depth,
            sc.outer_depth,
            sc.taper_units,
        ] {
            h = fnv_mix(h, u64::from(v));
        }
    }
    h = fnv_mix(h, u64::from(c.unit_ablation_resistance));
    for r in c.unit_role_resistance_milli {
        h = fnv_mix(h, u64::from(r));
    }
    h = fnv_mix(h, u64::from(m.ground_waits));
    h = fnv_mix(h, u64::from(m.hull_reserve));
    if m.canopy_pulverize_mask != 0 {
        h = fnv_mix(h, u64::from(m.canopy_pulverize_mask));
    }
    h = fnv_mix(h, u64::from(m.tuning.fracture_kj_m3_per_strength));
    h = fnv_mix(h, u64::from(m.tuning.motion_pct));
    h = fnv_mix(h, u64::from(m.tuning.max_claims));
    for mat_id in 0..=16u16 {
        if let Some(d) = m.economy.mats.get(mat_id) {
            h = fnv_mix(h, u64::from(mat_id) | (u64::from(d.density) << 16));
            h = fnv_mix(h, u64::from(d.strength));
        }
    }
    h
}

fn compute_roster_size_digest(units: &[RangeUnit]) -> u64 {
    let mut h = 0x8422_2325_cbf2_9ce4u64;
    h = fnv_mix(h, units.len() as u64);
    for u in units {
        h = fnv_mix(h, u.geom_rev);
        let packed = u64::from(u.body.vol.nx)
            | (u64::from(u.body.vol.ny) << 8)
            | (u64::from(u.body.vol.nz) << 16)
            | (u64::from(u.body.turret_y) << 24)
            | (u64::from(u.body.mm) << 32)
            | ((u.body.segments.len() as u64) << 48);
        h = fnv_mix(h, packed);
        h = fnv_mix(h, u64::from(u.articulated_siege()));
    }
    h
}

impl Explosion {
    pub(crate) fn rebase_hibernation_from_saved(
        &mut self,
        saved: WaveHibernationSaved,
        w: &World,
        m: &matter::Matter,
        all_units: &[RangeUnit],
    ) {
        let units = &all_units[..self.roster(all_units.len())];
        let _ = self.unit_boxes(units);
        let (domain_lo, domain_hi) = self.domain();
        let contact_units: Vec<ContactUnitStamp> = (0..units.len())
            .filter(|&i| {
                let (lo, hi) = self.box_bounds[i];
                (0..3).all(|a| domain_lo[a] <= hi[a] && domain_hi[a] > lo[a])
            })
            .map(|i| ContactUnitStamp::of(i, &units[i]))
            .collect();
        self.hibernation = Some(WaveHibernation {
            saved,
            world_domain_digest: w.domain_state_digest(domain_lo, domain_hi),
            claim_domain_digest: m.debris.claim_domain_digest(domain_lo, domain_hi),
            roster_size_digest: compute_roster_size_digest(units),
            contact_units,
        });
    }

    /// Returns `Some(saved)` iff the hibernation record is still valid against the
    /// current end-of-tick `(world, matter, units, config, wave_energy)` state.
    /// If a later phase in the same tick (`world.flush()`, `debris`, `collapse`,
    /// `rebake`) or an out-of-band tuning command invalidated any domain/unit/tuning
    /// digest, omits `saved` from envelope `92` so `restore()` wakes on the next tick
    /// identically to the uninterrupted live run.
    pub(crate) fn clean_hibernation_for_snapshot(
        &self,
        w: &World,
        m: &matter::Matter,
        all_units: &[RangeUnit],
        c: &ExplosionConfig,
        wave_energy: u64,
    ) -> Option<WaveHibernationSaved> {
        let hib = self.hibernation.as_ref()?;
        if self.capturing() || !self.wave.finished() || self.pending.is_empty() {
            return None;
        }
        if !self.hibernation_digests_match(hib, w, m, all_units, c, wave_energy) {
            return None;
        }
        Some(hib.saved)
    }

    fn hibernation_digests_match(
        &self,
        hib: &WaveHibernation,
        w: &World,
        m: &matter::Matter,
        all_units: &[RangeUnit],
        c: &ExplosionConfig,
        wave_energy: u64,
    ) -> bool {
        if compute_energy_and_tuning_digest(self, c, m, wave_energy)
            != hib.saved.energy_and_tuning_digest
        {
            return false;
        }
        let units = &all_units[..self.roster(all_units.len())];
        if compute_roster_size_digest(units) != hib.roster_size_digest {
            return false;
        }
        let (domain_lo, domain_hi) = self.domain();
        if w.domain_state_digest(domain_lo, domain_hi) != hib.world_domain_digest {
            return false;
        }
        if m.debris.claim_domain_digest(domain_lo, domain_hi) != hib.claim_domain_digest {
            return false;
        }
        hib.contact_units
            .iter()
            .all(|stamp| stamp.matches(&units[stamp.actor as usize]))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn can_skip_hibernated(
        &self,
        w: &World,
        m: &matter::Matter,
        all_units: &[RangeUnit],
        c: &ExplosionConfig,
        wave_energy: u64,
        current_room: u32,
        contact_budget: usize,
    ) -> bool {
        let Some(hib) = &self.hibernation else {
            return false;
        };
        if self.capturing() || !self.wave.finished() || self.pending.is_empty() {
            return false;
        };
        if contact_budget == 0 {
            return true;
        }
        let min_budget = self.pending.len().saturating_add(usize::from(self.nuclear_ground));
        if contact_budget < min_budget {
            return false;
        }
        if hib.saved.refused_body_room() && current_room != hib.saved.saved_room {
            return false;
        }
        let reserve = if m.ground_waits { 0 } else { m.hull_reserve };
        let current_ground_room = current_room.saturating_sub(reserve);
        if hib.saved.refused_ground_room() && current_ground_room > 0 {
            return false;
        }
        if hib.saved.refused_claim_limit()
            && (m.debris.claims() < m.tuning.max_claims as usize
                || (current_ground_room > 0) != hib.saved.saved_ground_nonzero())
        {
            return false;
        }
        self.hibernation_digests_match(hib, w, m, all_units, c, wave_energy)
    }

    pub(crate) fn apply_hibernated_step(
        &mut self,
        contact_budget: usize,
        all_units: &[RangeUnit],
        matter: Option<&mut matter::Matter>,
    ) {
        self.frontier_ready = false;
        self.drop_contacts();
        if contact_budget == 0 || self.pending.is_empty() {
            return;
        }
        let units = &all_units[..self.roster(all_units.len())];
        let count = units.len();
        let actors = count + 1;
        if !self.contact_resumes.is_empty() {
            self.yield_contact();
        }
        let resume_ground = !self.pending.is_empty()
            && self.body_cursor == 0
            && self.contact_cursor % actors == count;
        let single_ground_resume = resume_ground && self.pending.len() == 1 && !self.nuclear_ground;
        if !single_ground_resume
            && !self.only_ground_contacts(count)
            && !self.contact_resumes.is_empty()
        {
            let _ = self.unit_boxes(units);
            self.prefer_body_contacts(count);
        }
        if let (Some(m), Some(hib)) = (matter, self.hibernation.as_ref()) {
            let s = &hib.saved;
            m.admission.body[1] += s.adm_body_unaffordable;
            m.admission.body[2] += s.adm_body_deferred;
            m.admission.ground[1] += s.adm_ground_unaffordable;
            m.admission.ground[2] += s.adm_ground_deferred[0];
            m.admission.ground[3] += s.adm_ground_deferred[1];
            m.admission.ground[4] += s.adm_ground_deferred[2];
            m.admission.ground[5] += s.adm_ground_frame;
            m.admission.wave_geometry[0] += s.adm_wave_geometry_013[0];
            m.admission.wave_geometry[1] += s.adm_wave_geometry_013[1];
            m.admission.wave_geometry[2] += u64::from(resume_ground);
            m.admission.wave_geometry[3] += s.adm_wave_geometry_013[2];
            m.admission.wave_ground_only[0] += s.adm_wave_ground_only[0];
            m.admission.wave_ground_only[1] += s.adm_wave_ground_only[1];
        }
    }
}
