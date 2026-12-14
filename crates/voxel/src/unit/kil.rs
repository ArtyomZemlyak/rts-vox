//! Compact KIL assembly hall. Dimensions in cells, +X towards the service end.
//! The launch lane is open down to terrain, including under the door.
use super::*;

pub const CELL: usize = 4; // decimetres
pub const LENGTH: usize = 80;
pub const WIDTH: usize = 60;
pub const BAY: usize = 56;
pub const DOOR: usize = 5;

#[derive(Clone, Copy)]
pub struct Plan {
    pub width: usize,
    pub height: usize,
}
impl Plan {
    pub fn new(tier: u8) -> Self {
        let (width, height) = match tier {
            1 => (24, 16),
            2 => (28, 20),
            3 => (42, 28),
            4 => (44, 32),
            _ => panic!("invalid factory tier"),
        };
        Self { width, height }
    }
    pub fn opening(self) -> (i32, i32) {
        ((self.width * CELL) as i32, (self.height * CELL) as i32)
    }
}
pub const HALF_LENGTH: i32 = (LENGTH * CELL / 2) as i32;
pub const BIRTH_OFFSET: i32 = HALF_LENGTH - (BAY * CELL / 2) as i32;
pub const BAY_END: i32 = (BAY * CELL) as i32 - HALF_LENGTH;

type Span = (usize, usize);
fn block(b: &mut UnitBody, x: Span, y: Span, z: Span, f: u8) {
    fill_f(b, x, y, z, Part::Armour, f);
}
fn pair(b: &mut UnitBody, x: Span, y: Span, z: Span, f: u8) {
    block(b, x, y, z, f);
    block(b, x, y, (WIDTH - z.1, WIDTH - z.0), f);
}

// Large recessed fans with six swept vanes and an amber spindle.
fn fans(b: &mut UnitBody, tier: usize) {
    let places: &[usize] = match tier {
        1 => &[39],
        2 => &[31, 52],
        _ => &[24, 42, 60],
    };
    for &x in places {
        pair(b, (x - 7, x + 7), (1, 15), (1, 5), FINISH_STEEL);
        pair(b, (x - 6, x + 6), (2, 14), (0, 3), FINISH_RUBBER);
        for i in 0..12 {
            for j in 0..12 {
                let (u, v) = (2 * i as i32 - 11, 2 * j as i32 - 11);
                let r = u * u + v * v;
                let sector = fx::angle::norm(fx::angle::atan2(i64::from(u), i64::from(v))) * 6
                    % fx::angle::FULL;
                let f = if r <= 10 {
                    FINISH_ENAMEL
                } else if r <= 18 {
                    FINISH_COPPER
                } else if r >= 123 {
                    FINISH_SLATE
                } else if sector < fx::angle::FULL / 3 {
                    FINISH_STEEL
                } else {
                    continue;
                };
                pair(b, (x - 6 + i, x - 5 + i), (2 + j, 3 + j), (0, 1), f);
            }
        }
    }
}

fn elevation(b: &mut UnitBody, plan: Plan, tier: usize) {
    let h = plan.height;
    let jamb = (WIDTH - plan.width) / 2;
    // Foundations and continuous structural wall. The two lower tiers have
    // service aisles between these columns and the production lane.
    pair(b, (4, 79), (0, 3), (1, jamb), FINISH_GUN);
    pair(b, (6, 78), (3, h + 2), (4, 7), FINISH_PLATE);
    pair(b, (6, 78), (h - 3, h + 2), (3, 7), FINISH_SMOKED);
    for x in 7..76 {
        let f = match x % 6 {
            0 => FINISH_GUN,
            1 => FINISH_SMOKED,
            _ => FINISH_DISPLAY,
        };
        pair(b, (x, x + 1), (h - 2, h), (3, 4), f);
    }
    for x in [7, 15, 69, 75] {
        pair(b, (x, x + 3), (0, h + 3), (2, 7), FINISH_SLATE);
        pair(b, (x, x + 3), (3, 5), (1, 3), FINISH_ENAMEL);
        pair(b, (x, x + 3), (h - 1, h), (1, 3), FINISH_ALLOY);
    }
    for x in [10, 70] {
        pair(b, (x, x + 5), (1, 11), (0, 5), FINISH_GUN);
        pair(b, (x + 1, x + 4), (2, 10), (0, 1), FINISH_STEEL);
        for y in [4, 6, 8] {
            pair(b, (x + 1, x + 4), (y, y + 1), (0, 1), FINISH_SLATE);
        }
        pair(b, (x + 1, x + 4), (9, 10), (0, 1), FINISH_CORE);
    }
    let y = (h - 5).max(10);
    pair(b, (13, 72), (y, y + 2), (2, 5), FINISH_COPPER);
    for x in (17..71).step_by(7) {
        pair(b, (x, x + 1), (y, y + 2), (1, 4), FINISH_STEEL);
    }
    fans(b, tier);
    // Buttressed orange arch, clear rectangular throat and empty door track.
    pair(b, (3, 10), (0, h + 3), (4, jamb), FINISH_SLATE);
    for y in 0..h + 3 {
        let nose = if y < 6 { 0 } else { ((y - 6) / 2).min(3) };
        pair(b, (nose, 6), (y, y + 1), (jamb - 5, jamb), FINISH_ENAMEL);
        pair(
            b,
            (nose, nose + 1),
            (y, y + 1),
            (jamb - 1, jamb),
            FINISH_COPPER,
        );
        if y >= 3 && y + 3 < h {
            pair(
                b,
                (nose, nose + 1),
                (y, y + 1),
                (jamb - 4, jamb - 2),
                FINISH_DISPLAY,
            );
        }
    }
    pair(b, (0, 7), (0, 2), (jamb - 6, jamb), FINISH_GUN);
    block(
        b,
        (3, 9),
        (h, h + 4),
        (jamb - 4, WIDTH - jamb + 4),
        FINISH_ENAMEL,
    );
    block(b, (2, 4), (h + 1, h + 3), (23, 37), FINISH_GUN);
    for i in 0..tier {
        let z = 30 - 2 * tier + i * 4;
        block(b, (2, 3), (h + 1, h + 3), (z, z + 2), FINISH_OPTIC);
    }
    pair(b, (5, 10), (h + 3, h + 5), (5, 10), FINISH_GUN);
    pair(b, (6, 8), (h + 5, h + 8), (6, 8), FINISH_STEEL);
    pair(b, (6, 8), (h + 8, h + 9), (6, 8), FINISH_CORE);
}

fn assembly(b: &mut UnitBody, plan: Plan) {
    let h = plan.height;
    let edge = (WIDTH - plan.width) / 2;
    // Inside the hall, overhead rails, lit work stations and paired gantries.
    pair(b, (6, 58), (h, h + 2), (edge + 2, edge + 4), FINISH_COPPER);
    for x in [11, 23, 35, 47] {
        pair(b, (x, x + 4), (3, h), (6, edge), FINISH_STEEL);
        pair(b, (x, x + 4), (3, 7), (edge - 2, edge), FINISH_GUN);
        pair(b, (x, x + 4), (7, 8), (edge - 2, edge), FINISH_ENAMEL);
        pair(b, (x + 1, x + 3), (9, h - 2), (edge - 1, edge), FINISH_CORE);
        block(
            b,
            (x, x + 3),
            (h, h + 1),
            (edge + 4, WIDTH - edge - 4),
            FINISH_SLATE,
        );
        block(b, (x + 1, x + 2), (h, h + 1), (26, 34), FINISH_OPTIC);
    }
    // Rear power block and a recessed service rack.
    block(b, (BAY, 78), (0, h + 2), (5, 55), FINISH_GUN);
    block(b, (BAY, 58), (2, h - 2), (17, 43), FINISH_SLATE);
    for z in (18..43).step_by(5) {
        block(b, (BAY, 58), (3, h - 4), (z, z + 3), FINISH_SMOKED);
        block(b, (BAY, 57), (4, h - 6), (z + 1, z + 2), FINISH_ENERGY);
        block(b, (78, 80), (2, h - 4), (z, z + 2), FINISH_STEEL);
    }
    block(b, (78, 80), (h - 4, h), (9, 51), FINISH_PLATE);
    block(b, (78, 80), (h - 3, h - 2), (16, 44), FINISH_DISPLAY);
    fill_f(b, (61, 69), (2, 10), (26, 34), Part::Core, FINISH_COPPER);
    fill_f(b, (70, 77), (3, 12), (12, 23), Part::Engine, FINISH_STEEL);
    fill_f(
        b,
        (72, 77),
        (h - 4, h),
        (37, 46),
        Part::Sensor,
        FINISH_OPTIC,
    );
}

fn roof(b: &mut UnitBody, plan: Plan, tier: usize) {
    let h = plan.height;
    block(b, (6, 78), (h + 2, h + 5), (3, 57), FINISH_IVORY);
    pair(b, (7, 78), (h + 1, h + 3), (2, 5), FINISH_ALLOY);
    let lift = tier - 1;
    block(b, (10, 59), (h + 5, h + 5 + lift), (12, 48), FINISH_IVORY);
    for x in [11, 26, 41, 56] {
        for z in 2usize..30 {
            let rise = (z.saturating_sub(5) / 2).min(lift + 1);
            let top = h + 6 + rise;
            pair(b, (x, x + 4), (h + 1, top), (z, z + 1), FINISH_ALLOY);
            pair(b, (x + 1, x + 3), (h + 1, top), (z, z + 1), FINISH_IVORY);
        }
        pair(b, (x, x + 4), (h + 1, h + 4), (1, 3), FINISH_PLATE);
        pair(b, (x + 1, x + 3), (h + 2, h + 4), (1, 2), FINISH_DISPLAY);
        if x != 56 {
            let top = h + 5 + lift;
            block(b, (x + 5, x + 9), (top - 1, top), (19, 41), FINISH_GUN);
            for z in (20..40).step_by(4) {
                block(b, (x + 6, x + 8), (top - 1, top), (z, z + 3), FINISH_SMOKED);
                block(
                    b,
                    (x + 6, x + 7),
                    (top - 1, top),
                    (z, z + 3),
                    FINISH_DISPLAY,
                );
            }
        }
    }
    // Service bridge, louvres and copper bus bars.
    let top = h + 8 + tier;
    block(b, (60, 76), (h + 5, top), (15, 45), FINISH_PLATE);
    block(b, (61, 75), (top, top + 1), (16, 44), FINISH_SLATE);
    block(b, (60, 61), (h + 6, h + 7), (18, 42), FINISH_DISPLAY);
    for x in (63..75).step_by(3) {
        block(b, (x, x + 1), (top, top + 1), (19, 41), FINISH_GUN);
    }
    for x in [62, 66, 70] {
        pair(b, (x, x + 2), (h + 5, h + 7), (8, 17), FINISH_COPPER);
        pair(b, (x, x + 2), (h + 2, h + 6), (7, 10), FINISH_COPPER);
    }
    if tier >= 3 {
        let end = top + if tier == 4 { 10 } else { 5 };
        pair(b, (63, 73), (top, end), (14, 24), FINISH_GUN);
        pair(b, (64, 72), (top + 1, end), (13, 15), FINISH_STEEL);
        pair(b, (65, 71), (top + 1, end - 1), (13, 14), FINISH_SMOKED);
        pair(b, (63, 73), (end - 2, end), (14, 24), FINISH_ENAMEL);
        pair(b, (64, 72), (end, end + 1), (15, 23), FINISH_RUBBER);
        for z in [16, 19, 22] {
            pair(b, (64, 72), (end, end + 1), (z, z + 1), FINISH_STEEL);
        }
    }
}

pub fn factory(tier: u8) -> UnitBody {
    let plan = Plan::new(tier);
    let top = plan.height
        + 9
        + usize::from(tier)
        + match tier {
            3 => 5,
            4 => 10,
            _ => 0,
        };
    let mut b = UnitBody::new_scaled(
        LENGTH as u8,
        top as u8,
        WIDTH as u8,
        8,
        CELL as u16 * WORLD_MM,
    );
    elevation(&mut b, plan, tier as usize);
    assembly(&mut b, plan);
    roof(&mut b, plan, tier as usize);
    b.turret_y = b.vol.ny;
    seat(b, "KIL")
}
