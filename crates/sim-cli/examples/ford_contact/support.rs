//! Read-only walking contact evidence. The chassis reference can be below
//! the stream bed even when a stance foot is resting on its upper surface.
use super::{BlastRange, Route};
use fx::Fx;
use sim_core::blast::motion::{floor, Motion};

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Evidence {
    pub bed_y: i32,
    pub bed_liquid: u32,
    /// Connected volume in the column directly over the bed at this tick.
    pub bed_column: u64,
    pub units_per_voxel: u32,
    pub axis_liquid: u32,
    pub grounded: bool,
    pub sole_supported: usize,
    pub sole_wet: usize,
    /// First wet probe in stable leg/probe order. X/Z are cells, Y is Q32.32.
    pub first_wet: Option<[i64; 3]>,
    pub walking: bool,
}

impl Evidence {
    pub(super) fn wet(&self, y: i32, near: u64) -> bool {
        // Same threshold as the range water drag probe. Exclude isolated
        // spray and off-line contacts, including a wet leg on a dry bank.
        let threshold = self.units_per_voxel.div_ceil(4);
        if threshold == 0 || self.bed_liquid < threshold || self.axis_liquid < threshold {
            return false;
        }
        if self.walking {
            self.grounded && self.sole_wet > 0
        } else {
            y >= self.bed_y && near > 0
        }
    }
}

// Only liquid directly on top of the current solid column. A dry deck
// above a stream or spray separated from the bed contributes nothing.
fn bed(sim: &BlastRange, x: i32, z: i32) -> (i32, u32) {
    if !(0..sim.size()[0] as i32).contains(&x) || !(0..sim.size()[2] as i32).contains(&z) {
        return (0, 0);
    }
    let y = floor(&sim.world, x, z);
    let amount = if (1..sim.size()[1] as i32).contains(&y) {
        sim.water.amount([x as u32, y as u32, z as u32])
    } else {
        0
    };
    (y, amount)
}

fn touches(gap: Fx, tolerance: Fx, amount: u32, full: u32) -> bool {
    // Compare to the actual fill height, including a partially filled cell.
    amount > 0
        && gap.abs() <= tolerance
        && i128::from(gap.raw()) * i128::from(full)
            <= i128::from(amount) * i128::from(Fx::ONE.raw())
}

pub(super) fn measure(sim: &BlastRange, m: &Motion, route: Route, [x, _, z]: [i32; 3]) -> Evidence {
    let (bed_y, bed_liquid) = bed(sim, x, z);
    let axis_liquid = route.line_offset([x, z]).map_or(0, |(_, offset)| {
        if offset == 0 {
            return bed_liquid;
        }
        let mut p = [x, z];
        p[1 - route.axis] += offset;
        bed(sim, p[0], p[1]).1
    });
    // Stop at the first air gap. Spray over a dry road must not turn
    // into a body of water in a section through the recording.
    let bed_column = if bed_liquid == 0 {
        0
    } else {
        (bed_y..sim.size()[1] as i32)
            .map(|h| sim.water.amount([x as u32, h as u32, z as u32]))
            .take_while(|&n| n != 0)
            .map(u64::from)
            .sum()
    };
    let mut result = Evidence {
        bed_column,
        units_per_voxel: sim.water.tuning.units_per_voxel,
        bed_y,
        bed_liquid,
        axis_liquid,
        grounded: m.hull.grounded(),
        walking: !m.rigs().is_empty(),
        ..Default::default()
    };
    let profiles = m.active_walking_terrain();
    let profile = match m.rigs().len() {
        0 => return result,
        1..=3 => profiles.biped,
        4 => profiles.multiped,
        _ => profiles.spider,
    };
    let tolerance = Fx::from_ratio(profile.sole_gap_mm, 100); // one cell is 100 mm
    for (i, (foot, rig)) in m.feet.iter().zip(m.rigs()).enumerate() {
        // A broken leg can retain a previous contact. A swinging foot has
        // an ankle pose too, but carries no Ready support.
        if m.legs_lost[i]
            || m.legs_buckled[i]
            || !foot.ready()
            || !foot.support.source.is_some_and(|s| s.kind == 0)
        {
            continue;
        }
        let Some(contact) = foot.contact else {
            continue;
        };
        for (j, p) in rig.sole_world_probes(&contact).into_iter().enumerate() {
            if foot.support.supported_mask & (1 << j) == 0 {
                continue;
            }
            // Same floor conversion as Probe::support_sample_at.
            let [px, pz] = [p.x, p.z].map(|v| (v.raw() >> 32) as i32);
            // The route bounds constrain the chassis centre. A real stance
            // foot can be outside a narrow test window but inside the map.
            let (surface, water) = bed(sim, px, pz);
            let gap = p.y.sub(Fx::from_int(surface));
            if surface <= 0 || gap.abs() > tolerance {
                continue;
            }
            result.sole_supported += 1;
            if water >= result.units_per_voxel.div_ceil(4)
                && touches(gap, tolerance, water, result.units_per_voxel)
            {
                result.sole_wet += 1;
                result
                    .first_wet
                    .get_or_insert([i64::from(px), p.y.raw(), i64::from(pz)]);
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::super::{Frame, CSV_HEADER};
    use super::*;

    #[test]
    fn ford_supported_sole_needs_water_up_to_the_probe() {
        let tol = Fx::from_ratio(1, 2);
        let gap = Fx::from_ratio(1, 4);
        assert!(touches(gap, tol, 1024, 4096));
        assert!(!touches(gap, tol, 1023, 4096));
        assert!(!touches(Fx::ZERO, tol, 0, 4096));
        assert!(touches(gap.neg(), tol, 100, 4096));
        assert!(!touches(Fx::ONE.neg(), tol, 4096, 4096));
    }

    fn walking() -> Evidence {
        Evidence {
            bed_y: 77,
            bed_column: 6144,
            units_per_voxel: 4096,
            bed_liquid: 4096,
            axis_liquid: 4096,
            grounded: true,
            sole_supported: 5,
            sole_wet: 1,
            first_wet: Some([946, Fx::from_int(77).raw(), 1230]),
            walking: true,
        }
    }

    #[test]
    fn ford_support_cannot_credit_a_dry_line_bridge_or_unloaded_foot() {
        assert!(walking().wet(70, 0));
        for sample in [
            Evidence {
                bed_liquid: 0,
                ..walking()
            },
            Evidence {
                axis_liquid: 0,
                ..walking()
            },
            Evidence {
                grounded: false,
                ..walking()
            },
            Evidence {
                sole_wet: 0,
                ..walking()
            },
            Evidence {
                bed_liquid: 1023,
                ..walking()
            },
            Evidence {
                axis_liquid: 1023,
                ..walking()
            },
        ] {
            assert!(!sample.wet(74, 4096));
        }
        let track = Evidence {
            walking: false,
            ..walking()
        };
        assert!(!track.wet(74, 4096));
        assert!(!track.wet(77, 0));
        assert!(track.wet(79, 4096));
        assert!(!Evidence {
            axis_liquid: 0,
            ..track
        }
        .wet(79, 4096));
    }

    #[test]
    fn ford_csv_preserves_the_centre_reading_and_appends_numeric_evidence() {
        let mut row = Frame {
            tick: 41,
            at: [952, 70, 1232],
            pos: [0; 3],
            head: 0,
            speed: 22,
            blocked: false,
            destination: None,
            liquid: 0,
            support: walking(),
            cells: 25,
            active: 12,
            mass: 100,
            absorbed: 3,
            vapor: 0,
        };
        let old =
            "tick,x,ground_y,z,speed_raw,blocked,near_liquid,mass,cells,active,absorbed,vapor";
        assert_eq!(
            CSV_HEADER.split(',').take(12).collect::<Vec<_>>().join(","),
            old
        );
        for contact in [1, 0] {
            let mut csv = Vec::new();
            row.csv(&mut csv).unwrap();
            let line = std::str::from_utf8(&csv).unwrap().trim();
            let cells: Vec<i64> = line.split(',').map(|v| v.parse().unwrap()).collect();
            assert_eq!(cells.len(), CSV_HEADER.split(',').count());
            assert_eq!(
                &cells[..12],
                &[41, 952, 70, 1232, 22, 0, 0, 100, 25, 12, 3, 0]
            );
            assert_eq!(cells[21], contact);
            assert_eq!(cells[22], 6144 * contact);
            assert_eq!(cells[23], 4096 * contact);
            assert_eq!(row.dry(), contact == 0);
            row.support = Evidence::default();
        }
        row.liquid = 1;
        assert!(!row.wet());
        assert!(!row.dry());
    }
}
