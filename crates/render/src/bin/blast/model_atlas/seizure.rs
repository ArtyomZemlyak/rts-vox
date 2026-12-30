//! Live ownership paint. This never reconstructs a capture from a wound,
//! an authored yaw, or a previous frame: transfer rewrites the unit definition.
use bevy::prelude::Vec4;
use modding::{range::RangeUnitKind, range_colony::Attack};
use sim_core::blast::{
    colony::{AttackKind, ContactView},
    BlastRange,
};

pub(super) struct Finish<'a> {
    sim: &'a BlastRange,
    side: bool,
    contacts: &'a [ContactView],
}

impl<'a> Finish<'a> {
    pub(super) fn read(sim: &'a BlastRange) -> Option<Self> {
        let layout = sim.layout.as_ref()?;
        let seed = layout.colony?;
        if !layout.battle || !matches!(seed.attack, Attack::Mixed | Attack::Seize) {
            return None;
        }
        Some(Self {
            sim,
            side: seed.allied,
            contacts: sim.colony_view().map_or(&[], |v| v.attacks.as_slice()),
        })
    }

    pub(super) fn apply(&self, id: usize, kin: Vec4) -> Vec4 {
        // sync_armor only calls this for live slots. Read produced units
        // through the same definition lookup as the battle controller.
        let Some(def) = self.sim.unit_def(id) else {
            return kin;
        };
        let Some(mark) = mark_for(id, def.kind, def.allied, self.side, self.contacts) else {
            return kin;
        };
        if self.sim.unit_under_construction(id) {
            return kin;
        }
        let Some(unit) = self.sim.units.get(id) else {
            return kin;
        };
        let body = &unit.body;
        let width = f32::from(body.vol.nz) * body.mm as f32 / voxel::unit::WORLD_MM as f32;
        encode(kin, mark, self.side, width)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    Pressure(u16),
    Confirmed,
    Owned,
}

fn mark_for(
    id: usize,
    kind: RangeUnitKind,
    owner: bool,
    colony: bool,
    contacts: &[ContactView],
) -> Option<Mark> {
    // Restrict faction livery to mobile combat hulls on seizure maps.
    // Bases, transport rails, the colony service vehicle and tools stay clean.
    if kind.emplacement()
        || kind.is_rail()
        || matches!(
            kind,
            RangeUnitKind::Commander | RangeUnitKind::Crawler | RangeUnitKind::SkobaDrone
        )
    {
        return None;
    }
    let contact = contacts
        .iter()
        .find(|c| c.unit == id && c.kind == AttackKind::Seize);
    if owner == colony {
        Some(if contact.is_some_and(|c| c.captured) {
            Mark::Confirmed
        } else {
            Mark::Owned
        })
    } else {
        contact
            .filter(|c| !c.captured)
            .map(|c| Mark::Pressure(c.progress))
    }
}

// Opaque MeshTag unit slot +0.w. Preserve the sign of the suspension flag.
// Magnitudes 0 and 1 are untouched legacy values. This exact integer uses
// bits 0..5 for the phase, bit 6 for side and bits 7..14 for width in dm.
fn encode(mut kin: Vec4, mark: Mark, allied: bool, width: f32) -> Vec4 {
    let phase = match mark {
        Mark::Pressure(progress) => u32::from(progress) >> 11,
        Mark::Confirmed => 32,
        Mark::Owned => 33,
    };
    let dm = width.round().clamp(6.0, 255.0) as u32;
    let word = (dm << 7) | (u32::from(allied) << 6) | phase;
    kin.w = (word as f32).copysign(kin.w);
    kin
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contact(unit: usize, captured: bool) -> ContactView {
        ContactView {
            unit,
            kind: AttackKind::Seize,
            captured,
            progress: u16::MAX,
            anchor: [0; 3],
            surface: Vec::new(),
            bore: Vec::new(),
        }
    }

    #[test]
    fn seizure_requires_confirmation_and_current_ownership_for_both_sides() {
        for side in [false, true] {
            let read = |owner, attacks: &[ContactView]| {
                mark_for(7, RangeUnitKind::Tank, owner, side, attacks)
            };
            assert_eq!(read(!side, &[]), None);
            assert_eq!(
                read(!side, &[contact(7, false)]),
                Some(Mark::Pressure(u16::MAX))
            );
            assert_eq!(read(!side, &[contact(7, true)]), None);
            assert_eq!(read(side, &[contact(7, true)]), Some(Mark::Confirmed));
            assert_eq!(read(side, &[]), Some(Mark::Owned));
            assert_eq!(read(!side, &[contact(8, false)]), None);
            assert_eq!(read(side, &[contact(8, true)]), Some(Mark::Owned));
            for kind in [AttackKind::Bind, AttackKind::Bore] {
                assert_eq!(
                    read(
                        !side,
                        &[ContactView {
                            kind,
                            ..contact(7, false)
                        }]
                    ),
                    None
                );
            }
            for kind in [
                RangeUnitKind::Base,
                RangeUnitKind::Crawler,
                RangeUnitKind::RailLoco,
            ] {
                assert_eq!(mark_for(7, kind, side, side, &[]), None);
            }
        }
    }

    #[test]
    fn seizure_only_reaches_tagged_opaque_plates_before_actual_hits() {
        use super::super::{classify_base_material, PbrMaterialBank};
        let unknown = bevy::prelude::Handle::default();
        assert!(classify_base_material(&unknown, &PbrMaterialBank::default(), None).is_none());
        let shader = include_str!("../../../model/armor_ext.wgsl");
        let (_, body) = shader.split_once("fn colony_finish(").unwrap();
        let (body, _) = body.split_once("fn armor_unit(").unwrap();
        for guard in [
            "base == 0u",
            "TAG_FLAG_NO_DECALS",
            "TAG_FLAG_ELEVATED",
            "kinematics[base].w",
        ] {
            assert!(body.contains(guard));
        }
        for forbidden in ["textureSample", "discard", "emissive", "world_position"] {
            assert!(!body.contains(forbidden));
        }
        let (_, opaque) = shader.split_once("} else if params.y >= 0.5 {").unwrap();
        let (legacy, pbr) = opaque.split_once("if params.y < 0.5 {").unwrap();
        for branch in [legacy, pbr] {
            assert_eq!(branch.matches("rgb = colony_finish(").count(), 1);
            assert!(
                branch.find("rgb = colony_finish(").unwrap()
                    < branch.find("evaluate_impact_decals(").unwrap()
            );
        }
    }

    #[test]
    fn seizure_is_per_instance_and_does_not_start_an_idle_track() {
        use super::super::{stage_slot, vehicle_impact_changed};
        use render::model::armor_ext::{
            reset_unit_slots, unit_slot_base, vehicle_kinematics_tag, vehicle_turret_tag,
            SHIELD_IMPACT_IDLE, UNIT_STRIDE,
        };
        let a = unit_slot_base(0).unwrap();
        let b = unit_slot_base(1).unwrap();
        assert_eq!(vehicle_kinematics_tag(0) as usize, a);
        assert_eq!((vehicle_turret_tag(0) & 0x00ff_ffff) as usize, a);
        let mut slots = vec![Vec4::ZERO; b + UNIT_STRIDE as usize];
        let mut dirty = Vec::new();
        for sign in [-1., 1.] {
            let kin = Vec4::new(12., 0.3, -7., sign);
            slots[a] = kin;
            slots[b] = kin;
            for (mark, phase) in [
                (Mark::Pressure(0), 0),
                (Mark::Pressure(u16::MAX), 31),
                (Mark::Confirmed, 32),
                (Mark::Owned, 33),
            ] {
                for allied in [true, false] {
                    let next = encode(kin, mark, allied, 30.);
                    let bits = next.w.abs() as u32;
                    assert_eq!(bits >> 7, 30);
                    assert_eq!(bits & 63, phase);
                    assert_eq!(bits & 64 != 0, allied);
                    assert_eq!(next.w.signum(), sign);
                    assert_eq!(next.truncate(), kin.truncate());
                    let changed = vehicle_impact_changed(slots[a], next);
                    assert!(changed && !vehicle_impact_changed(next, next));
                    stage_slot(&mut slots, &mut dirty, a, next, changed);
                    assert_eq!(slots[a], next);
                    assert_eq!(slots[b], kin);
                }
            }
            assert!(vehicle_impact_changed(slots[a], kin));
            reset_unit_slots(&mut slots, 0);
            assert_eq!(slots[a], SHIELD_IMPACT_IDLE);
            assert_eq!(slots[b], kin);
        }
    }
}
