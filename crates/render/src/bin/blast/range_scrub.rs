//! Patchy scrub on scree fans and fine-leaved willow colonising the wet
//! margin. Clumps are anchored to simulation columns and grouped by tile.
use super::range_landscape::{downhill, ground, hash, roll};
use super::*;
use bevy::render::storage::ShaderBuffer;
use render::gas::plant_cover::{PlantCover, TILE};
use render::ground_survey::GroundSurvey;
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

#[derive(Clone, Copy)]
struct Bush {
    base: [i32; 3],
    radius: f32,
    moisture: f32,
    seed: u32,
}

impl Bush {
    fn branch_heading(&self, i: u32) -> f32 {
        (roll(self.seed, 1) + i as f32 * 0.38197 + roll(self.seed, i * 10 + 91) * 0.091)
            * std::f32::consts::TAU
    }

    fn bunch_heading(&self) -> f32 {
        roll(self.seed, 2) * std::f32::consts::TAU
    }

    fn present(&self, sim: &BlastRange) -> bool {
        let [x, y, z] = self.base;
        let material = |h| sim_core::blast::material(&sim.world, [x, h, z]);
        matches!(material(y - 1), 1 | 6 | 7 | 8 | 10)
            && material(y) == 0
            && !grass::is_water_submerged(sim, x, y, z)
    }

    /// One anchored strip with a turning shoulder per branch. A marsh
    /// clump keeps more sprays, while a dry plant trades the old flat
    /// cards for a similar vertex budget spread over fewer curved stems.
    fn sprays(
        &self,
        geo: &mut grass::TileGeometry,
        grade: Vec2,
        variant: u32,
        colour: Vec3,
        marsh: bool,
    ) {
        let base = Vec3::from_array(self.base.map(|c| c as f32)) + Vec3::new(0.5, -1.02, 0.5);
        let r = |i| roll(self.seed, i);
        let narrow = matches!(variant, 2..=5 | 7);
        let rays = if marsh {
            let count = r(27);
            3 + u32::from(count > 0.35) + u32::from(count > 0.86)
        } else if narrow {
            2
        } else if self.radius < 4. {
            3
        } else {
            4
        };
        for i in 0..rays {
            let uid = i * 10 + 91;
            let angle = if rays == 2 && i == 1 {
                self.branch_heading(0) + 1.16 + r(uid) * 0.86
            } else {
                self.branch_heading(i)
            };
            let (sin, cos) = angle.sin_cos();
            let forward = Vec3::new(sin, 0., cos);
            let across = Vec3::new(-cos, 0., sin);
            let (reach, h, width) = if marsh {
                let reach = if variant == 2 {
                    0.44 + 0.51 * r(uid + 3)
                } else {
                    0.13 + 0.48 * r(uid + 3)
                };
                let h = self.radius * (1.24 + 0.78 * r(uid + 4) - reach * 0.38);
                (reach, h, self.radius * (0.32 + r(uid + 2) * 0.37))
            } else {
                let spread = if narrow {
                    0.38
                } else if variant == 6 {
                    0.65
                } else {
                    1.
                };
                // Leave an upright crown. The outer leaves are shorter,
                // heavier and more exposed to direct sunlight.
                let reach = if i == 0 {
                    0.09 + 0.14 * r(uid + 3)
                } else {
                    (0.35 + r(uid + 3) * 0.68) * spread
                };
                let h = self.radius
                    * (0.89 + 0.41 * self.moisture)
                    * (1.31 - reach * 0.51)
                    * (0.79 + 0.42 * r(uid + 4));
                (reach, h, self.radius * (0.52 + r(uid + 2) * 0.38))
            };
            // Keep a tall centre among the reeds. The outer sprays
            // flatten and spread, closing gaps near the water line.
            let lateral = narrow && i != 0;
            let (reach, h, width) = if lateral {
                (reach * 1.26, h * (0.73 + 0.18 * r(uid + 7)), width * 1.14)
            } else {
                (reach, h, width)
            };
            let sweep = r(uid + 5) * 0.48 - 0.24;
            let light = if marsh { 1. } else { 0.81 + 0.23 * reach };
            let tint = colour * ((0.80 + 0.31 * r(uid + 6)) * light);
            let j = geo.positions.len() as u32;
            let foot = if narrow { 0.43 } else { 0.34 };
            let shoulder = if lateral { 0.89 } else { 0.76 };
            for (t, lean, span) in [(0., 0., foot), (0.53, 0.26, shoulder), (1., 1., 1.)] {
                let centre = base
                    + Vec3::Y * (t * h)
                    + (forward * reach + across * sweep) * (lean * self.radius);
                let tangent = (across - forward * (sweep * t)).normalize();
                for u in [0., 1.] {
                    let edge = tangent * (2. * u - 1.);
                    let mut pos = centre + edge * (width * span);
                    let soil = grade.dot((pos - base).xz());
                    // Keep the short outer blades above steep banks.
                    let follow = if lateral {
                        let limit = h * 0.22 * t;
                        soil - (soil * 0.51 * t).clamp(-limit, limit)
                    } else {
                        soil * (1. - 0.51 * t)
                    };
                    pos.y += follow;
                    let normal = (Vec3::Y * (0.56 + lean * reach) + forward * 0.83 + edge * 0.42)
                        .normalize();
                    geo.positions.push(pos.to_array());
                    geo.normals.push(normal.to_array());
                    geo.colors
                        .push((tint * (0.42 + 0.55 * t)).extend(1.).to_array());
                    geo.uvs.push([
                        ((variant & 3) as f32 + 0.012 + u * 0.976) * 0.25,
                        (variant / 4) as f32 * 0.5 + 0.003 + (1. - t) * 0.494,
                    ]);
                    geo.uvs_b
                        .push([(pos.y - self.base[1] as f32 - follow).max(0.), h.max(0.5)]);
                }
            }
            for k in [j, j + 2] {
                geo.indices.extend([k, k + 1, k + 3, k, k + 3, k + 2]);
            }
        }
    }

    fn emit(&self, geo: &mut grass::TileGeometry, fields: &GroundSurvey, floodplain: bool) {
        let [x, _, z] = self.base;
        let shore = floodplain
            && self.moisture > 0.54
            && fields.channel(x, z, 3, 2).max(fields.channel(x, z, 4, 2)) > 0.05;
        self.emit_on(geo, plant_grade(fields, x, z), shore);
    }

    fn emit_on(&self, geo: &mut grass::TileGeometry, grade: Vec2, shore: bool) {
        let r = |i| roll(self.seed, i);
        let wet = self.moisture;
        let variant = if wet > 0.54 && r(36) < 0.78 {
            if r(41) < 0.45 {
                2
            } else {
                5
            }
        } else if self.radius < 3.9 || r(37) < 0.32 {
            [3, 4, 7][(self.seed % 3) as usize]
        } else if r(38) < 0.46 {
            6
        } else {
            self.seed & 1
        };
        let narrow = matches!(variant, 2..=5 | 7);
        let gold = Vec3::new(0.62, 0.47, 0.24);
        let olive = Vec3::new(0.24, 0.34, 0.16);
        let colour = if variant == 6 {
            Vec3::new(0.36, 0.40, 0.23).lerp(Vec3::new(0.17, 0.27, 0.16), r(19))
        } else if variant >= 4 {
            Vec3::new(0.47, 0.41, 0.27).lerp(Vec3::new(0.39, 0.50, 0.24), wet)
        } else if narrow {
            Vec3::new(0.67, 0.59, 0.42).lerp(Vec3::new(0.47, 0.61, 0.29), wet)
        } else {
            gold.lerp(olive, (0.53 * r(4) + 0.61 * wet).min(1.0))
        } * (0.74 + r(8) * 0.59);
        self.sprays(
            geo,
            grade,
            variant,
            colour,
            shore && matches!(variant, 2 | 5),
        );
    }
}

/// Low scrub stays visible beyond the 96 m fine grass ring. The first
/// branch sets the same heading as the ground contact stamp.
fn emit_bunch(
    geo: &mut grass::TileGeometry,
    site: &Bush,
    fields: &GroundSurvey,
    floodplain: bool,
) {
    emit_bunch_at(geo, site, plant_grade(fields, site.base[0], site.base[2]), floodplain);
}

fn emit_bunch_at(geo: &mut grass::TileGeometry, site: &Bush, grade: Vec2, floodplain: bool) {
    let r = |i| roll(site.seed, i);
    let [x, y, z] = site.base;
    let base = Vec3::new(x as f32 + 0.5, y as f32 - 0.84, z as f32 + 0.5);
    let wet = site.moisture;
    let hearty = ((site.radius - 3.2) * 0.29).clamp(0., 1.);
    let sage = range_fringes::patch(x, z, 90, [17, 31]);
    let dry = (1. - 1.18 * wet).clamp(0.19, 1.);
    let variant = if r(8) < (0.057 + 0.91 * hearty * sage) * dry {
        6u32
    } else if wet > 0.36 && r(66) < wet * 0.91 {
        if r(67) < 0.46 {
            1
        } else {
            2
        }
    } else if r(9) > 0.64 {
        4
    } else if r(5) < 0.09 + 0.77 * sage {
        3
    } else {
        7
    };
    let tint = if variant == 6 {
        Vec3::new(0.44, 0.48, 0.33).lerp(Vec3::new(0.18, 0.33, 0.16), wet) * (0.71 + 0.59 * r(3))
    } else {
        Vec3::new(0.65, 0.53, 0.31).lerp(Vec3::new(0.28, 0.43, 0.17), wet) * (0.66 + 0.54 * r(3))
    };
    let broad = variant == 6 || variant == 1;
    let width = site.radius * (0.92 + 0.38 * r(17));
    let height = if broad {
        1.10 + width * (0.55 + 0.45 * r(4))
    } else {
        (0.91 + width * (0.41 + 0.42 * r(4))).max(1.9)
    };
    let heading = site.bunch_heading();
    // Correlate the straw and leaf colours along a bank instead of
    // sprinkling equally bright individual plants across the scene.
    let ochre = range_fringes::patch(x, z, 260, [43, 59]);
    let dye = Vec3::new(0.89, 1.03, 1.16).lerp(Vec3::new(1.11, 0.99, 0.85), ochre);
    let tint = tint * dye.lerp(Vec3::ONE, 0.47 * wet);
    let fans = if broad && site.radius > 5.5 { 3 } else { 2 };
    let crown = floodplain && fans == 3;
    // Root, shoulder and tip. Each spray starts almost upright, then
    // folds out and turns independently. Stems share the surveyed root
    // even on a grade. Only the tip reaches the full wind displacement.
    for i in 0..fans {
        let angle = heading
            + match i {
                0 => 0.,
                1 if fans == 2 => 1.21 + 0.95 * r(6),
                1 => 1.31 + 1.14 * r(24),
                _ => 3.52 + 1.54 * r(25),
            };
        // Each clump carries upright seed heads or woody tips above
        // side leaves that splay low into neighbouring crowns.
        let side_leaf = i != 0 && !broad;
        let rise = (0.84 + 0.33 * r(11 + i)) * if side_leaf { 0.76 } else { 1. };
        let lean = if i == 0 {
            0.08 + 0.16 * r(26)
        } else {
            (if side_leaf { 0.62 } else { 0.39 }) + 0.25 * r(27 + i)
        };
        let twist = (r(31 + i) - 0.5) * 0.34;
        let reach = 0.58 + 0.23 * r(36 + i);
        let scale = if crown {
            [1.06, 0.89, 0.73][i as usize]
        } else {
            1. - 0.09 * i as f32
        };
        let spread = if broad { 0.2 } else { 0.24 };
        let axis = Vec3::new(angle.sin(), 0., angle.cos());
        let wind = Vec3::new(-axis.z, 0., axis.x);
        let j = geo.positions.len() as u32;
        for (t, span, bend, lift) in [
            (0., spread, 0., 0.),
            (0.51, reach * if side_leaf { 0.95 } else { 0.78 }, 0.24, 0.61),
            (1., reach, 1., 1.),
        ] {
            for u in [0., 1.] {
                let s = u * 2. - 1.;
                let side = axis * s;
                let offset = width * (side * span + wind * (lean * bend + twist * s * t));
                let slope_y = grade.dot(offset.xz());
                let above = height * lift * (rise - 0.39 * twist * s) * scale;
                let pos = base + offset + Vec3::Y * (above + slope_y);
                let normal =
                    (Vec3::Y + side * (0.24 + 0.17 * t) + wind * (0.19 + 0.72 * bend)).normalize();
                geo.positions.push(pos.to_array());
                geo.normals.push(normal.to_array());
                geo.colors
                    .push((tint * (0.43 + lift * 0.63)).extend(1.).to_array());
                geo.uvs.push([
                    ((variant & 3) as f32 + 0.012 + u * 0.976) * 0.25,
                    (variant / 4) as f32 * 0.5 + 0.003 + (1. - t) * 0.494,
                ]);
                geo.uvs_b.push([(above - 0.84).max(0.0), height.max(0.5)]);
            }
        }
        for a in [j, j + 2] {
            geo.indices.extend([a, a + 1, a + 3, a, a + 3, a + 2]);
        }
    }
}

/// Keep the fine ring's 2.8 m seed beds, but group persistent plants
/// at the 9.5 m hummock scale. The survey's litter is habitat history,
/// so clearing a tree never rerolls the surviving vegetation around it.
fn bed_chance(bed: f32, hummock: f32, litter: f32) -> f32 {
    (0.28 + 0.72 * bed + 1.34 * (hummock - 0.65) + 0.16 * litter).clamp(0., 1.)
}

/// Branch in sheltered beds. Keep a share of long runners on open soil.
/// Both forms use the same root, number of children and size falloff.
fn runner(drift: Vec2, child: u32, seed: u32, forked: bool) -> (Vec2, f32) {
    if child == 0 {
        return (Vec2::ZERO, 1.);
    }
    let rank = child.div_ceil(2) as f32;
    let dx = roll(seed, 18) - 0.5;
    let dz = roll(seed, 13) - 0.5;
    let (along, across) = if forked {
        // The first pair spread around the parent. A third arm forks
        // in the gap, then the final pair extend the two outer shoots.
        // Keep the roots distinct even after rounding to whole voxels.
        let (x, z) = match child {
            1 => (4.6, 0.6),
            2 => (-3.8, 3.4),
            3 => (1.4, -5.2),
            4 => (-6.4, -1.3),
            _ => (6.4, -4.6),
        };
        (x + 1.3 * dx, z + 1.3 * dz)
    } else {
        let sign = if child & 1 == 1 { 1. } else { -1. };
        (sign * (4.6 * rank + 1.6 * dx), dz * (4.6 + 1.4 * rank))
    };
    (drift * along + drift.perp() * across, 1. - 0.13 * rank)
}

// Seeded group positions, the understory, and grass_floor share this
// windrow. In decimetres its wavelengths are 144 along, 57.6 across.
fn cohort_band(u: i32, v: i32, clump: f32) -> f32 {
    let along = (3 * u + 4 * v).div_euclid(10);
    let across = (4 * u - 3 * v).div_euclid(4) + ((clump - 0.5) * 54.).round() as i32;
    range_fringes::patch(along, across, 72, [83, 137])
}

// Align colonies with the contour above a gentle grade. On a flat
// meadow the long axis of the fertile band is the default. Preserve
// seeded local deflection, so a flat pad never grows parallel rows.
fn cohort_axis(grade: Vec2, drift: Vec2) -> Vec2 {
    let line = if grade.length_squared() > 0.012 {
        grade.normalize().perp()
    } else {
        Vec2::new(0.6, 0.8)
    };
    let axis = if line.dot(drift) < 0. { -line } else { line };
    (axis + 0.66 * drift).normalize()
}

// A hooked runner with young tips. Bound the support radius by the old
// colony extent so the site checks are still local to the same patch.
fn cohort_offset(along: Vec2, angle: f32, distance: f32, bend: f32) -> Vec2 {
    let (across, forward) = angle.sin_cos();
    let arc = 0.32 * across + 0.36 * bend * distance * forward * forward;
    (along * forward + along.perp() * arc).clamp_length_max(1.)
}

// Average survival of a runner with this offset over all TILE² parent
// positions under the old same-tile rule. Keep its length distribution and
// expected cost, but scatter the thinning independently of page boundaries.
fn keep_runner(seed: u32, dx: i32, dz: i32) -> bool {
    let area = (TILE - dx.abs()).max(0) * (TILE - dz.abs()).max(0);
    roll(seed, 0xaab5_7e61) * ((TILE * TILE) as f32) < area as f32
}

/// One site per survey cell. Charge each successful shoot to the page
/// that owns its stem, contact stamp and destruction checks.
const BUNCH_LIMIT: usize = 304;
fn seed_bunches(fields: &GroundSurvey, mut plant: impl FnMut(i32, i32, f32, u32) -> bool) {
    const PITCH: i32 = modding::ground_survey::PITCH as i32;
    const N: i32 = TILE / PITCH;
    let [w, d] = fields.size.map(|s| s as i32);
    let columns = (w as usize).div_ceil(TILE as usize);
    let mut used = vec![0u16; columns * (d as usize).div_ceil(TILE as usize)];
    let page = |x: i32, z: i32| (z / TILE) as usize * columns + (x / TILE) as usize;
    // Interleave the same 20 x 20 permutation across pages. Finishing a
    // whole tile first would lock later neighbours out of a saturated bed.
    for k in 0..N * N {
        let idx = (k * 233) % (N * N);
        let border = idx % N == 0 || idx % N == N - 1 || idx / N == 0 || idx / N == N - 1;
        for tz in (0..d).step_by(TILE as usize) {
            for tx in (0..w).step_by(TILE as usize) {
                // Even the longest runner moves less than one survey pitch.
                if !border && usize::from(used[page(tx, tz)]) == BUNCH_LIMIT {
                    continue;
                }
                let u = tx + (idx % N) * PITCH + PITCH / 2;
                let v = tz + (idx / N) * PITCH + PITCH / 2;
                let Some([turf, rock, water, _]) = fields.cell(u, v, 2) else {
                    continue;
                };
                if turf < 38 || rock > 167 {
                    continue;
                }
                let seed = hash((u as u32 * 65536 + v as u32) ^ 0xea38_2def);
                let cover = f32::from(turf) / 255.;
                let wet = f32::from(water) / 255.;
                let site = grass::habitat(u, v);
                // Open soil separates windrows several metres across. These
                // cohorts belong to the land even at the strategic distance.
                let mass = (site.cover * 0.34 + site.clump * 0.78 + 0.21 * wet
                    + 0.14 * cover - 0.22).clamp(0., 1.);
                let chance = cover * (0.052 + 0.17 * cover + 0.22 * wet + 1.15 * mass);
                if roll(seed, 1) > chance {
                    continue;
                }
                // An oblique 14 x 6 m band crosses several original colonies.
                // Thin whole families before placing children so the same gaps
                // survive in the near mesh and in the distant root shadow.
                let band = cohort_band(u, v, site.clump);
                let shelter = 0.66 * band + 0.19 * site.clump + 0.10 * site.cover
                    + 0.05 * site.edge + 0.12 * (wet - 0.22);
                let t = ((shelter - 0.26) / 0.40).clamp(0., 1.);
                let fill = t * t * (3. - 2. * t);
                if roll(seed, 52) > 0.10 + 0.90 * fill {
                    continue;
                }
                let bed = site.bed();
                let litter = fields.channel(u, v, 4, 0);
                if roll(seed, 53) >= bed_chance(bed, site.clump, litter) {
                    continue;
                }
                let forked = roll(seed, 54) < 0.35 + 0.52 * (0.55 * bed + 0.45 * litter);
                let x = u - PITCH / 2 + (seed % PITCH as u32) as i32;
                let z = v - PITCH / 2 + ((seed >> 8) % PITCH as u32) as i32;
                let drift = Vec2::from_angle(roll(seed, 7) * std::f32::consts::TAU);
                let drift = if fields.layers() == render::ground_survey::LAYERS {
                    cohort_axis(plant_grade(fields, u, v), drift)
                } else {
                    drift
                };
                let count = 4 + (seed >> 22) % 3;
                let adult = 3.3 + 4.2 * roll(seed, 14) + 1.6 * wet + 2.5 * mass;
                for child in 0..count {
                    let s = hash(seed ^ child.wrapping_mul(0xda45_fe53));
                    let (offset, stature) = runner(drift, child, s, forked);
                    let px = x + offset.x.round() as i32;
                    let pz = z + offset.y.round() as i32;
                    if px < 0 || pz < 0 || px >= w || pz >= d {
                        continue;
                    }
                    let accepted = &mut used[page(px, pz)];
                    if usize::from(*accepted) == BUNCH_LIMIT || !keep_runner(s, px - x, pz - z) {
                        continue;
                    }
                    if fields.filtered(px, pz, 1, 0) < 0.49
                        || fields.filtered(px, pz, 5, 2) > 0.09
                        || fields.service_wear(px, pz) > 0.19
                    {
                        continue;
                    }
                    let size = adult * stature * (0.95 + 0.18 * roll(s, 17))
                        * (0.71 + 0.29 * fill);
                    if plant(px, pz, size, s) {
                        *accepted += 1;
                    }
                }
            }
        }
    }
}

// The toes of the earthworks collect stones and occasional low scrub.
// Exclude the three firing lines, the concrete pads and target buildings.
pub(super) fn disturbed_bank(x: i32, z: i32) -> bool {
    if !(3730..4270).contains(&z) || !(5250..5870).contains(&x) {
        return false;
    }
    [(5304, 4260), (5480, 4080), (5640, 4160), (5816, 4250)]
        .iter()
        .any(|&(axis, end)| (x - axis).abs() < 47 && z < end)
}

/// Drop the outside corners of a plant along the fitted earthen surface.
/// The support check stays on the physical column at its stem.
pub(super) fn plant_grade(fields: &GroundSurvey, x: i32, z: i32) -> Vec2 {
    let n = Vec2::new(fields.filtered(x, z, 0, 0), fields.filtered(x, z, 0, 1)) * 2.0 - Vec2::ONE;
    let rise = -n / (1. - n.length_squared()).max(0.35).sqrt();
    rise.clamp_length_max(0.90)
}

fn site(sim: &BlastRange, x: i32, z: i32, pg_authored: bool) -> Option<i32> {
    if pg_authored
        && ((5300..5830).contains(&x) && (3420..4300).contains(&z) && !disturbed_bank(x, z)
            || (5850..6360).contains(&x) && (3390..4020).contains(&z)
            || (5130..5262).contains(&x) && (3683..3826).contains(&z))
    {
        return None;
    }
    if grass::on_layout_road(sim.layout.as_ref(), x, z) {
        return None;
    }
    let y = ground(sim, x, z);
    if y <= 1
        || grass::on_rail_corridor_at_y(sim, x, y, z)
        || downhill(sim, x, z, 5).length_squared() > 0.72
    {
        return None;
    }
    Some(y)
}

// A stream or pond supports thickets beyond the last wet column. Spread
// this influence in both directions across a survey, losing it quickly on
// a rise or at a quarry wall. This is a fixed-cost approximate distance
// transform for planting only. It never writes the hydrology of the map.
fn spread_margin(values: &mut [f32], heights: &[u16], width: usize) {
    let n = values.len();
    let loss = |i: usize, j: usize, distance: f32| {
        0.034 * distance + 0.013 * f32::from(heights[i].abs_diff(heights[j]))
    };
    for reverse in [false, true] {
        let index = |i| if reverse { n - 1 - i } else { i };
        for cell in 0..n {
            let at = index(cell);
            let col = cell % width;
            let mut best = values[at];
            let mut visit = |neighbour, distance| {
                let j = index(neighbour);
                best = best.max(values[j] - loss(at, j, distance));
            };
            if col > 0 {
                visit(cell - 1, 1.);
            }
            if cell >= width {
                visit(cell - width, 1.);
                if col > 0 {
                    visit(cell - width - 1, std::f32::consts::SQRT_2);
                }
                if col + 1 < width {
                    visit(cell - width + 1, std::f32::consts::SQRT_2);
                }
            }
            values[at] = best;
        }
    }
}

fn margin(fields: &GroundSurvey) -> Vec<f32> {
    let [nx, nz] = fields.grid().map(|n| n as usize);
    let len = nx * nz;
    let layer = |i: usize| fields.pixels()[4 * i * len..4 * (i + 1) * len].chunks_exact(4);
    let heights: Vec<_> = layer(0).map(|p| u16::from_le_bytes([p[2], p[3]])).collect();
    let mut reach: Vec<_> = layer(3)
        .zip(layer(4))
        .map(|(water, soil)| f32::from(water[2].max(water[3]).max(soil[2])) / 255.)
        .collect();
    spread_margin(&mut reach, &heights, nx);
    reach
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Thicket {
    x: i32,
    z: i32,
    seed: u32,
    patch: f32,
    moisture: f32,
    bank: bool,
}

// The floodplain reach already starts at the maximum of these three
// channels. At the water's edge they describe the same supply of water.
fn bank_growth(floodplain: bool, reach: f32, shore: f32, wash: f32, fringe: f32) -> f32 {
    if floodplain {
        (0.78 * reach)
            .max(shore)
            .max(0.82 * wash)
            .max(0.92 * fringe)
    } else {
        let fresh = (0.87 * shore + 0.66 * wash + fringe).min(1.);
        1.16 * reach + 0.95 * fresh + 0.42 * wash
    }
}

// A stable lottery per 1.6 m cell replaces overlapping rectangular plots.
// Children of a colony can cross any number of render-tile boundaries.
// Editing one gully must not perturb the random sequence in another.
// Fine deposits retain damp soil at the toe of a slope. A fresh
// break with no cover leaves little room for shrubs. Inputs are
// independent, overlapping fractions, including a zero legacy value.
fn rooting_bias([scarp, fresh, blocks, silt]: [f32; 4], moisture: f32, shelter: f32) -> f32 {
    let pioneer = silt * (0.18 + 0.41 * moisture + 0.19 * shelter);
    let bare = (fresh * 0.54 + scarp * 0.19 + blocks * 0.36).min(1.);
    pioneer * (1. - bare) - 0.61 * bare
}

fn thickets(fields: &GroundSurvey, pg_authored: bool, mut plant: impl FnMut(Thicket)) {
    const PITCH: i32 = modding::ground_survey::PITCH as i32;
    let [nx, _] = fields.grid().map(|n| n as usize);
    let [w, d] = fields.size.map(|n| n as i32);
    let floodplain = fields.layers() >= render::ground_survey::FLOODPLAIN_LAYERS;
    for (i, reach) in margin(fields).into_iter().enumerate() {
        let u = (i % nx) as i32 * PITCH;
        let v = (i / nx) as i32 * PITCH;
        let colony = hash(((u as u32) << 16 | v as u32) ^ 0x564f_9cad);
        let turf = fields.channel(u, v, 2, 0);
        let litter = fields.channel(u, v, 4, 0);
        let drainage = fields.channel(u, v, 1, 2);
        let wind = fields.channel(u, v, 4, 3);
        let wash = fields.channel(u, v, 3, 3);
        let fringe = fields.channel(u, v, 4, 2);
        let shore = fields.channel(u, v, 3, 2);
        let sheltered = ((wind - 0.45) * 2.).clamp(0., 1.);
        let soil = 0.032
            + 0.018 * turf
            + 0.118 * litter * litter
            + 0.053 * wind * drainage
            + 0.105 * turf * sheltered;
        let rich = bank_growth(floodplain, reach, shore, wash, fringe);
        let berm = if pg_authored && disturbed_bank(u + PITCH / 2, v + PITCH / 2) {
            1.12
        } else {
            0.
        };
        // Stochastic rounding, so fractional changes do not leave bands.
        // Erode the thicket margin over the same metres as the buried
        // root mask. Only the upper, stony benches get extra colonies.
        let shelf = if pg_authored && fields.layers() >= render::ground_survey::RETURN_LAYERS {
            let code = fields.cell(u, v, 0).unwrap_or_default();
            let altitude = f32::from(u16::from_le_bytes([code[2], code[3]]));
            let rim = ((altitude - 400.) / 144.).clamp(0., 1.);
            rim * grass::shelf_vegetation(fields, u + 8, v + 8)
        } else { 0. };
        let trials = (soil + rich + berm + 0.095 * shelf + roll(colony, 6)) as u32;
        for trial in 0..trials {
            let seed = hash(colony ^ trial.wrapping_mul(0x24da_197f));
            let x = u + (roll(seed, 1) * PITCH as f32) as i32;
            let z = v + (roll(seed, 2) * PITCH as f32) as i32;
            if x >= w
                || z >= d
                || fields.filtered(x, z, 1, 0) < 0.42
                || fields.filtered(x, z, 5, 2) > 0.09
            {
                continue;
            }
            let moisture = fields.filtered(x, z, 2, 2);
            let rock = fields.filtered(x, z, 2, 1);
            let habitat = grass::habitat(x, z);
            let lowland = (0.25 + moisture - 0.62 * rock).clamp(0., 1.);
            let scree = fields.filtered(x, z, 4, 1);
            let rooting = if fields.layers() >= render::ground_survey::SCREE_LAYERS {
                let deposit = fields.cell(x, z, render::ground_survey::SCREE_LAYERS - 1).unwrap();
                rooting_bias(deposit.map(|v| f32::from(v) / 255.), moisture, sheltered)
            } else {
                0.
            };
            let patch =
                (0.58 * habitat.cover + 0.32 * habitat.clump + 0.54 * lowland + 0.31 * wind
                    - 0.27
                    - 0.39 * scree + rooting)
                    .clamp(0., 1.);
            let chance = 0.028 + 0.61 * patch * patch + 0.13 * shore + 0.06 * habitat.edge + 0.26 * shelf;
            // Redistribute the existing trials. Dry gaps stay open while
            // low plants and bushes can share the same moist strips.
            let chance = if !pg_authored && fields.layers() == render::ground_survey::LAYERS {
                let band = cohort_band(x, z, habitat.clump);
                let fill = ((band - 0.22) * 1.85 + 0.44 * (moisture - 0.25)).clamp(0., 1.);
                chance * (0.30 + 1.22 * fill)
            } else {
                chance
            };
            if roll(seed, 3) <= chance {
                plant(Thicket {
                    x,
                    z,
                    seed,
                    patch,
                    moisture,
                    bank: pg_authored && disturbed_bank(x, z),
                });
            }
        }
    }
}

const RENDER_CHUNK_TILES: i32 = 4;

#[inline]
fn render_chunk([tx, tz]: [i32; 2]) -> [i32; 2] {
    [
        tx.div_euclid(RENDER_CHUNK_TILES),
        tz.div_euclid(RENDER_CHUNK_TILES),
    ]
}

#[derive(Default)]
struct Tile {
    plants: Vec<Bush>,
    bunches: Vec<Bush>,
}

type EditStamp = (
    usize,
    Option<(u32, u32, u32, u16)>,
    Option<(u32, u32, u32, u16)>,
    Option<(u32, u32, u32, u16)>,
);

fn edit_stamp(edits: &[voxel::Edit]) -> EditStamp {
    let key = |e: &voxel::Edit| (e.x, e.y, e.z, e.mat);
    (
        edits.len(),
        edits.first().map(key),
        edits.get(edits.len() / 2).map(key),
        edits.last().map(key),
    )
}

#[derive(Default)]
pub(super) struct Understory {
    fringe: range_fringes::Patches,
    generation: Option<(u64, bool)>,
    last_tick: u32,
    last_removed: usize,
    last_edits: EditStamp,
    last_world_mutation_epoch: u64,
    last_terrain_revision: u64,
    last_window: TerrainWindow,
    tiles: BTreeMap<[i32; 2], Tile>,
    render_chunks: BTreeMap<[i32; 2], Entity>,
    material: Option<Handle<grass::FoliageMaterial>>,
}

impl Understory {
    fn seed(&mut self, sim: &BlastRange, fields: &GroundSurvey, pg_authored: bool) {
        seed_bunches(fields, |x, z, radius, seed| {
            let y = ground(sim, x, z);
            if y <= 1 || grass::on_rail_corridor_at_y(sim, x, y, z) {
                return false;
            }
            let top = sim_core::blast::material(&sim.world, [x, y - 1, z]);
            let reclaimed = (top == 8 || (top == 6 && grass::shelf_vegetation(fields, x, z) > 0.18))
                && fields.layers() >= 13
                && fields.filtered(x, z, 2, 0) > 0.18
                && !grass::on_layout_road(sim.layout.as_ref(), x, z);
            if !matches!(top, 1 | 7 | 10) && !reclaimed {
                return false;
            }
            let bunch = Bush {
                base: [x, y, z],
                radius,
                seed,
                moisture: fields.channel(x, z, 2, 2),
            };
            if !bunch.present(sim) || downhill(sim, x, z, 5).length_squared() > 0.62 {
                return false;
            }
            self.tiles
                .entry([x / TILE, z / TILE])
                .or_default()
                .bunches
                .push(bunch);
            true
        });
        // A few sheltered plants under each surviving hand-planted 4-block tree.
        // Strictly filters `mat == 5` to verified 4-block tree stems (#113 Trap 3.4)
        // so wooden houses, barn roofs, and bridges NEVER receive understory bushes.
        if let Some(layout) = sim.layout.as_ref() {
            for stem_idx in range_woods::planted_tree_indices(layout) {
                let stem = &layout.blocks[stem_idx];
                let x = (stem.min[0] + stem.max[0]) / 2;
                let z = (stem.min[2] + stem.max[2]) / 2;
                let seed = hash(x as u32 * 65536 + z as u32);
                for i in 0..(5 + seed % 9) {
                    let s = hash(seed ^ i);
                    let angle = roll(s, 1) * std::f32::consts::TAU;
                    let radius = 4.1 + roll(s, 2).powi(2) * 13.0;
                    let px = x + (angle.cos() * radius) as i32;
                    let pz = z + (angle.sin() * radius) as i32;
                    let Some(y) = site(sim, px, pz, pg_authored) else {
                        continue;
                    };
                    let bush = Bush {
                        base: [px, y, pz],
                        radius: 2.8 + roll(s, 3).powi(2) * 4.8,
                        moisture: 0.4 + fields.channel(px, pz, 2, 2) * 0.46,
                        seed: s,
                    };
                    if bush.present(sim) {
                        self.tiles
                            .entry([px / TILE, pz / TILE])
                            .or_default()
                            .plants
                            .push(bush);
                    }
                }
            }
        }
        thickets(
            fields,
            pg_authored,
            |Thicket {
                 x,
                 z,
                 seed,
                 patch,
                 moisture,
                 bank,
             }| {
                let r = |i| roll(seed, i);
                let extent = 6. + 27. * r(8);
                let max = if bank {
                    2.6 + 3.1 * r(6)
                } else {
                    3.6 + 8.6 * r(6).powi(2) + 1.4 * moisture + 2.8 * patch
                };
                let cohorts = !pg_authored && fields.layers() == render::ground_survey::LAYERS;
                let drift = || Vec2::from_angle(r(11) * std::f32::consts::TAU);
                let grade = downhill(sim, x, z, 15);
                let along = if cohorts {
                    cohort_axis(grade, drift())
                } else {
                    grade.try_normalize().map(Vec2::perp).unwrap_or_else(drift)
                };
                let bend = 2. * r(88) - 1.;
                let count = 4 + seed % 5 + (6. * patch) as u32;
                for i in 0..count {
                    let angle = r(12 + i) * std::f32::consts::TAU;
                    let radius = r(29 + i).powf(0.78) * extent;
                    let radial = if cohorts {
                        cohort_offset(along, angle, radius / extent, bend)
                    } else {
                        along * angle.cos() + along.perp() * angle.sin() * 0.54
                    };
                    let px = x + (radial.x * radius) as i32;
                    let pz = z + (radial.y * radius) as i32;
                    if cohorts
                        && (px as u32 >= fields.size[0]
                            || pz as u32 >= fields.size[1]
                            || fields.filtered(px, pz, 1, 0) < 0.49
                            || fields.filtered(px, pz, 5, 2) > 0.09)
                    {
                        continue;
                    }
                    if (bank && !disturbed_bank(px, pz)) || fields.service_wear(px, pz) > 0.16 {
                        continue;
                    }
                    let Some(y) = site(sim, px, pz, pg_authored) else {
                        continue;
                    };
                    let distance = radius / extent;
                    let scale = (0.44 + 0.76 * r(50 + i)) * (1.0 - 0.61 * distance);
                    let bush = Bush {
                        base: [px, y, pz],
                        radius: (max * scale).max(2.4),
                        moisture: fields.channel(px, pz, 2, 2),
                        seed: hash(seed ^ i),
                    };
                    if bush.present(sim) {
                        self.tiles
                            .entry([px / TILE, pz / TILE])
                            .or_default()
                            .plants
                            .push(bush);
                    }
                }
            },
        );
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn publish(
    mut commands: Commands,
    scene: Res<Scene>,
    mut gas: ResMut<GasInput>,
    camera: Query<&Projection, With<GasCamera>>,
    mut state: Local<Understory>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<grass::FoliageMaterial>>,
    mut foliage: Option<ResMut<grass::FoliageShared>>,
    mut buffers: Option<ResMut<Assets<ShaderBuffer>>>,
    mut images: ResMut<Assets<Image>>,
) {
    let state = &mut *state;
    let fields = gas
        .ground_survey
        .as_ref()
        .filter(|_| gas.params.world_quality.x > 0.5)
        .cloned();
    let fields = fields.as_deref();
    let active = fields.is_some();
    let pg_authored = gas.params.reference_layout();
    let generation = active.then_some((scene.generation, pg_authored));
    let reset = generation != state.generation || scene.sim.tick < state.last_tick;
    if reset {
        for &e in state.render_chunks.values() {
            commands.entity(e).despawn();
        }
        state.render_chunks.clear();
        state.tiles.clear();
        state.generation = generation;
        gas.plant_cover = fields.map(|s| Arc::new(PlantCover::new(s.size)));
        if let Some(fields) = fields {
            state.seed(&scene.sim, fields, pg_authored);
        }
    }
    let damage = scene.sim.removed != state.last_removed;
    let edits = scene.sim.world.edits();
    let stamp = edit_stamp(edits);
    let world_epoch = scene.sim.world.mutation_epoch();
    let missed = scene.sim.tick > state.last_tick.saturating_add(1);
    let current = scene.sim.tick == state.last_tick;
    let edits_flushed = !reset && current && stamp != state.last_edits && !edits.is_empty();
    let revision_flushed = !reset
        && world_epoch != state.last_world_mutation_epoch
        && gas.terrain_revision != state.last_terrain_revision
        && gas.window == state.last_window;
    let paused_edit = edits_flushed || revision_flushed || (!reset && world_epoch != state.last_world_mutation_epoch);
    state.last_tick = scene.sim.tick;
    state.last_removed = scene.sim.removed;
    state.last_edits = stamp;
    state.last_world_mutation_epoch = world_epoch;
    state.last_terrain_revision = gas.terrain_revision;
    state.last_window = gas.window;
    let Some(fields) = fields else {
        state.fringe.clear(&mut commands);
        return;
    };
    let mat = state.material.get_or_insert_with(|| {
        let pixels: &[u8; 5_592_404] =
            include_bytes!("../../../../../data/asset-studio/world/range-scrub.rgba");
        let image = render::tex::tile_image(
            render::look::Tile {
                size: 1024,
                mips: 11,
                rgba: grass::atlas_mips(pixels, 0.41),
            },
            true,
        );
        let base = StandardMaterial {
            base_color_texture: Some(images.add(image)),
            reflectance: 0.06,
            perceptual_roughness: 0.93,
            alpha_mode: AlphaMode::Mask(0.41),
            cull_mode: None,
            ..default()
        };
        grass::make_foliage_material(
            grass::FoliageLayer::Scrub,
            base,
            scene.sim.layout.as_ref(),
            &gas,
            foliage.as_deref_mut(),
            &mut materials,
            buffers.as_deref_mut(),
        )
    });
    state.fringe.sync(range_fringes::Layer::Brush,&gas,&camera,&mut commands,&mut meshes,mat,
        |geo,site| {
            let bush=Bush{base:site.base,seed:site.seed,radius:site.size,moisture:site.moisture};
            if roll(site.seed,19)<0.14 && site.size>4.9 {
                bush.emit_on(geo, site.grade, false);
            } else {
                emit_bunch_at(geo, &bush, site.grade, false);
            }
            // Small satellite tufts follow the cove instead of a uniform dot field.
            for k in 0..1+(site.seed>>24)%3 {
                let key=hash(site.seed^k.wrapping_add(407));
                let arc=Vec2::from_angle(roll(key,27)*std::f32::consts::TAU);
                let mut offset=arc*(3.75+roll(key,3)*10.);
                offset-=site.grade*site.grade.dot(offset);
                let x=site.base[0]+offset.x.round() as i32;
                let z=site.base[2]+offset.y.round() as i32;
                let Some((height,grade))=fields.exterior_surface(x as f32+0.5,z as f32+0.5) else {continue;};
                let slope=Vec2::from_array(grade);
                if slope.length_squared()>0.51 {continue;}
                let child=Bush{
                    base:[x,height.round() as i32,z],
                    radius:site.size*(0.62+0.31*roll(key,19)),
                    seed:key, moisture:site.moisture,
                };
                emit_bunch_at(geo, &child, slope, false);
            }
        });
    if !reset && !damage && !paused_edit && (current || edits.is_empty()) {
        return;
    }
    let mut dirty = HashSet::new();
    if !current || edits_flushed {
        dirty.extend(
            edits
                .iter()
                .map(|pos| [pos.x as i32 / TILE, pos.z as i32 / TILE]),
        );
    }
    if revision_flushed
        && dirty.is_empty()
        && gas.distant_edits.is_empty()
        && gas.window.dims[0] > 0
    {
        let dirty_words: usize = gas.terrain_dirty.iter().map(|r| r.len()).sum();
        if !gas.terrain_dirty.is_empty() && dirty_words <= 8192 {
            let w = gas.window;
            for span in &gas.terrain_dirty {
                for word_idx in span.clone() {
                    let p0 = w.position(word_idx * 8);
                    dirty.insert([p0[0] / TILE, p0[2] / TILE]);
                    dirty.insert([(p0[0] + 7) / TILE, p0[2] / TILE]);
                }
            }
        }
    }
    let scan_all = (damage || paused_edit) && (missed || dirty.is_empty());
    let mut changed = Vec::new();
    let mut dirty_chunks = std::collections::BTreeSet::new();
    for (&coord, t) in &mut state.tiles {
        if !reset {
            if !dirty.contains(&coord) && !scan_all {
                continue;
            }
            let n = t.plants.len() + t.bunches.len();
            t.plants.retain(|b| b.present(&scene.sim));
            t.bunches.retain(|b| b.present(&scene.sim));
            if n == t.plants.len() + t.bunches.len() {
                continue;
            }
        }
        changed.push(coord);
        dirty_chunks.insert(render_chunk(coord));
    }
    let floodplain = fields.layers() >= render::ground_survey::FLOODPLAIN_LAYERS;
    for chunk_coord in dirty_chunks {
        let mut geo = grass::TileGeometry::default();
        let base_tx = chunk_coord[0] * RENDER_CHUNK_TILES;
        let base_tz = chunk_coord[1] * RENDER_CHUNK_TILES;
        for dz in 0..RENDER_CHUNK_TILES {
            for dx in 0..RENDER_CHUNK_TILES {
                if let Some(t) = state.tiles.get(&[base_tx + dx, base_tz + dz]) {
                    for b in &t.plants {
                        b.emit(&mut geo, fields, floodplain);
                    }
                    for b in &t.bunches {
                        emit_bunch(&mut geo, b, fields, floodplain);
                    }
                }
            }
        }
        if let Some(e) = state.render_chunks.remove(&chunk_coord) {
            commands.entity(e).despawn();
        }
        if !geo.indices.is_empty() {
            let id = commands
                .spawn((
                    Mesh3d(meshes.add(geo.into_mesh())),
                    MeshMaterial3d(mat.clone()),
                    Transform::IDENTITY,
                    bevy::light::NotShadowCaster,
                ))
                .id();
            state.render_chunks.insert(chunk_coord, id);
        }
    }
    if !changed.is_empty() {
        if let Some(cover) = &mut gas.plant_cover {
            Arc::make_mut(cover).repaint(&changed, |coord, bed| {
                if let Some(t) = state.tiles.get(&coord) {
                    let mut stamp = |b: &Bush, woody: bool| {
                        if !pg_authored && !floodplain && fields.layers() != render::ground_survey::LAYERS {
                            bed.root(b.base, b.radius, woody);
                            return;
                        }
                        bed.slope_root(b.base, b.radius, woody, || {
                            let angle = if woody { b.branch_heading(0) } else { b.bunch_heading() };
                            let (sin, cos) = angle.sin_cos();
                            render::gas::plant_cover::Fan {
                                across: Vec2::new(sin, cos),
                                grade: plant_grade(fields, b.base[0], b.base[2]),
                            }
                        });
                    };
                    for b in &t.plants {
                        stamp(b, true);
                    }
                    for b in &t.bunches {
                        stamp(b, false);
                    }
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cohort_follows_grade_and_keeps_the_original_radius() {
        for i in 0..48 {
            let a = (i as f32) * std::f32::consts::TAU / 48.;
            let drift = Vec2::from_angle(a);
            let line = cohort_axis(Vec2::X, drift);
            assert!(line.y.abs() > 0.82);
            let flat = cohort_axis(Vec2::ZERO, drift);
            assert!(flat.dot(Vec2::new(0.6, 0.8)).abs() > 0.82);
            for bend in [-1., 0., 1.] {
                let p = cohort_offset(line, a, 1., bend);
                assert!(p.is_finite() && p.length_squared() < 1.00001);
            }
        }
        let left = cohort_offset(Vec2::Y, 0., 1., 1.);
        let right = cohort_offset(Vec2::Y, 0., 1., -1.);
        assert!(left.x < -0.3 && right.x > 0.3);
    }

    #[test]
    fn one_water_source_cannot_spawn_three_colonies() {
        assert_eq!(bank_growth(true, 1., 1., 1., 1.), 1.);
        assert_eq!(bank_growth(true, 1., 1., 0., 0.), 1.);
        assert_eq!(bank_growth(true, 0., 0., 0., 0.), 0.);
        assert_eq!(bank_growth(true, 0.5, 0., 0., 0.), 0.39);
        assert!(bank_growth(false, 1., 1., 1., 1.) > 2.5);
    }

    #[test]
    fn upland_sprays_have_curved_centres_and_tapered_roots_on_grades() {
        let grade = Vec2::new(-0.42, 0.31);
        for (variant, r, expected) in [(7, 3.7, 2), (6, 3.9, 3), (0, 8.4, 4)] {
            for seed in 0..32 {
                let shrub = Bush {
                    base: [30, 60, 21],
                    radius: r,
                    seed,
                    moisture: 0.19,
                };
                let mut g = grass::TileGeometry::default();
                shrub.sprays(&mut g, grade, variant, Vec3::ONE, false);
                assert_eq!(g.positions.len(), 6 * expected);
                assert_eq!(g.triangle_count(), 4 * expected);
                assert_eq!(g.normals.len(), g.positions.len());
                let root = Vec3::new(30.5, 60.0 - 1.02, 21.5);
                let at = |i: usize| Vec3::from_array(g.positions[i]) - root;
                let center = |i| (at(i) + at(i + 1)) * 0.5;
                for j in (0..g.positions.len()).step_by(6) {
                    assert!(center(j).length() < 1e-4);
                    let neck = center(j + 2).xz();
                    let tip = center(j + 4).xz();
                    assert!(tip.length() > r * 0.08);
                    assert!(neck.distance(tip * 0.26) < 1e-4);
                    assert!(at(j).distance(at(j + 1)) < at(j + 4).distance(at(j + 5)));
                    for k in [j, j + 1] {
                        assert!((at(k).y - grade.dot(at(k).xz())).abs() < 1e-4);
                        assert_eq!(g.uvs_b[k][0], 0.);
                        assert!(g.uvs_b[k + 4][0] > 0.);
                        assert!(g.uvs[k][1] > g.uvs[k + 2][1] && g.uvs[k + 2][1] > g.uvs[k + 4][1]);
                    }
                }
                for tri in g.indices.chunks_exact(3) {
                    let a = at(tri[0] as usize);
                    let b = at(tri[1] as usize);
                    let c = at(tri[2] as usize);
                    assert!((b - a).cross(c - a).length_squared() > 1e-6);
                }
            }
        }
    }

    #[test]
    fn wet_stems_share_a_bend_and_stay_rooted_on_a_sloping_bank() {
        let mut observed = [false; 3];
        let mut species = [false; 2];
        let grade = Vec2::new(0.41, -0.24);
        for seed in 0..96 {
            let b = Bush {
                base: [39, 72, 81],
                radius: 5.3,
                moisture: 0.89,
                seed,
            };
            if roll(seed, 36) >= 0.78 {
                continue;
            }
            let mut plain = grass::TileGeometry::default();
            let mut bank = grass::TileGeometry::default();
            b.emit_on(&mut plain, grade, false);
            b.emit_on(&mut bank, grade, true);
            assert_eq!(plain.positions.len(), 12);
            let rays = bank.positions.len() / 6;
            assert!((3..=5).contains(&rays));
            observed[rays - 3] = true;
            species[usize::from(bank.uvs[0][1] > 0.5)] = true;
            assert_eq!(bank.positions.len(), 6 * rays);
            assert_eq!(bank.indices.len(), 12 * rays);
            assert_eq!(bank.uvs[0], plain.uvs[0]);
            for i in 0..rays {
                let j = 6 * i;
                let id = &bank.indices[12 * i..12 * i + 12];
                assert!(
                    id.iter()
                        .all(|&q| (q as usize) >= j && (q as usize) < j + 6)
                );
                for k in j..j + 6 {
                    let p = Vec3::from(bank.positions[k]);
                    let n = Vec3::from(bank.normals[k]);
                    assert!(p.is_finite() && n.is_normalized());
                    if k < j + 2 {
                        let ground = 72. + grade.dot(p.xz() - Vec2::new(39.5, 81.5));
                        assert!((p.y - ground + 1.02).abs() < 1.0e-4);
                        assert_eq!(bank.uvs_b[k][0], 0.);
                    }
                }
                let mid = |k: usize| {
                    (Vec3::from(bank.positions[k]) + Vec3::from(bank.positions[k + 1])) * 0.5
                };
                let knee = mid(j + 2).xz() - mid(j).xz();
                let top = mid(j + 4).xz() - mid(j).xz();
                assert!((knee - 0.26 * top).length() < 1.0e-4);
                assert!(bank.uvs_b[j + 4][0] > bank.uvs_b[j + 2][0]);
            }
        }
        assert!(observed.into_iter().all(|yes| yes));
        assert_eq!(species, [true; 2]);
    }

    #[test]
    fn wet_margin_stops_at_ridges_and_grid_edges() {
        let w = 89;
        let mut flat = vec![0.; w * 5];
        let mut ground = vec![22; flat.len()];
        // A bank in the left half, a second wet seed in the top-right.
        flat[2 * w + 23] = 1.;
        flat[w - 1] = 1.;
        let mut barrier = flat.clone();
        spread_margin(&mut flat, &ground, w);
        assert!(flat[w] < 0.23, "opposite row must not leak");
        assert_eq!(flat[2 * w + 54], 0.);
        for dx in 0..21 {
            assert_eq!(flat[2 * w + 23 - dx], flat[2 * w + 23 + dx]);
        }
        for row in ground.chunks_exact_mut(w) {
            row[28] = 125;
        }
        spread_margin(&mut barrier, &ground, w);
        assert!(flat[2 * w + 29] > 0.73);
        assert_eq!(barrier[2 * w + 29], 0.);
        assert_eq!(flat[2 * w + 19], barrier[2 * w + 19]);
        assert!(barrier.iter().all(|v| (0.0..=1.0).contains(v)));
    }

    #[test]
    fn rooting_favours_sheltered_silt_and_retreats_from_bare_ledges() {
        assert_eq!(rooting_bias([0.; 4], 0.8, 1.), 0.);
        let tail = [0., 0., 0., 1.];
        assert!(rooting_bias(tail, 0.85, 1.) > rooting_bias(tail, 0.1, 0.));
        assert!(rooting_bias(tail, 0.1, 0.) > 0.);
        assert!(rooting_bias([0., 0., 1., 0.], 0.8, 1.) < 0.);
        assert!(rooting_bias([1.; 4], 1., 1.) < 0.);
    }

    #[test]
    fn thickets_have_local_seeds_and_do_not_occupy_the_apron() {
        let map = world_quality::built_in();
        let generate = || {
            let mut list = Vec::new();
            thickets(&map, true, |place| list.push(place));
            list
        };
        let groups = generate();
        assert_eq!(groups, generate());
        let mut shore = 0;
        let mut tiles = BTreeMap::new();
        for p in &groups {
            assert!(map.filtered(p.x, p.z, 1, 0) >= 0.42);
            assert!(map.filtered(p.x, p.z, 5, 2) <= 0.09);
            assert!(p.patch.is_finite() && p.moisture.is_finite());
            if map.filtered(p.x, p.z, 3, 2) > 0.25 {
                shore += 1;
            }
            *tiles.entry([p.x / TILE, p.z / TILE]).or_insert(0) += 1;
        }
        let max = *tiles.values().max().unwrap();
        println!(
            "{} colonies, {} close to water, {} tiles, peak {} candidate colonies per tile",
            groups.len(),
            shore,
            tiles.len(),
            max
        );
        assert!((2000..12000).contains(&groups.len()));
        assert!(shore > 200);
        assert!(max < 640);
    }

    #[test]
    fn broad_scrub_keeps_a_central_spray_at_the_contact_stamp() {
        let mut tested = 0;
        for seed in 0..512 {
            let b = Bush {
                base: [6512, 523, 8056],
                radius: 8.4,
                moisture: 0.08,
                seed,
            };
            let root = Vec3::new(6512.5, 523. - 0.84, 8056.5);
            let mut reference = grass::TileGeometry::default();
            emit_bunch_at(&mut reference, &b, Vec2::ZERO, false);
            if reference.triangle_count() != 12 {
                continue;
            }
            tested += 1;
            for grade in [Vec2::ZERO, Vec2::new(0.55, -0.39), Vec2::new(-0.31, 0.62)] {
                let mut g = grass::TileGeometry::default();
                emit_bunch_at(&mut g, &b, grade, true);
                assert_eq!(g.indices, reference.indices);
                assert_eq!(g.uvs, reference.uvs);
                let at = |i: usize| Vec3::from_array(g.positions[i]) - root;
                let half = |i| (at(i) + at(i + 1)) * 0.5;
                let (s, c) = b.bunch_heading().sin_cos();
                let tangent = (at(1) - at(0)).xz().normalize();
                assert!(tangent.dot(Vec2::new(s, c)) > 0.999);
                let core = half(4).xz().length();
                assert!(core > 0.1);
                for i in [0, 6, 12] {
                    assert!(half(i).length() < 0.002, "all sprays share the root");
                    let middle = half(i + 2).xz();
                    let tip = half(i + 4).xz();
                    assert!((middle - 0.24 * tip).length() < 0.002, "stem must bend outwards");
                    for j in i..i + 6 {
                        let p = at(j);
                        let height = p.y - grade.dot(p.xz());
                        if j < i + 2 {
                            assert!(height.abs() < 0.002);
                        } else {
                            assert!(height > 0.85);
                        }
                        assert!((g.uvs_b[j][0] - (height - 0.84).max(0.)).abs() < 0.002);
                    }
                    if i != 0 {
                        assert!(tip.length() > core * 1.59);
                    }
                }
            }
        }
        assert!(tested >= 16);
    }

    #[test]
    fn outer_reeds_clear_the_slope_at_smallest_thicket_radius() {
        for seed in 0..128 {
            let plant = Bush {
                base: [80, 32, 80],
                radius: 2.4,
                moisture: 0.86,
                seed,
            };
            let grade = Vec2::new(-0.72, 0.54);
            let mut g = grass::TileGeometry::default();
            plant.sprays(&mut g, grade, 2, Vec3::ONE, true);
            for blade in g.positions.chunks_exact(6).skip(1) {
                for &p in &blade[4..] {
                    let tip = Vec3::from_array(p) - Vec3::new(80.5, 32., 80.5);
                    assert!(tip.y > grade.dot(tip.xz()));
                }
            }
        }
    }

    #[test]
    fn runners_keep_distinct_roots_and_smaller_outer_plants() {
        check_runner(false);
        check_runner(true);
    }

    fn check_runner(forked: bool) {
        let mut linked = 0;
        for seed in 0..512 {
            let drift = Vec2::from_angle(roll(seed, 7) * std::f32::consts::TAU);
            let mut roots = [Vec2::ZERO; 6];
            let mut stature = [0.; 6];
            for child in 0..6u32 {
                let s = hash(seed ^ child.wrapping_mul(0xda45_fe53));
                let (offset, scale) = runner(drift, child, s, forked);
                let i = child as usize;
                roots[i] = offset.round();
                stature[i] = scale * (0.95 + 0.18 * roll(s, 17));
                if i == 0 {
                    assert_eq!(roots[i], Vec2::ZERO);
                    continue;
                }
                assert!(roots[i].length_squared() < 16. * 16.);
                let mut closest = f32::MAX;
                for prev in &roots[..i] {
                    closest = closest.min(roots[i].distance_squared(*prev));
                }
                assert!(closest > 1.);
                linked += usize::from(closest <= 7. * 7.);
                if forked {
                    assert!(roots[i].length_squared() < 10. * 10.);
                }
                if i >= 3 {
                    assert!(stature[i] < stature[0]);
                }
            }
            if forked {
                // The two arms must span a bed even after quantisation.
                assert!(roots[1].perp_dot(roots[2]).abs() > 4.);
            }
        }
        assert!(linked > 512 * 4);
    }

    #[test]
    fn perennial_beds_favour_litter_and_leave_open_gaps() {
        assert_eq!(bed_chance(0., 0., 0.), 0.);
        assert_eq!(bed_chance(1., 1., 1.), 1.);
        let exposed = bed_chance(0.5, 0.5, 0.);
        let woodland = bed_chance(0.5, 0.5, 0.8);
        assert!(exposed < woodland && woodland < bed_chance(0.5, 0.9, 0.));
        // A coarse patch never determines the entire fine pattern.
        assert!(bed_chance(0.1, 0.5, 0.4) < bed_chance(0.9, 0.5, 0.4));
    }

    #[test]
    fn perennial_runner_thinning_preserves_parents_and_has_no_compass_bias() {
        let mut retained = 0;
        for seed in 0..8192 {
            assert!(keep_runner(seed, 0, 0));
            let keep = keep_runner(seed, 12, -5);
            assert_eq!(keep, keep_runner(seed, -5, -12));
            retained += i32::from(keep);
            for forked in [false, true] {
                let (offset, _) = runner(Vec2::X, 5, seed, forked);
                assert!(offset.length() < modding::ground_survey::PITCH as f32);
            }
        }
        // 308 * 315 / 320², averaged over parent positions.
        assert!((7640..7880).contains(&retained), "{retained}");
    }

    #[test]
    fn perennial_runners_cross_internal_pages_but_not_world_edges() {
        let mut map = modding::map_studio::plain(672, 80).unwrap();
        map.authored_surface = true;
        let fields = render::auto_survey::synthesize(&map).unwrap();
        let mut owners = BTreeMap::new();
        for z in (8..672).step_by(16) {
            for x in (8..672).step_by(16) {
                let seed = hash((x as u32 * 65536 + z as u32) ^ 0xea38_2def);
                for child in 0..(4 + (seed >> 22) % 3) {
                    let key = hash(seed ^ child.wrapping_mul(0xda45_fe53));
                    owners.insert(key, [x / TILE, z / TILE]);
                }
            }
        }
        let mut counts = BTreeMap::new();
        let mut crossed = [false; 2];
        seed_bunches(&fields, |x, z, _, seed| {
            assert!((0..672).contains(&x) && (0..672).contains(&z));
            let dst = [x / TILE, z / TILE];
            let src = owners[&seed];
            for i in 0..2 {
                crossed[i] |= src[i] != dst[i];
            }
            let n = counts.entry(dst).or_insert(0usize);
            *n += 1;
            assert!(*n <= BUNCH_LIMIT);
            true
        });
        assert_eq!(crossed, [true, true]);
    }

    #[test]
    fn perennial_bunches_are_stable_bounded_and_clear_the_road() {
        let map = world_quality::built_in();
        let generate = || {
            let mut list = Vec::new();
            let mut tiles = BTreeMap::new();
            seed_bunches(&map, |x, z, _, seed| {
                assert!(map.filtered(x, z, 1, 0) >= 0.49);
                assert!(map.filtered(x, z, 5, 2) <= 0.09);
                assert!(map.service_wear(x, z) <= 0.19);
                let n = tiles.entry([x / TILE, z / TILE]).or_insert(0);
                *n += 1;
                assert!(*n <= BUNCH_LIMIT);
                list.push((x, z, seed));
                true
            });
            list
        };
        let points = generate();
        assert_eq!(points, generate());
        assert!(points.len() > 15000);
        for &(x, z, seed) in points.iter().step_by(1209) {
            let mut g = grass::TileGeometry::default();
            let bunch = Bush {
                base: [x, 310, z],
                radius: 5.,
                moisture: 0.3,
                seed,
            };
            emit_bunch(&mut g, &bunch, &map, true);
            assert_eq!(g.triangle_count(), 8);
            assert_eq!(g.positions.len(), 12);
            assert!(g.indices.iter().all(|&i| (i as usize) < g.positions.len()));
            for row in g.uvs.chunks_exact(6) {
                assert!(row[0][1] > row[2][1] && row[2][1] > row[4][1]);
            }
            assert!(g.positions.iter().flatten().all(|v| v.is_finite()));
            assert!(g.uvs.iter().flatten().all(|v| (0.0..=1.0).contains(v)));
        }
    }

    #[test]
    fn survey_tracks_real_roads_and_wet_banks() {
        let fields = world_quality::built_in();
        assert_eq!(fields.grid(), [625, 625]);
        assert_eq!(fields.layers(), render::ground_survey::SCREE_LAYERS);
        assert_eq!(fields.pixels().len(), 625 * 625 * fields.layers() as usize * 4);
        assert!(fields.channel(3024, 3024, 1, 1) < 0.05);
        assert!(fields.channel(3450, 4420, 2, 2) > 0.42);
        // Follow the same bank up through three 1.6 m cells. An unrelated
        // point inland can be in a damp meadow without being on a shore.
        let margin = fields.channel(3490, 4420, 2, 2);
        assert!(margin > 0.5 && fields.channel(3490, 4420, 3, 2) > 0.4);
        assert!(fields.channel(3490, 4404, 2, 2) > margin);
        for z in [4436, 4452, 4468] {
            assert!(margin > fields.channel(3490, z, 2, 2) + 0.25);
            assert_eq!(fields.channel(3490, z, 3, 2), 0.);
        }
    }

    #[test]
    fn wet_meadow_contributes_moisture_without_creating_a_second_shore() {
        let fields = world_quality::built_in();
        let ecology = render::ground_survey::RIDGE_LAYERS;
        let meadow = fields.channel(2520, 1620, 2, 2);
        assert!(fields.channel(2520, 1620, ecology, 1) > 0.8);
        assert!(meadow > 0.6);
        for x in [2520, 2616, 2632, 2648] {
            assert_eq!(fields.channel(x, 1620, 3, 2), 0.);
            assert_eq!(fields.channel(x, 1620, 4, 2), 0.);
        }
        for x in [2616, 2632, 2648] {
            assert!(fields.channel(x, 1620, ecology, 1) < 0.05);
            assert!(meadow > fields.channel(x, 1620, 2, 2) + 0.25);
        }
    }

    fn miniature_scrub_survey(size: [u32; 2], ground_y: u16) -> Arc<GroundSurvey> {
        use modding::ground_survey::{checksum, PITCH};
        use render::ground_survey::{HEADER, LAYERS};
        let [nx, nz] = size.map(|v| (v / PITCH) as usize);
        let plane = nx * nz * 4;
        let mut bytes = vec![0u8; HEADER + plane * LAYERS as usize];
        bytes[..8].copy_from_slice(b"RTSVGS05");
        for (i, n) in [size[0], size[1], PITCH, LAYERS].into_iter().enumerate() {
            bytes[8 + i * 4..12 + i * 4].copy_from_slice(&n.to_le_bytes());
        }
        let h = ground_y.to_le_bytes();
        for c in 0..nx * nz {
            // Layer 0: flat normal (128, 128) + ground_y
            let p0 = HEADER + c * 4;
            bytes[p0..p0 + 4].copy_from_slice(&[128, 128, h[0], h[1]]);
            // Layer 1: clear of roads (r = 255)
            let p1 = HEADER + plane + c * 4;
            bytes[p1..p1 + 4].copy_from_slice(&[255, 255, 128, 128]);
            // Layer 2: rich turf (230), low rock (10), wet moisture (200), open sky (255)
            let p2 = HEADER + 2 * plane + c * 4;
            bytes[p2..p2 + 4].copy_from_slice(&[230, 10, 200, 255]);
            // Layer 3: shore/wash wet seed for thickets
            let p3 = HEADER + 3 * plane + c * 4;
            bytes[p3..p3 + 4].copy_from_slice(&[255, 255, 200, 180]);
            // Layer 4: litter & wind shelter
            let p4 = HEADER + 4 * plane + c * 4;
            bytes[p4..p4 + 4].copy_from_slice(&[200, 0, 200, 220]);
        }
        let integrity = checksum([&bytes[..40], &bytes[48..]]);
        bytes[40..48].copy_from_slice(&integrity.to_le_bytes());
        Arc::new(GroundSurvey::decode(bytes.into()).unwrap())
    }

    #[test]
    fn world_quality_z_toggle_reseeds_thickets_and_responds_to_paused_edits() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        layout.procedural_relief = false;
        // 4-block hand-planted tree stem + 3 crown tiers.
        layout.blocks.extend([
            modding::range::RangeBlock {
                min: [320, 16, 320],
                max: [324, 36, 324],
                material: 5,
            },
            modding::range::RangeBlock {
                min: [308, 36, 308],
                max: [336, 44, 336],
                material: 4,
            },
            modding::range::RangeBlock {
                min: [312, 44, 312],
                max: [332, 50, 332],
                material: 4,
            },
            modding::range::RangeBlock {
                min: [316, 50, 316],
                max: [328, 56, 328],
                material: 4,
            },
        ]);
        let sim = BlastRange::with_layout(config(false, false), layout).unwrap();
        let survey = miniature_scrub_survey([sim.size()[0], sim.size()[2]], 16);
        let scene = Scene {
            sim,
            generation: 7,
            energy: false,
            anni: false,
            paused: true,
            frame: 0,
            finish: 10,
            out: None,
            all_frames: false,
            wait: 0,
            captured: 0,
            acc: 0.0,
            present_alpha: None,
            repeat: false,
            view: 1,
            camera_sweep: false,
            patrol: 1,
            previous_shell: None,
            fps: 60.0,
            step_us: 0,
            flame: 0,
            realtime: true,
            live_elapsed: 0.0,
            last_capture: 0,
            layout_file: None,
            power: 1000,
            uncovered: false,
            unit_override: None,
            skip_delta: false,
            notice: String::new(),
        };
        let mut gas = GasInput::default();
        gas.ground_survey = Some(survey);
        gas.params.world_quality.x = 1.0;
        gas.params.world_quality.z = 1.0; // Non-PG modern map quality!

        let mut app = App::new();
        app.insert_resource(scene)
            .insert_resource(gas)
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<grass::FoliageMaterial>>()
            .init_resource::<Assets<ShaderBuffer>>()
            .init_resource::<Assets<Image>>()
            .add_systems(Update, publish);

        let total_indices = |app: &mut App| -> usize {
            let world = app.world_mut();
            let mut q = world.query::<(&Mesh3d, Has<bevy::light::NotShadowCaster>)>();
            let handles: Vec<_> = q
                .iter(world)
                .map(|(m, not_shadow)| {
                    assert!(
                        not_shadow,
                        "range_scrub cross-cards must carry NotShadowCaster"
                    );
                    m.0.clone()
                })
                .collect();
            let meshes = world.resource::<Assets<Mesh>>();
            handles
                .iter()
                .filter_map(|h| meshes.get(h))
                .filter_map(|m| m.indices())
                .map(|i| i.len())
                .sum()
        };

        // Non-PG modern quality (`x = 1.0, z = 1.0`) ALREADY populates plant_cover + bunches + thickets!
        app.update();
        let initial_indices = total_indices(&mut app);
        assert!(initial_indices > 0);
        assert!(
            app.world().resource::<GasInput>().plant_cover.is_some(),
            "non-PG modern maps must enable gas.plant_cover"
        );

        // Paused live terrain edit (`tick` stays 0, `removed` stays 0): bury surface columns in one tile patch first,
        // verify dirty-tile paused invalidation + idle paused idempotence, then bury all remaining columns.
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.sim.world.max_materialize_per_tick = usize::MAX;
            scene.sim.world.max_edits_per_tick = usize::MAX;
            for z in 64..256 {
                for x in 64..256 {
                    if let Some(y) = scene.sim.world.soil_height(x, z) {
                        scene
                            .sim
                            .world
                            .queue_edit(voxel::Edit::put(x, y, z, 2));
                    }
                }
            }
            let st = scene.sim.world.flush();
            assert!(st.applied > 0);
            assert_eq!(scene.sim.tick, 0);
        }
        app.update();
        let partial_indices = total_indices(&mut app);
        assert!(
            partial_indices > 0 && partial_indices < initial_indices,
            "partial paused terrain edit must prune affected tiles: {partial_indices} vs {initial_indices}"
        );
        // Idle paused frame must remain stable.
        app.update();
        assert_eq!(total_indices(&mut app), partial_indices);

        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            let [sx, _, sz] = scene.sim.size();
            for z in 0..sz {
                for x in 0..sx {
                    if let Some(y) = scene.sim.world.soil_height(x, z) {
                        scene
                            .sim
                            .world
                            .queue_edit(voxel::Edit::put(x, y, z, 2));
                    }
                }
            }
            let st = scene.sim.world.flush();
            assert!(st.applied > 0);
            assert_eq!(scene.sim.tick, 0);
        }
        app.update();
        assert_eq!(
            total_indices(&mut app),
            0,
            "paused terrain edit must clear buried scrub without advancing sim.tick"
        );

        // Dropping world_quality.x below 0.5 (legacy / metric overlay) clears plant_cover cleanly.
        app.world_mut()
            .resource_mut::<GasInput>()
            .params
            .world_quality
            .x = 0.0;
        app.update();
        assert!(app.world().resource::<GasInput>().plant_cover.is_none());
    }

    #[test]
    fn under_tree_shrubs_skip_wooden_houses_and_only_seed_four_block_trees() {
        use modding::ground_survey::{checksum, PITCH};
        use render::ground_survey::{HEADER, LAYERS};

        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        layout.procedural_relief = false;
        layout.blocks.clear();
        layout.forest_regions = Some(Vec::new());
        let gl = layout.ground_level;
        // Wooden building / bridge (`mat=5` NOT part of a 4-block tree) at (120, 120).
        layout.blocks.push(modding::range::RangeBlock {
            min: [100, gl, 100],
            max: [140, gl + 24, 140],
            material: 5,
        });
        // Real 4-block hand-planted tree at (360, 360).
        layout.blocks.extend([
            modding::range::RangeBlock {
                min: [358, gl, 358],
                max: [362, gl + 20, 362],
                material: 5,
            },
            modding::range::RangeBlock {
                min: [346, gl + 20, 346],
                max: [374, gl + 30, 374],
                material: 4,
            },
            modding::range::RangeBlock {
                min: [350, gl + 30, 350],
                max: [370, gl + 38, 370],
                material: 4,
            },
            modding::range::RangeBlock {
                min: [354, gl + 38, 354],
                max: [366, gl + 44, 366],
                material: 4,
            },
        ]);
        let sim = BlastRange::with_layout(config(false, false), layout).unwrap();

        // Construct a barren survey (hard_pad=255 everywhere so thickets & bunches emit 0)
        // isolating ONLY the under-tree shrub seeding loop!
        let size = [sim.size()[0], sim.size()[2]];
        let [nx, nz] = size.map(|v| (v / PITCH) as usize);
        let plane = nx * nz * 4;
        let mut bytes = vec![0u8; HEADER + plane * LAYERS as usize];
        bytes[..8].copy_from_slice(b"RTSVGS05");
        for (i, n) in [size[0], size[1], PITCH, LAYERS].into_iter().enumerate() {
            bytes[8 + i * 4..12 + i * 4].copy_from_slice(&n.to_le_bytes());
        }
        let h = (gl as u16).to_le_bytes();
        for c in 0..nx * nz {
            bytes[HEADER + c * 4..HEADER + c * 4 + 4].copy_from_slice(&[128, 128, h[0], h[1]]);
            // Layer 5 channel 2 = hard_pad = 255 -> suppresses bunches & thickets completely.
            let p5 = HEADER + 5 * plane + c * 4;
            bytes[p5..p5 + 4].copy_from_slice(&[0, 0, 255, 0]);
        }
        let integrity = checksum([&bytes[..40], &bytes[48..]]);
        bytes[40..48].copy_from_slice(&integrity.to_le_bytes());
        let barren = GroundSurvey::decode(bytes.into()).unwrap();

        let mut understory = Understory::default();
        understory.seed(&sim, &barren, false);
        let plants: Vec<&Bush> = understory
            .tiles
            .values()
            .flat_map(|t| t.plants.iter())
            .collect();
        assert!(!plants.is_empty(), "expected under-tree shrubs around 4-block tree");
        for b in &plants {
            let near_house = (b.base[0] - 120).abs() < 60 && (b.base[2] - 120).abs() < 60;
            assert!(
                !near_house,
                "wooden house at (120,120) must NEVER spawn shrubs, found bush at {:?}",
                b.base
            );
            assert!(
                (b.base[0] - 360).abs() <= 20 && (b.base[2] - 360).abs() <= 20,
                "shrub must belong to 4-block tree at (360,360), found {:?}",
                b.base
            );
        }
    }
}
