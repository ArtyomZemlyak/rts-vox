//! Procedural voxel templates for modular railway rolling stock, custom-width
//! flat decks, tunnel borers, loaders, depots, and compact rail field factories.
//!
//! All dimensions map cleanly onto the `4.0 m = 40` world-cell modular lane
//! pitch (`data/rail.ron`). Wide decks (`lanes_w` up to 8) switch from 100 mm
//! to 200 mm cells automatically so every axis stays well within `UnitVol`'s
//! `u8` (`<= 255`) ceiling.

use super::*;

mod stock;

/// Armored traction locomotive (`13.6 m x 4.0 m x 3.6 m` @ 100 mm).
/// The cab and pilot point along `+X`. Exhaust and headlamps align with rail VFX.
pub fn rail_loco() -> UnitBody {
    static TEMPLATE: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
    TEMPLATE.get_or_init(build_rail_loco).clone()
}

/// Side-by-side traction units share two steel drawbars, one pose and
/// one damageable hull. Single-lane stock retains its original template.
/// Width uses the same 40 dm pitch as rail_deck, with 4 dm edge clearance.
pub fn rail_loco_bank(lanes_w: u8) -> UnitBody {
    use std::sync::OnceLock;
    static BANKS: [OnceLock<UnitBody>; 7] = [const { OnceLock::new() }; 7];
    let lanes = lanes_w.clamp(1, 8);
    if lanes == 1 {
        return rail_loco();
    }
    BANKS[usize::from(lanes - 2)]
        .get_or_init(|| build_loco_bank(usize::from(lanes)))
        .clone()
}

fn build_loco_bank(lanes: usize) -> UnitBody {
    // Volumes wider than a byte-sized grid use the existing 20 cm
    // resampler. Charges and collision geometry use these same cells.
    let scale = if lanes > 6 { 2 } else { 1 };
    let single = rail_loco();
    let unit = if scale == 2 {
        single.resampled(2 * BODY_MM).expect("rail motor core")
    } else {
        single
    };
    let pitch = 40 / scale;
    let width = pitch * (lanes - 1) + usize::from(unit.vol.nz);
    let mut hull = UnitBody::new_scaled(
        unit.vol.nx, unit.vol.ny, width as u8, unit.core_size, unit.mm,
    );
    for lane in 0..lanes {
        for z in 0..usize::from(unit.vol.nz) {
            for y in 0..usize::from(unit.vol.ny) {
                for x in 0..usize::from(unit.vol.nx) {
                    if unit.vol.get(x, y, z) {
                        let j = lane * pitch + z;
                        hull.set(x, y, j, unit.part_at(x, y, z));
                        hull.set_finish(x, y, j, unit.surface_at(x, y, z));
                    }
                }
            }
        }
        if lane > 0 {
            let at = lane * pitch;
            for x in [30, 94] {
                fill_f(
                    &mut hull, (x / scale, (x + 6) / scale), (10 / scale, 14 / scale),
                    (at - 10 / scale, at + 6 / scale), Part::Armour, FINISH_STEEL,
                );
            }
        }
    }
    hull.fracture_milli = unit.fracture_milli;
    hull.ablation_milli = unit.ablation_milli;
    hull.turret_y = hull.vol.ny;
    seat(hull, "rail_loco_bank")
}


fn build_rail_loco() -> UnitBody {
    let mut b = UnitBody::new_scaled(136, 40, 36, 6, BODY_MM);
    stock::locomotive(&mut b);
    // Protected internal subsystems.
    fill(&mut b, (54, 68), (16, 26), (12, 24), Part::Core);
    fill(&mut b, (18, 48), (16, 28), (10, 26), Part::Engine);
    fill(&mut b, (100, 112), (32, 37), (13, 23), Part::Sensor);
    // Heavy plow steel resists ram fracture 2.4x better than soft hulls.
    b.fracture_milli[Part::Armour as usize] = 2400;
    b.turret_y = b.vol.ny;
    seat(b, "rail_loco")
}

/// Open-top heavy ore hopper wagon (`12.0 m x 3.2 m x 3.6 m` @ 100 mm).
pub fn rail_wagon() -> UnitBody {
    static TEMPLATE: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
    TEMPLATE.get_or_init(build_rail_wagon).clone()
}

fn build_rail_wagon() -> UnitBody {
    let mut b = UnitBody::new_scaled(120, 32, 36, 6, BODY_MM);
    stock::hopper(&mut b);
    // Core & rolling chassis subsystems tucked inside the underframe.
    fill(&mut b, (52, 66), (8, 15), (12, 24), Part::Core);
    fill(&mut b, (22, 34), (9, 14), (13, 23), Part::Engine);
    fill(&mut b, (86, 96), (9, 14), (14, 22), Part::Sensor);
    b.turret_y = b.vol.ny;
    seat(b, "rail_wagon")
}

/// Default 1-lane × 2-slot modular flat deck (`12.0 m x 1.6 m x 3.6 m`).
pub fn rail_deck_default() -> UnitBody {
    static TEMPLATE: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
    TEMPLATE.get_or_init(|| rail_deck(1, 2)).clone()
}

/// Custom grid-modular flatbed platform spanning `lanes_w` (1..=8) parallel
/// rail lanes and `len_slots` (1..=4, 6.0 m each) in length.
/// Top surface sits at exact world height `16` cells (`1.6 m`) so mounted
/// turrets, power plants, shields, and field factories align flush.
pub fn rail_deck(lanes_w: u8, len_slots: u8) -> UnitBody {
    let lanes = lanes_w.clamp(1, 8) as usize;
    let slots = len_slots.clamp(1, 4) as usize;
    let world_len = slots * 60;
    let world_wid = lanes * 40 - 4;
    let world_h = 16usize;
    let scale = if world_len.max(world_wid) > 240 { 2usize } else { 1usize };
    let nx = (world_len / scale).max(16) as u8;
    let ny = (world_h / scale).max(8) as u8;
    let nz = (world_wid / scale).max(16) as u8;
    let mm = (scale as u16) * BODY_MM;
    let core_sz = (6 / scale).max(3) as u8;

    let mut b = UnitBody::new_scaled(nx, ny, nz, core_sz, mm);
    let (ux, uy, uz) = (nx as usize, ny as usize, nz as usize);
    stock::deck(&mut b, lanes, slots, scale);

    let deck_y0 = 8 / scale - 1;
    let cx = ux / 2;
    let cz = uz / 2;
    let cs = core_sz as usize;
    let c0x = cx.saturating_sub(cs / 2).max(3);
    let c0y = deck_y0.min(uy.saturating_sub(cs));
    let c0z = cz.saturating_sub(cs / 2).max(2);
    fill(&mut b, (c0x, (c0x + cs).min(ux - 3)), (c0y, (c0y + cs).min(uy)), (c0z, (c0z + cs).min(uz - 2)), Part::Core);
    fill(&mut b, (4, (4 + cs).min(ux - 4)), (c0y, (c0y + cs).min(uy)), (c0z, (c0z + cs).min(uz - 2)), Part::Engine);
    fill(&mut b, (ux.saturating_sub(4 + cs).max(4), ux - 4), (c0y, (c0y + cs).min(uy)), (c0z, (c0z + cs).min(uz - 2)), Part::Sensor);
    b.fracture_milli[Part::Armour as usize] = 1800;
    b.turret_y = b.vol.ny;
    seat(b, "rail_deck")
}

/// Tunnel-boring engineering car «Крот» (`13.2 m x 4.2 m x 3.8 m` @ 100 mm).
pub fn rail_borer() -> UnitBody {
    static TEMPLATE: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
    TEMPLATE.get_or_init(build_rail_borer).clone()
}

fn build_rail_borer() -> UnitBody {
    let mut b = UnitBody::new_scaled(132, 42, 38, 6, BODY_MM);
    stock::borer(&mut b);
    fill(&mut b, (52, 66), (16, 26), (13, 25), Part::Core);
    fill(&mut b, (16, 44), (16, 28), (11, 27), Part::Engine);
    fill(&mut b, (90, 102), (30, 36), (14, 24), Part::Sensor);
    b.fracture_milli[Part::Armour as usize] = 2200;
    b.turret_y = b.vol.ny;
    seat(b, "rail_borer")
}

/// Narrow quarry-compatible straddling ore loader gantry (`7.6 m x 5.6 m x 4.8 m` @ 100 mm).
/// Leaves a `4.3 m` vertical × `3.6 m` lateral drive-through rail clearance underneath
/// so locomotives (`4.0 m`) and tunnel borers (`4.2 m × 3.4 m`) clear cleanly.
pub fn rail_loader() -> UnitBody {
    static TEMPLATE: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
    TEMPLATE.get_or_init(build_rail_loader).clone()
}

fn build_rail_loader() -> UnitBody {
    let mut b = UnitBody::new_scaled(76, 56, 48, 6, BODY_MM);
    // Left and right gantry support legs outside the 1-lane track & borer envelope (`z = 6..42`).
    fill_f(&mut b, (4, 72), (0, 44), (0, 6), Part::Armour, FINISH_GUN);
    fill_f(&mut b, (4, 72), (0, 44), (42, 48), Part::Armour, FINISH_GUN);
    // Overhead loading hopper bridge spanning the track (`y >= 44` clears all 1-lane rolling stock).
    fill_f(&mut b, (6, 70), (44, 52), (0, 48), Part::Armour, FINISH_PLATE);
    fill_f(&mut b, (14, 62), (52, 56), (8, 40), Part::Armour, FINISH_STEEL);
    // Overhead chute collar (`y = 43..44`) and copper conveyor conduits.
    fill_f(&mut b, (26, 50), (43, 45), (14, 34), Part::Armour, FINISH_STEEL);
    fill_f(&mut b, (8, 68), (50, 54), (2, 6), Part::Armour, FINISH_COPPER);
    fill_f(&mut b, (8, 68), (50, 54), (42, 46), Part::Armour, FINISH_COPPER);
    mark(&mut b, (6, 8), (46, 50), (18, 30), FINISH_CORE);
    mark(&mut b, (68, 70), (46, 50), (18, 30), FINISH_CORE);
    // Core & sensor inside the reinforced overhead bridge.
    fill(&mut b, (32, 44), (45, 52), (18, 30), Part::Core);
    fill(&mut b, (52, 62), (45, 51), (19, 29), Part::Sensor);
    b.turret_y = b.vol.ny;
    seat(b, "rail_loader")
}

/// Default 2-lane modular drive-through `RailDepot` (`16.0 m x 9.2 m x 11.2 m` @ 200 mm).
pub fn rail_depot_default() -> UnitBody {
    static TEMPLATE: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
    TEMPLATE.get_or_init(|| rail_depot(2)).clone()
}

/// Drive-through modular `RailDepot` sized for `lanes` (1..=8) parallel tracks.
/// Portal arch clears `7.2 m` (`36 @ 200 mm = 72` world cells = `wide_clearance_height_cells`).
pub fn rail_depot(lanes: u8) -> UnitBody {
    let lanes = lanes.clamp(1, 8) as usize;
    // 200 mm voxels -> 1 lane (4.0 m) = 20 cells; ny=46 -> arch bottom at y=36 (7.2 m clearance).
    let nx = 80u8;
    let ny = 46u8;
    let nz = (lanes * 20 + 16).min(240) as u8;
    let (ux, uy, uz) = (nx as usize, ny as usize, nz as usize);
    let mut b = UnitBody::new_scaled(nx, ny, nz, 5, 200);
    // Heavy side service walls outside the drive-through bays.
    fill_f(&mut b, (2, ux - 2), (0, uy - 6), (0, 8), Part::Armour, FINISH_PLATE);
    fill_f(&mut b, (2, ux - 2), (0, uy - 6), (uz - 8, uz), Part::Armour, FINISH_PLATE);
    // Continuous fortified roof truss + overhead assembly crane beam.
    fill_f(&mut b, (2, ux - 2), (uy - 8, uy - 2), (0, uz), Part::Armour, FINISH_GUN);
    fill_f(&mut b, (6, ux - 6), (uy - 2, uy), (4, uz - 4), Part::Armour, FINISH_STEEL);
    // Portal arch ribs and warning lamps at both ends.
    for x_end in [(2, 6), (ux - 6, ux - 2)] {
        fill_f(&mut b, x_end, (uy - 10, uy - 2), (0, uz), Part::Armour, FINISH_STEEL);
        mark(&mut b, x_end, (uy - 9, uy - 7), (10, uz - 10), FINISH_CORE);
    }
    // Copper power busbars along roof flanks.
    fill_f(&mut b, (10, ux - 10), (uy - 4, uy), (1, 4), Part::Armour, FINISH_COPPER);
    fill_f(&mut b, (10, ux - 10), (uy - 4, uy), (uz - 4, uz - 1), Part::Armour, FINISH_COPPER);
    // Core, engine & sensor housed safely in the roof/control house.
    fill(&mut b, (34, 46), (uy - 7, uy - 1), (uz / 2 - 4, uz / 2 + 4), Part::Core);
    fill(&mut b, (16, 28), (uy - 7, uy - 2), (1, 7), Part::Engine);
    fill(&mut b, (52, 64), (uy - 7, uy - 2), (uz - 7, uz - 1), Part::Sensor);
    b.turret_y = b.vol.ny;
    seat(b, "rail_depot")
}

/// Compact mobile field factory (`14.0 m x 7.2 m x 10.0 m` @ 200 mm) sized to
/// mount directly onto a 3-lane (`11.6 m` wide) flatbed train platform!
pub fn rail_field_factory() -> UnitBody {
    static TEMPLATE: std::sync::OnceLock<UnitBody> = std::sync::OnceLock::new();
    TEMPLATE.get_or_init(build_rail_field_factory).clone()
}

fn build_rail_field_factory() -> UnitBody {
    let mut b = UnitBody::new_scaled(70, 36, 50, 5, 200);
    // Armored baseplate with open side/rear launch apron.
    fill_f(&mut b, (2, 68), (0, 3), (2, 48), Part::Armour, FINISH_GUN);
    // Side walls framing a central 30-cell (6.0 m) assembly bay.
    fill_f(&mut b, (4, 66), (3, 24), (2, 10), Part::Armour, FINISH_PLATE);
    fill_f(&mut b, (4, 66), (3, 24), (40, 48), Part::Armour, FINISH_PLATE);
    // Rear closed machinery wall (launch exit is open towards `+X`).
    fill_f(&mut b, (4, 14), (3, 28), (2, 48), Part::Armour, FINISH_STEEL);
    // Roof truss and compact overhead gantry crane.
    fill_f(&mut b, (4, 64), (24, 30), (2, 48), Part::Armour, FINISH_GUN);
    fill_f(&mut b, (12, 56), (30, 35), (10, 40), Part::Armour, FINISH_PLATE);
    fill_f(&mut b, (24, 34), (20, 24), (10, 40), Part::Armour, FINISH_COPPER);
    mark(&mut b, (62, 65), (25, 28), (12, 38), FINISH_CORE);
    // Subsystems inside the rear machinery bulkhead.
    fill(&mut b, (5, 13), (8, 18), (20, 30), Part::Core);
    fill(&mut b, (5, 13), (6, 16), (6, 14), Part::Engine);
    fill(&mut b, (5, 13), (6, 16), (36, 44), Part::Sensor);
    b.turret_y = b.vol.ny;
    seat(b, "rail_field_factory")
}

#[cfg(test)]
mod tests {
    use super::*;

    // Pricing, carried mass and salvage all use occupied volume. Keep the
    // pre-refit totals at both pitches, including underframe and drawbars.
    fn rolling_stock(b: &UnitBody, expected_cells: u32, lanes: usize) {
        assert_eq!(b.solid_count(), expected_cells);
        let status = b.status(&mut CoreBufs::new());
        assert!(status.alive && status.engine && status.sensor);
        assert_eq!(
            status.detached,
            0,
            "orphan steelwork at {:?}",
            b.extent_mm()
        );

        let scale = usize::from(b.mm) / usize::from(BODY_MM);
        let first = if lanes == 1 {
            usize::from(b.vol.nz) / 2
        } else {
            18 / scale
        };
        for lane in 0..lanes {
            let z = first + lane * 40 / scale;
            for rail in [z - 10 / scale, z + 10 / scale] {
                let contact = |x| b.vol.get(x, 0, rail);
                let patches = (0..usize::from(b.vol.nx))
                    .filter(|&x| contact(x) && (x == 0 || !contact(x - 1)))
                    .count();
                assert_eq!(patches, 4, "expected two axles per truck at z={rail}");
            }
        }
    }

    #[test]
    fn locomotive_banks_fit_the_reserved_lanes_and_preserve_every_engine() {
        let single = rail_loco();
        let mut previous = 0;
        for lanes in 1..=8 {
            let b = rail_loco_bank(lanes);
            let scale = usize::from(b.mm) / usize::from(BODY_MM);
            assert_eq!(usize::from(b.vol.nz) * scale, usize::from(lanes) * 40 - 4);
            assert_eq!(usize::from(b.vol.nx) * scale, 136);
            assert_eq!(usize::from(b.vol.ny) * scale, 40);
            let (motor, link) = if scale == 1 {
                (93_128, 576)
            } else {
                (11_564, 72)
            };
            let cells = motor * u32::from(lanes) + link * u32::from(lanes - 1);
            rolling_stock(&b, cells, usize::from(lanes));
            assert!(b.volume_mm3() > previous);
            previous = b.volume_mm3();
            if lanes <= 6 {
                assert!(b.volume_mm3() >= single.volume_mm3() * u64::from(lanes));
            }
            for i in 0..usize::from(lanes) {
                let x = 26 / scale;
                let y = 20 / scale;
                let z = (18 + i * 40) / scale;
                assert!(b.vol.get(x, y, z));
                assert_eq!(b.part_at(x, y, z), Part::Engine);
                if i > 0 {
                    assert!(b.vol.get(32 / scale, 12 / scale, (40 * i - 2) / scale));
                }
            }
        }
        let mut damaged = rail_loco_bank(2);
        damaged.remove(26, 20, 58);
        assert!(rail_loco_bank(2).vol.get(26, 20, 58));
    }

    #[test]
    fn all_rail_templates_seat_and_respect_custom_lane_widths() {
        let loco = rail_loco();
        assert_eq!(loco.fracture_milli[Part::Armour as usize], 2400);
        assert!(loco.vol.solid_count() > 10_000);
        assert!(loco.vol.get(19, 39, 18)); // steam outlet
        assert!(loco.vol.get(0, 10, 18)); // rear drawbar

        let wagon = rail_wagon();
        assert!(wagon.vol.solid_count() > 5_000);
        rolling_stock(&wagon, 38_608, 1);
        for x in 14..106 {
            for z in 7..29 {
                assert!(wagon.vol.get(x, 15, z));
                assert!(
                    (16..30).all(|y| !wagon.vol.get(x, y, z)),
                    "ore well at {x},{z}"
                );
            }
        }
        for x in [0, 119] {
            assert!(wagon.vol.get(x, 10, 18));
        }

        let borer = rail_borer();
        assert!(borer.vol.solid_count() > 10_000);
        rolling_stock(&borer, 94_148, 1);
        let mut chipped = borer.clone();
        assert!(chipped.remove(129, 23, 33)); // sacrificial cutter tip
        assert_eq!(chipped.solid_count() + 1, borer.solid_count());
        assert!(rail_borer().vol.get(129, 23, 33));

        let loader = rail_loader();
        assert!(loader.vol.solid_count() > 10_000);
        // Verify drive-through rail clearance of RailLoader exceeds RailLoco (40) & RailBorer (42, z=2..36).
        for y in 0..43usize {
            for z in 6..42usize {
                assert!(
                    !loader.vol.get(38, y, z),
                    "rail_loader must remain open at (38, {y}, {z}) for loco/borer clearance"
                );
            }
        }

        let factory = rail_field_factory();
        assert_eq!(factory.mm, 200);
        assert_eq!(factory.vol.nx, 70); // 14.0 m
        assert_eq!(factory.vol.nz, 50); // 10.0 m -> fits 3-lane 11.6 m deck!

        for lanes in 1..=8u8 {
            for slots in 1..=4 {
                let d = rail_deck(lanes, slots);
                let world_wid = usize::from(d.vol.nz) * usize::from(d.mm) / 100;
                assert_eq!(world_wid, usize::from(lanes) * 40 - 4);
                let world_h = usize::from(d.vol.ny) * usize::from(d.mm) / 100;
                assert_eq!(world_h, 16);
                let (span, height, width) = (d.vol.nx, d.vol.ny, d.vol.nz);
                let (thickness, gear) = if d.mm == BODY_MM {
                    (9, 3_728)
                } else {
                    (5, 744)
                };
                let slab = u32::from(span - 4) * u32::from(width - 2) * thickness;
                rolling_stock(&d, slab + u32::from(lanes) * gear, usize::from(lanes));
                for z in 1..usize::from(width) - 1 {
                    for x in 2..usize::from(span) - 2 {
                        assert!(d.vol.get(x, usize::from(height) - 1, z), "mounting plane");
                    }
                }
            }
            let dep = rail_depot(lanes);
            assert!(dep.vol.solid_count() > 5_000);
            // Verify RailDepot portal clears wide_clearance_height_cells (72 world cells = 36 @ 200mm).
            for y in 0..36usize {
                assert!(
                    !dep.vol.get(4, y, usize::from(dep.vol.nz) / 2),
                    "rail_depot({lanes}) portal arch must clear y={y} (@200mm)"
                );
            }
        }
    }
}
