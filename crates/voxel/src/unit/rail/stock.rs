//! Running gear and armour for the four rolling-stock bodies. All relief is
//! occupied, destructible stock, in local cells. +X points along the train.
//! Build the steelwork first, before installing subsystem volumes in rail.rs.

use super::*;

fn armour(b: &mut UnitBody, x: (usize, usize), y: (usize, usize), z: (usize, usize), finish: u8) {
    fill_f(b, x, y, z, Part::Armour, finish);
}

/// Two wheelsets straddling a transverse bolster. The contact bands sit
/// directly on the rails (z +/- 10). Only the tyres reach y=0.
fn bogie(b: &mut UnitBody, x: usize, z: usize) {
    for axle in [x - 6, x + 6] {
        let c = (axle as i32, 4);
        cyl_f(b, 2, (z - 8, z + 8), c, 1, 0, Part::Armour, FINISH_GUN);
        for (tread, hub, cap) in [
            ((z - 12, z - 8), (z - 13, z - 12), (z - 14, z - 13)),
            ((z + 8, z + 12), (z + 12, z + 13), (z + 13, z + 14)),
        ] {
            cyl_f(b, 2, tread, c, 4, 0, Part::Armour, FINISH_STEEL);
            cyl_f(b, 2, tread, c, 3, 0, Part::Armour, FINISH_GUN);
            cyl_f(b, 2, hub, c, 2, 0, Part::Armour, FINISH_ALLOY);
            cyl_f(b, 2, cap, c, 1, 0, Part::Armour, FINISH_COPPER);
            mark(b, (axle, axle + 1), (4, 5), cap, FINISH_ALLOY);
        }
    }
    armour(b, (x - 3, x + 4), (6, 8), (z - 10, z + 10), FINISH_GUN);
    armour(b, (x - 2, x + 3), (3, 6), (z - 12, z + 12), FINISH_SLATE);
    armour(b, (x - 1, x + 2), (2, 3), (z - 1, z + 1), FINISH_STEEL);
    for cheek in [(z - 13, z - 11), (z + 11, z + 13)] {
        armour(b, (x - 2, x + 3), (3, 8), cheek, FINISH_GUN);
        mark(b, (x - 1, x + 2), (4, 6), cheek, FINISH_STEEL);
    }
}

/// At 200 mm there are only three free rows below the wide deck.
fn wide_bogie(b: &mut UnitBody, x: usize, z: usize) {
    armour(b, (x - 5, x + 6), (2, 3), (z - 7, z + 7), FINISH_GUN);
    armour(b, (x - 4, x + 5), (1, 2), (z - 7, z + 7), FINISH_SLATE);
    armour(b, (x - 5, x + 6), (1, 2), (z - 1, z + 1), FINISH_GUN);
    for tread in [(z - 7, z - 3), (z + 3, z + 7)] {
        for axle in [x - 3, x + 3] {
            armour(b, (axle - 1, axle + 2), (0, 3), tread, FINISH_STEEL);
            mark(b, (axle, axle + 1), (1, 2), tread, FINISH_COPPER);
        }
        armour(b, (x - 5, x - 4), (1, 2), tread, FINISH_GUN);
        armour(b, (x + 5, x + 6), (1, 2), tread, FINISH_GUN);
    }
}

/// Cast underframe with an exposed drawgear pocket, cheek plates and
/// a replaceable two-piece pilot in front of the cab.
pub(super) fn locomotive(b: &mut UnitBody) {
    for x in [31, 97] {
        bogie(b, x, 18);
    }
    armour(b, (4, 124), (8, 15), (4, 32), FINISH_GUN);
    armour(b, (0, 6), (9, 13), (13, 23), FINISH_STEEL);
    mark(b, (0, 1), (10, 12), (16, 20), FINISH_RUBBER);
    for cheek in [(3, 5), (31, 33)] {
        for x in [16, 82] {
            armour(b, (x, x + 12), (11, 15), cheek, FINISH_SLATE);
            armour(b, (x + 20, x + 30), (11, 15), cheek, FINISH_SLATE);
            mark(b, (x + 3, x + 27), (12, 13), cheek, FINISH_ALLOY);
        }
    }
    for i in 0..13 {
        let inset = i / 2;
        armour(
            b,
            (122 + i, 123 + i),
            (3, 16 - inset),
            (4 + inset, 32 - inset),
            FINISH_GUN,
        );
        armour(
            b,
            (122 + i, 123 + i),
            (3, 6),
            (4 + inset, 32 - inset),
            FINISH_STEEL,
        );
        mark(
            b,
            (122 + i, 123 + i),
            (8, 10),
            (4 + inset, 32 - inset),
            FINISH_ENAMEL,
        );
    }
    armour(b, (124, 135), (9, 13), (14, 22), FINISH_STEEL);
    mark(b, (132, 135), (10, 12), (16, 20), FINISH_RUBBER);

    // Side sills step back over the central cable tray.
    for side in [(4, 6), (30, 32)] {
        carve(b, (46, 82), (8, 13), side);
        armour(b, (46, 82), (11, 12), side, FINISH_STEEL);
    }
    carve(b, (45, 84), (8, 9), (10, 25));
    // Recessed traction bay between the rear power pack and the cab.
    armour(b, (8, 96), (15, 30), (5, 31), FINISH_PLATE);
    armour(b, (10, 92), (30, 33), (7, 29), FINISH_SLATE);
    armour(b, (12, 89), (33, 35), (9, 27), FINISH_GUN);
    for side in [(4, 6), (30, 32)] {
        armour(b, (10, 31), (17, 29), side, FINISH_SLATE);
        for y in [19, 22, 25] {
            carve(b, (12, 28), (y, y + 2), side);
        }
        mark(b, (34, 79), (17, 28), side, FINISH_GUN);
        for y in [19, 24] {
            armour(b, (34, 79), (y, y + 2), side, FINISH_COPPER);
        }
        for x in [33, 54, 75] {
            armour(b, (x, x + 5), (15, 31), side, FINISH_ALLOY);
            mark(b, (x, x + 5), (15, 19), side, FINISH_SLATE);
        }
    }
    for grille in [(6, 7), (29, 30)] {
        mark(b, (12, 28), (19, 27), grille, FINISH_RUBBER);
    }
    for lip in [(3, 5), (31, 33)] {
        armour(b, (10, 82), (29, 30), lip, FINISH_PLATE);
        mark(b, (10, 31), (29, 30), lip, FINISH_ALLOY);
    }
    // Twin fan wells, protected feed rails and the exhaust at x=19.
    for x in [46, 67] {
        cyl_f(b, 1, (34, 38), (x, 18), 9, 0, Part::Armour, FINISH_STEEL);
        cyl_f(b, 1, (37, 39), (x, 18), 8, 7, Part::Armour, FINISH_COPPER);
        cyl_f(b, 1, (37, 38), (x, 18), 6, 0, Part::Armour, FINISH_RUBBER);
        cyl_f(b, 1, (38, 39), (x, 18), 2, 0, Part::Armour, FINISH_ALLOY);
        for rib in [x - 4, x, x + 4] {
            armour(
                b,
                (rib as usize, rib as usize + 1),
                (38, 39),
                (12, 25),
                FINISH_SLATE,
            );
        }
    }
    for rail in [(7, 10), (26, 29)] {
        armour(b, (30, 84), (32, 36), rail, FINISH_PLATE);
        mark(b, (34, 80), (35, 36), rail, FINISH_COPPER);
    }
    armour(b, (13, 29), (34, 37), (11, 25), FINISH_SLATE);
    cyl_f(b, 1, (36, 40), (19, 18), 5, 0, Part::Armour, FINISH_STEEL);
    cyl_f(b, 1, (39, 40), (19, 18), 3, 0, Part::Armour, FINISH_RUBBER);

    // Swept control head. The glazed band follows the slope round both
    // shoulders, behind a projecting visor and above the paired lamps.
    for h in 0usize..23 {
        let y = 15 + h;
        let front = 124 - h.saturating_sub(5) / 2;
        let side = if h >= 18 {
            8
        } else {
            4 + h.saturating_sub(10) / 2
        };
        let back = 80 + h / 3;
        let coating = if h < 8 { FINISH_PLATE } else { FINISH_IVORY };
        armour(b, (back, front - 4), (y, y + 1), (side, 36 - side), coating);
        armour(
            b,
            (front - 4, front),
            (y, y + 1),
            (side + 3, 33 - side),
            coating,
        );
        if (24..31).contains(&y) {
            mark(b, (101, front), (y, y + 1), (side, 36 - side), FINISH_GUN);
            mark(
                b,
                (103, front),
                (y, y + 1),
                (side, 36 - side),
                FINISH_SMOKED,
            );
            mark(b, (front - 5, front), (y, y + 1), (17, 19), FINISH_GUN);
        }
        if y == 28 {
            mark(b, (109, front), (y, y + 1), (side, 17), FINISH_DISPLAY);
            mark(b, (109, front), (y, y + 1), (19, 36 - side), FINISH_DISPLAY);
        }
    }
    armour(b, (91, 120), (31, 33), (6, 30), FINISH_IVORY);
    mark(b, (104, 120), (31, 32), (6, 30), FINISH_SLATE);
    armour(b, (88, 115), (33, 37), (8, 28), FINISH_IVORY);
    armour(b, (91, 113), (37, 39), (10, 26), FINISH_PLATE);
    for side in [(8, 12), (24, 28)] {
        mark(b, (93, 105), (34, 37), side, FINISH_PLATE);
    }
    mark(b, (94, 110), (38, 39), (13, 23), FINISH_SLATE);
    for x in [96, 99, 102, 105] {
        mark(b, (x, x + 1), (38, 39), (14, 22), FINISH_GUN);
    }
    armour(b, (97, 112), (39, 40), (17, 19), FINISH_ALLOY);
    for cheek in [(4, 6), (30, 32)] {
        armour(b, (86, 97), (16, 27), cheek, FINISH_IVORY);
        mark(b, (86, 89), (16, 27), cheek, FINISH_ENAMEL);
        mark(b, (92, 96), (23, 26), cheek, FINISH_GUN);
        mark(b, (92, 96), (17, 20), cheek, FINISH_SLATE);
    }
    for side in [(4, 6), (30, 32)] {
        mark(b, (100, 101), (16, 23), side, FINISH_SLATE);
        mark(b, (114, 120), (19, 21), side, FINISH_ALLOY);
    }
    for z in [8, 22] {
        armour(b, (121, 125), (16, 21), (z, z + 6), FINISH_GUN);
        mark(b, (124, 125), (17, 19), (z + 1, z + 5), FINISH_CORE);
    }
}

/// Open-topped hopper. All frame members are outside the 92 x 22
/// cargo well used by the fill pass in blast/rail.rs.
pub(super) fn hopper(b: &mut UnitBody) {
    for x in [26, 94] {
        bogie(b, x, 18);
    }
    armour(b, (4, 116), (8, 13), (5, 31), FINISH_GUN);
    for end in [(4, 10), (110, 116)] {
        for corner in [(5, 9), (27, 31)] {
            carve(b, end, (8, 12), corner);
            mark(b, end, (12, 13), corner, FINISH_STEEL);
        }
    }
    for drawbar in [(0, 5), (115, 120)] {
        armour(b, drawbar, (9, 12), (14, 22), FINISH_STEEL);
        mark(b, drawbar, (10, 11), (16, 20), FINISH_GUN);
    }
    // Suspended discharge gates between the trucks.
    for x in [42, 63] {
        armour(b, (x, x + 15), (6, 8), (10, 26), FINISH_SLATE);
        for gate in [(5, 10), (26, 31)] {
            armour(b, (x + 1, x + 14), (6, 9), gate, FINISH_SLATE);
            mark(b, (x + 3, x + 12), (7, 8), gate, FINISH_ENAMEL);
        }
    }
    armour(b, (10, 110), (13, 16), (5, 31), FINISH_STEEL);
    // Closed discharge flaps sit flush with the floor, below the ore.
    for x in [42, 63] {
        mark(b, (x, x + 15), (15, 16), (10, 26), FINISH_GUN);
        for z in [11, 19] {
            mark(b, (x + 1, x + 14), (15, 16), (z, z + 6), FINISH_SLATE);
        }
    }
    for end in [(10, 14), (106, 110)] {
        armour(b, end, (16, 30), (5, 31), FINISH_SLATE);
        mark(b, end, (28, 30), (5, 31), FINISH_ALLOY);
        for z in [8, 24] {
            mark(b, end, (18, 27), (z, z + 4), FINISH_PLATE);
        }
    }
    for side in [(5, 7), (29, 31)] {
        armour(b, (10, 110), (16, 30), side, FINISH_PLATE);
        carve(b, (38, 82), (8, 13), side);
    }
    for side in [(4, 7), (29, 32)] {
        armour(b, (10, 110), (21, 28), side, FINISH_PLATE);
        mark(b, (10, 110), (26, 28), side, FINISH_SLATE);
    }
    for rim in [(3, 7), (29, 33)] {
        armour(b, (10, 110), (28, 30), rim, FINISH_ALLOY);
    }
    // Access to the loading rim on the brake end.
    for y in [14, 17, 20, 23, 26] {
        armour(b, (8, 10), (y, y + 1), (15, 21), FINISH_ALLOY);
    }
    for z in [14, 21] {
        armour(b, (8, 10), (13, 30), (z, z + 1), FINISH_STEEL);
    }
    // Inclined load paths from the top chord into the axle bolsters.
    for h in 0..15 {
        let inset = h / 3;
        let y = 13 + h;
        for x in [17 - inset, 31 + inset, 84 - inset, 98 + inset] {
            for side in [(3, 6), (30, 33)] {
                armour(b, (x, x + 5), (y, y + 1), side, FINISH_STEEL);
            }
        }
    }
    for side in [(3, 6), (30, 33)] {
        for x in [12, 100] {
            armour(b, (x, x + 8), (27, 31), side, FINISH_ENAMEL);
            mark(b, (x + 2, x + 6), (30, 31), side, FINISH_GUN);
        }
        armour(b, (57, 63), (13, 29), side, FINISH_SLATE);
        mark(b, (57, 63), (22, 26), side, FINISH_IVORY);
    }
}

/// Shield borer. The stationary shroud surrounds the thrust rams, behind a
/// stepped face wheel. Teeth and spoil ports are part of the damage volume.
pub(super) fn borer(b: &mut UnitBody) {
    for x in [27, 87] {
        bogie(b, x, 19);
    }
    armour(b, (10, 114), (8, 15), (4, 34), FINISH_GUN);
    armour(b, (4, 10), (9, 13), (14, 24), FINISH_STEEL);
    mark(b, (4, 6), (10, 12), (17, 21), FINISH_RUBBER);
    for sill in [(4, 7), (31, 34)] {
        mark(b, (10, 106), (12, 14), sill, FINISH_STEEL);
        carve(b, (39, 75), (8, 12), sill);
    }
    carve(b, (39, 73), (8, 9), (7, 31));
    carve(b, (47, 66), (9, 10), (8, 30));
    // Rear power pack and the covered spoil conveyor.
    armour(b, (10, 86), (15, 31), (8, 30), FINISH_PLATE);
    armour(b, (13, 84), (31, 34), (10, 28), FINISH_SLATE);
    armour(b, (13, 78), (34, 37), (12, 26), FINISH_GUN);
    armour(b, (13, 75), (37, 39), (14, 24), FINISH_SLATE);
    for side in [(11, 14), (24, 27)] {
        armour(b, (12, 73), (36, 39), side, FINISH_ENAMEL);
    }
    for x in [17, 39, 61] {
        armour(b, (x, x + 5), (34, 40), (10, 28), FINISH_STEEL);
        mark(b, (x, x + 5), (38, 40), (12, 26), FINISH_ALLOY);
    }
    for x in [24, 46] {
        for j in [0, 3, 6, 9] {
            mark(b, (x + j, x + j + 2), (38, 39), (16, 22), FINISH_GUN);
        }
    }
    for side in [(5, 8), (30, 33)] {
        armour(b, (10, 39), (16, 29), side, FINISH_SLATE);
        mark(b, (12, 37), (27, 29), side, FINISH_ALLOY);
        for x in [13, 18, 23, 28, 33] {
            carve(b, (x, x + 3), (18, 27), side);
        }

        for y in [19, 25] {
            armour(b, (43, 69), (y, y + 3), side, FINISH_COPPER);
        }
        for x in [41, 66] {
            armour(b, (x, x + 5), (16, 32), side, FINISH_STEEL);
        }
    }
    for recess in [(8, 9), (29, 30)] {
        mark(b, (13, 36), (18, 27), recess, FINISH_GUN);
        mark(b, (42, 71), (18, 29), recess, FINISH_GUN);
    }
    // Concentric bearing seats and four exposed hydraulic cylinders.
    let axis = (23, 19);
    cyl_f(b, 0, (73, 99), axis, 15, 0, Part::Armour, FINISH_SLATE);
    cyl_f(b, 0, (74, 84), axis, 16, 0, Part::Armour, FINISH_ENAMEL);
    cyl_f(b, 0, (85, 97), axis, 15, 0, Part::Armour, FINISH_PLATE);
    cyl_f(b, 0, (98, 115), axis, 11, 0, Part::Armour, FINISH_GUN);
    for y in [15, 31] {
        for z in [10, 28] {
            cyl_f(b, 0, (91, 104), (y, z), 4, 0, Part::Armour, FINISH_STEEL);
            cyl_f(b, 0, (104, 115), (y, z), 2, 0, Part::Armour, FINISH_ALLOY);
            cyl_f(b, 0, (102, 105), (y, z), 3, 0, Part::Armour, FINISH_COPPER);
        }
    }
    armour(b, (86, 103), (34, 39), (13, 25), FINISH_PLATE);
    armour(b, (89, 101), (39, 40), (15, 23), FINISH_SLATE);
    mark(b, (101, 103), (36, 38), (15, 23), FINISH_DISPLAY);

    for side in [(4, 6), (33, 35)] {
        mark(b, (87, 95), (21, 26), side, FINISH_SLATE);
        mark(b, (89, 93), (22, 24), side, FINISH_IVORY);
    }
    for z in [6, 28] {
        armour(b, (98, 111), (11, 15), (z, z + 4), FINISH_SLATE);
    }
    cyl_f(b, 0, (112, 124), axis, 16, 0, Part::Armour, FINISH_STEEL);
    cyl_f(b, 0, (114, 121), axis, 16, 14, Part::Armour, FINISH_ENAMEL);
    cyl_f(b, 0, (123, 127), axis, 16, 13, Part::Armour, FINISH_GUN);
    cyl_f(b, 0, (123, 125), axis, 12, 0, Part::Armour, FINISH_RUBBER);
    // Eight cutting arms over recessed spoil channels.
    for i in 0..4 {
        let d = 2 * i + 2;
        for sign in [-1, 1] {
            let k = sign * d;
            for c in [(23 + k, 19 + k), (23 + k, 19 - k)] {
                cyl_f(b, 0, (124, 127), c, 2, 0, Part::Armour, FINISH_STEEL);
            }
        }
    }
    armour(b, (124, 127), (21, 26), (6, 33), FINISH_SLATE);
    armour(b, (124, 127), (10, 37), (17, 22), FINISH_SLATE);
    for tooth in [
        (23, 5),
        (23, 33),
        (9, 19),
        (37, 19),
        (13, 9),
        (33, 9),
        (13, 29),
        (33, 29),
    ] {
        cyl_f(b, 0, (125, 129), tooth, 2, 0, Part::Armour, FINISH_ENAMEL);
        cyl_f(b, 0, (129, 130), tooth, 1, 0, Part::Armour, FINISH_ALLOY);
    }
    cyl_f(b, 0, (126, 128), axis, 5, 0, Part::Armour, FINISH_COPPER);
    cyl_f(b, 0, (128, 130), axis, 3, 0, Part::Armour, FINISH_STEEL);
}

/// Each 6 m bay has two recessed web panels. Their steel forms the
/// lower flanges, leaving both the support plane and the deck mass intact.
pub(super) fn deck(b: &mut UnitBody, lanes: usize, slots: usize, scale: usize) {
    let n = 60 * slots / scale;
    let h = 16 / scale;
    let w = (40 * lanes - 4) / scale;
    let bottom = 8 / scale - 1;
    for lane in 0..lanes {
        let z = (40 * lane + 18) / scale;
        if scale == 1 {
            bogie(b, 17, z);
            bogie(b, n - 17, z);
        } else {
            wide_bogie(b, 8, z);
            wide_bogie(b, n - 9, z);
        }
    }
    armour(b, (2, n - 2), (bottom, h), (1, w - 1), FINISH_GUN);
    armour(b, (3, n - 3), (h - 2, h), (2, w - 2), FINISH_PLATE);
    for edge in [(1, 2), (w - 2, w - 1)] {
        mark(b, (3, n - 3), (h - 2, h), edge, FINISH_STEEL);
    }
    for slot in 0..slots {
        let x = 60 * slot / scale;
        let depth = 3 / scale;
        for start in [x + 8 / scale, x + 34 / scale] {
            let span = (start, start + 18 / scale);
            for edge in [(1, 2), (w - 2, w - 1)] {
                carve(b, span, (10 / scale, 10 / scale + depth), edge);
            }
            for flange in [(1, 1 + depth), (w - 1 - depth, w - 1)] {
                armour(b, span, (bottom - 1, bottom), flange, FINISH_SLATE);
            }
        }
        let post = (x + 26 / scale, x + 34 / scale);
        for edge in [(1, 3), (w - 3, w - 1)] {
            mark(b, post, (bottom + 1, h - 1), edge, FINISH_STEEL);
            mark(b, post, (h - 2, h), edge, FINISH_ENAMEL);
        }
        // Flush tie-down channels run along each lane. Keep the centre
        // quiet under the mounted weapons and machinery.
        let top = (h - 1, h);
        for lane in 0..lanes {
            let z = (40 * lane + 18) / scale;
            for k in [z - 14 / scale, z + 10 / scale] {
                mark(
                    b,
                    (x + 5 / scale, x + 55 / scale),
                    top,
                    (k, k + 4 / scale),
                    FINISH_SLATE,
                );
                mark(
                    b,
                    (x + 9 / scale, x + 51 / scale),
                    top,
                    (k + 1, k + 2),
                    FINISH_GUN,
                );
                for i in [x + 10 / scale, x + 44 / scale] {
                    mark(b, (i, i + 6 / scale), top, (k, k + 4 / scale), FINISH_ALLOY);
                }
            }
            for i in [x + 4 / scale, x + 54 / scale] {
                mark(
                    b,
                    (i, i + 2 / scale),
                    top,
                    (z - 10 / scale, z + 10 / scale),
                    FINISH_SLATE,
                );
            }
        }
    }
    for lane in 0..lanes {
        let z = (40 * lane + 18) / scale;
        for socket in [(0, 3), (n - 3, n)] {
            armour(b, socket, (bottom, h - 2), (z - 2, z + 2), FINISH_STEEL);
        }
        for end in [(2, 6), (n - 6, n - 2)] {
            for k in [z - 14 / scale, z + 8 / scale] {
                mark(b, end, (bottom + 1, h), (k, k + 6 / scale), FINISH_ENAMEL);
            }
        }
    }
}
