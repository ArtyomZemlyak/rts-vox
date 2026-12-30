use crate::range::{
    RangeBlock, RangeCanyon, RangeForest, RangeHeightfield, RangeLayout, RangePeak, RangeRoad,
    RangeUnitDef, RangeUnitKind, RangeZone,
};
use serde::{Deserialize, Serialize};

#[cfg(feature = "foundry")]
#[path = "map_studio_exchange.rs"]
pub mod exchange;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum Brush {
    Raise,
    Lower,
    Flatten,
    Smooth,
    Noise,
    Material,
    Erase,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum BrushShape {
    Circle,
    Square,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum Feature {
    Ridge,
    Canyon,
    Forest,
    Road,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum ObjectRecipe {
    House,
    Tower,
    Rocks,
    Grove,
}
fn hash(x: i32, z: i32, seed: u32) -> u32 {
    let n = (x as u32).wrapping_mul(73_856_093) ^ (z as u32).wrapping_mul(19_349_663) ^ seed;
    n ^ n >> 11 ^ n >> 21
}
fn inside(shape: BrushShape, at: [i32; 2], center: [i32; 2], radius: i32) -> bool {
    let (dx, dz) = (at[0] - center[0], at[1] - center[1]);
    match shape {
        BrushShape::Circle => {
            i64::from(dx) * i64::from(dx) + i64::from(dz) * i64::from(dz)
                <= i64::from(radius) * i64::from(radius)
        }
        BrushShape::Square => dx.abs() <= radius && dz.abs() <= radius,
    }
}
fn blank_layout(side: u32, ground: i32) -> Result<RangeLayout, String> {
    if !(512..=16384).contains(&side) || side % 32 != 0 || !(32..=256).contains(&ground) {
        return Err("invalid map studio dimensions".into());
    }
    let mut layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron"))?;
    layout.size = [side, 512, side];
    layout.ground_level = ground;
    layout.battle = false;
    layout.idle_enemies = false;
    layout.endless_battle = false;
    layout.laboratory = false;
    layout.allow_overlap = false;
    layout.gun_point = true;
    layout.gun = [side as i32 / 2, ground, side as i32 / 2];
    layout.target = layout.gun;
    layout.clear_min = [32, 32];
    layout.clear_max = [64, 64];
    layout.zones.clear();
    layout.units.clear();
    layout.unit_yaws.clear();
    layout.blocks.clear();
    layout.initial_debris.clear();
    layout.roads.clear();
    layout.mounds.clear();
    layout.rock_mounds.clear();
    layout.canyons.clear();
    layout.necks.clear();
    layout.canyon_ramps.clear();
    layout.heightfield = Some(RangeHeightfield::new(side, ground));
    layout.peaks.clear();
    layout.ridges.clear();
    layout.shields.clear();
    layout.course = None;
    layout.lab_devices.clear();
    layout.procedural_relief = false;
    layout.subsoil_material = 1;
    layout.strata = None;
    layout.forest_regions = Some(Vec::new());
    layout.economy = None;
    layout.ready = None;
    layout.power_milli = vec![1000];
    layout.unit_resistance = 180;
    layout.validate()?;
    Ok(layout)
}
pub fn plain(side: u32, ground: i32) -> Result<RangeLayout, String> {
    blank_layout(side, ground)
}
pub fn bases(side: u32, ground: i32) -> Result<RangeLayout, String> {
    let mut layout = blank_layout(side, ground)?;
    let p = side as i32 / 4;
    layout.battle = true;
    layout.strata = Some(crate::range::RangeStrata::stock_for_seed(
        side.wrapping_mul(0x9e37_79b9) ^ (ground as u32),
    ));
    layout.economy = Some(crate::range_economy::RangeEconomy::stock());
    layout.ready = Some(crate::range::RangeReady {
        store: 30_000_000,
        ..Default::default()
    });
    for (allied, c) in [(true, p), (false, p * 3)] {
        let sign = if allied { 1 } else { -1 };
        layout.units.extend([
            RangeUnitDef {
                kind: RangeUnitKind::Base,
                allied,
                at: [c, ground, c],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Commander,
                allied,
                at: [c - sign * 160, ground, c + sign * 160],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::PowerPlantT1,
                allied,
                at: [c + sign * 200, ground, c - sign * 160],
                weapon: None,
            },
        ]);
        let spawn = [c - sign * 160, ground, c + sign * 160];
        layout.zones.push(RangeZone {
            name: if allied {
                "Союзная база".into()
            } else {
                "Вражеская база".into()
            },
            min: [c - 400, c - 400],
            max: [c + 400, c + 400],
            spawn,
            target: [c, ground, c],
            level: Some(ground),
            scenario: None,
        });
    }
    layout.gun = layout.units[1].at;
    layout.target = layout.units[3].at;
    layout.validate()?;
    Ok(layout)
}
pub fn apply_brush(
    layout: &mut RangeLayout,
    brush: Brush,
    shape: BrushShape,
    at: [i32; 2],
    radius: i32,
    strength: i32,
    material: u16,
    seed: u32,
) -> Result<(), String> {
    if !(16..=1024).contains(&radius)
        || !(1..=256).contains(&strength)
        || (brush == Brush::Material && ![6, 7, 8, 10].contains(&material))
    {
        return Err("invalid map studio brush".into());
    }
    let ground = layout.ground_level;
    let ceiling = layout.size[1] as i32;
    let field = layout
        .heightfield
        .get_or_insert_with(|| RangeHeightfield::new(layout.size[0].min(layout.size[2]), ground));
    let old = field.heights.clone();
    let target = field.height(at[0], at[1]).unwrap_or(ground);
    let width = field.size[0] as usize;
    for gz in 0..field.size[1] as usize {
        for gx in 0..field.size[0] as usize {
            let i = gz * width + gx;
            let point = [
                field.origin[0] + gx as i32 * field.cell + field.cell / 2,
                field.origin[1] + gz as i32 * field.cell + field.cell / 2,
            ];
            if !inside(shape, point, at, radius) {
                continue;
            }
            let (dx, dz) = (point[0] - at[0], point[1] - at[1]);
            let falloff = match shape {
                BrushShape::Circle => {
                    let d2 = i64::from(dx) * i64::from(dx) + i64::from(dz) * i64::from(dz);
                    let r2 = i64::from(radius) * i64::from(radius);
                    ((r2 - d2).max(0) * i64::from(strength) / r2).max(1) as i32
                }
                BrushShape::Square => strength,
            };
            let next = match brush {
                Brush::Raise => old[i] + falloff,
                Brush::Lower => old[i] - falloff,
                Brush::Flatten => target,
                Brush::Smooth => {
                    let mut sum = 0i64;
                    let mut count = 0i64;
                    for (ox, oz) in [(-1, 0), (1, 0), (0, -1), (0, 1), (0, 0)] {
                        let (x, z) = (gx as i32 + ox, gz as i32 + oz);
                        if x >= 0 && z >= 0 && x < field.size[0] as i32 && z < field.size[1] as i32
                        {
                            sum += i64::from(old[z as usize * width + x as usize]);
                            count += 1;
                        }
                    }
                    (sum / count) as i32
                }
                Brush::Noise => {
                    let span = strength * 2 + 1;
                    old[i] + (hash(gx as i32, gz as i32, seed) % span as u32) as i32 - strength
                }
                Brush::Material | Brush::Erase => old[i],
            };
            field.heights[i] = if brush == Brush::Erase {
                ground
            } else {
                next.clamp(1, ceiling - 1)
            };
            if brush == Brush::Material {
                field.materials[i] = material;
            } else if brush == Brush::Erase {
                field.materials[i] = 0;
            }
        }
    }
    if matches!(brush, Brush::Erase | Brush::Flatten) {
        field
            .relief
            .retain_mut(|p| p.retain_outside(|pt| inside(shape, pt, at, radius)));
    }
    if brush == Brush::Erase {
        layout.blocks.retain(|b| {
            !inside(
                shape,
                [(b.min[0] + b.max[0]) / 2, (b.min[2] + b.max[2]) / 2],
                at,
                radius,
            )
        });
        layout
            .units
            .retain(|u| !inside(shape, [u.at[0], u.at[2]], at, radius));
    }
    layout.validate()
}
pub fn generate_feature(
    layout: &mut RangeLayout,
    feature: Feature,
    at: [i32; 2],
    radius: i32,
    strength: i32,
    seed: u32,
) -> Result<(), String> {
    if !(32..=1024).contains(&radius) || !(1..=512).contains(&strength) {
        return Err("invalid map studio feature".into());
    }
    let side = layout.size[0] as i32;
    let clamp = |v: i32| v.clamp(32, side - 32);
    match feature {
        Feature::Ridge => {
            const DIRECTIONS: [[i32; 2]; 8] = [
                [1024, 0],
                [724, 724],
                [0, 1024],
                [-724, 724],
                [-1024, 0],
                [-724, -724],
                [0, -1024],
                [724, -724],
            ];
            let outline = DIRECTIONS
                .iter()
                .enumerate()
                .map(|(i, d)| {
                    let r = radius * (70 + (hash(i as i32, 0, seed) % 61) as i32) / 100;
                    [
                        clamp(at[0] + d[0] * r / 1024),
                        clamp(at[1] + d[1] * r / 1024),
                    ]
                })
                .collect();
            layout.peaks.push(RangePeak {
                outline,
                height: (layout.ground_level + strength).min(layout.size[1] as i32 - 1),
                slope: (radius / 2).clamp(16, 1024),
                seed,
            });
        }
        Feature::Canyon => {
            let half = (radius / 4).clamp(16, 512);
            layout.canyons.push(RangeCanyon {
                depth: ((layout.ground_level - 16).max(32) / 4 * 4),
                terrace: (radius / 8).clamp(16, 128),
                seed,
                points: vec![
                    [clamp(at[0] - radius), clamp(at[1] - radius / 4), half],
                    [at[0], at[1], (half + 16).min(512)],
                    [clamp(at[0] + radius), clamp(at[1] + radius / 4), half],
                ],
            });
        }
        Feature::Forest => {
            layout
                .forest_regions
                .get_or_insert_with(Vec::new)
                .push(RangeForest {
                    min: [clamp(at[0] - radius), clamp(at[1] - radius)],
                    max: [clamp(at[0] + radius), clamp(at[1] + radius)],
                    density: strength.clamp(1, 100) as u32,
                    fade_at_edge: false,
                    habitat: String::new(),
                    tree_height: None,
                });
        }
        Feature::Road => layout.roads.push(RangeRoad {
            width: (radius / 4).clamp(16, 96),
            points: vec![
                [clamp(at[0] - radius), at[1]],
                [at[0], at[1]],
                [clamp(at[0] + radius), at[1]],
            ],
        }),
    }
    layout.validate()
}
pub fn surface_height(layout: &RangeLayout, at: [i32; 2]) -> i32 {
    let base = layout
        .heightfield
        .as_ref()
        .and_then(|field| field.height(at[0], at[1]))
        .unwrap_or(layout.ground_level);
    let raised = layout
        .mounds
        .iter()
        .enumerate()
        .filter_map(|(i, _)| layout.mound_height(i, at[0], at[1]))
        .chain(
            layout
                .peaks
                .iter()
                .filter_map(|peak| peak.height(at[0], at[1], layout.ground_level)),
        )
        .chain(
            layout
                .ridges
                .iter()
                .filter_map(|ridge| ridge.height(at[0], at[1], layout.ground_level)),
        )
        .max()
        .unwrap_or(base)
        .max(base);
    let preserved = layout.necks.iter().any(|neck| neck.contains(at[0], at[1]));
    let cut = (!preserved)
        .then(|| {
            layout
                .canyons
                .iter()
                .filter_map(|canyon| canyon.floor(at[0], at[1], layout.ground_level))
                .min()
        })
        .flatten();
    let natural = cut.unwrap_or(raised);
    layout
        .canyon_ramps
        .iter()
        .filter_map(|ramp| ramp.height(at[0], at[1]))
        .max()
        .unwrap_or(natural)
}

pub fn stamp_object(
    layout: &mut RangeLayout,
    recipe: ObjectRecipe,
    at: [i32; 2],
    seed: u32,
) -> Result<(), String> {
    let y = surface_height(layout, at);
    let mut block = |min: [i32; 3], max: [i32; 3], material: u16| {
        layout.blocks.push(RangeBlock { min, max, material });
    };
    match recipe {
        ObjectRecipe::House => {
            let (x, z) = (at[0], at[1]);
            block([x - 48, y, z - 40], [x + 48, y + 48, z + 40], 5);
            block([x - 43, y + 4, z - 35], [x + 43, y + 44, z + 35], 0);
            block([x - 56, y + 48, z - 48], [x + 56, y + 56, z + 48], 3);
            block([x - 16, y, z + 35], [x + 16, y + 32, z + 40], 0);
        }
        ObjectRecipe::Tower => {
            for (ox, oz) in [(-24, -24), (24, -24), (-24, 24), (24, 24)] {
                block(
                    [at[0] + ox - 4, y, at[1] + oz - 4],
                    [at[0] + ox + 4, y + 96, at[1] + oz + 4],
                    3,
                );
            }
            block(
                [at[0] - 36, y + 88, at[1] - 36],
                [at[0] + 36, y + 104, at[1] + 36],
                2,
            );
            block(
                [at[0] - 40, y + 104, at[1] - 40],
                [at[0] + 40, y + 112, at[1] + 40],
                3,
            );
        }
        ObjectRecipe::Rocks => {
            for i in 0..4i32 {
                let ox = (hash(i, 1, seed) % 97) as i32 - 48;
                let oz = (hash(i, 2, seed) % 97) as i32 - 48;
                let size = 16 + (hash(i, 3, seed) % 25) as i32;
                let height = 16 + (hash(i, 4, seed) % 49) as i32;
                block(
                    [at[0] + ox - size / 2, y, at[1] + oz - size / 2],
                    [at[0] + ox + size / 2, y + height, at[1] + oz + size / 2],
                    6,
                );
            }
        }
        ObjectRecipe::Grove => {
            let radius = 128;
            layout
                .forest_regions
                .get_or_insert_with(Vec::new)
                .push(RangeForest {
                    min: [(at[0] - radius).max(0), (at[1] - radius).max(0)],
                    max: [
                        (at[0] + radius).min(layout.size[0] as i32),
                        (at[1] + radius).min(layout.size[2] as i32),
                    ],
                    density: 45,
                    fade_at_edge: false,
                    habitat: String::new(),
                    tree_height: None,
                });
        }
    }
    layout.validate()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn flatten_uses_visible_height_once_and_erase_clears_the_remaining_cut() {
        let mut map = plain(512, 80).unwrap();
        let field = map.heightfield.as_mut().unwrap();
        field.interpolated = true;
        let mut offsets = vec![0; 20 * 3];
        offsets[21] = 24;
        offsets[38] = -9;
        let patch = crate::range::ReliefPatch::new([108, 108], [20, 3], 4, offsets).unwrap();
        field.relief.push(patch);
        let height = |m: &RangeLayout, x| m.heightfield.as_ref().unwrap().height(x, 112).unwrap();
        assert_eq!(height(&map, 112), 104);
        apply_brush(
            &mut map,
            Brush::Material,
            BrushShape::Square,
            [112, 112],
            32,
            12,
            10,
            7,
        )
        .unwrap();
        assert_eq!(height(&map, 112), 104);
        apply_brush(
            &mut map,
            Brush::Flatten,
            BrushShape::Circle,
            [112, 112],
            32,
            12,
            10,
            7,
        )
        .unwrap();
        assert_eq!(height(&map, 112), 104);
        assert_eq!(height(&map, 180), 71);
        let f = map.heightfield.as_ref().unwrap();
        assert_eq!(f.relief[0].depression_in([170, 108], [190, 120]), 9);
        apply_brush(
            &mut map,
            Brush::Erase,
            BrushShape::Square,
            [180, 112],
            32,
            12,
            10,
            7,
        )
        .unwrap();
        assert_eq!(height(&map, 180), 80);
        assert!(map.heightfield.as_ref().unwrap().relief.is_empty());
    }

    #[test]
    fn templates_and_height_brushes_are_valid_deterministic_and_roundtrip() {
        let plain = plain(2048, 80).unwrap();
        assert!(plain.units.is_empty());
        assert_eq!(
            RangeLayout::from_ron(&plain.to_ron().unwrap()).unwrap(),
            plain
        );
        let base_layout = bases(2048, 80).unwrap();
        assert_eq!(
            base_layout
                .units
                .iter()
                .filter(|u| u.kind == RangeUnitKind::Base)
                .count(),
            2
        );
        let mut edited = plain;
        apply_brush(
            &mut edited,
            Brush::Raise,
            BrushShape::Circle,
            [1024, 1024],
            128,
            32,
            7,
            42,
        )
        .unwrap();
        assert!(
            edited
                .heightfield
                .as_ref()
                .unwrap()
                .height(1024, 1024)
                .unwrap()
                > 80
        );
        apply_brush(
            &mut edited,
            Brush::Flatten,
            BrushShape::Square,
            [1024, 1024],
            96,
            16,
            7,
            42,
        )
        .unwrap();
        apply_brush(
            &mut edited,
            Brush::Smooth,
            BrushShape::Circle,
            [1024, 1024],
            96,
            16,
            7,
            42,
        )
        .unwrap();
        apply_brush(
            &mut edited,
            Brush::Material,
            BrushShape::Circle,
            [1024, 1024],
            96,
            16,
            10,
            42,
        )
        .unwrap();
        assert_eq!(
            edited.heightfield.as_ref().unwrap().material(1024, 1024),
            Some(10)
        );
        apply_brush(
            &mut edited,
            Brush::Erase,
            BrushShape::Circle,
            [1024, 1024],
            96,
            16,
            7,
            42,
        )
        .unwrap();
        assert_eq!(
            edited.heightfield.as_ref().unwrap().height(1024, 1024),
            Some(80)
        );
        apply_brush(
            &mut edited,
            Brush::Lower,
            BrushShape::Circle,
            [1024, 1024],
            96,
            24,
            7,
            42,
        )
        .unwrap();
        assert!(
            edited
                .heightfield
                .as_ref()
                .unwrap()
                .height(1024, 1024)
                .unwrap()
                < 80
        );
        let mut a = bases(2048, 80).unwrap();
        let mut b = a.clone();
        apply_brush(
            &mut a,
            Brush::Noise,
            BrushShape::Circle,
            [1024, 1024],
            128,
            24,
            7,
            99,
        )
        .unwrap();
        apply_brush(
            &mut b,
            Brush::Noise,
            BrushShape::Circle,
            [1024, 1024],
            128,
            24,
            7,
            99,
        )
        .unwrap();
        assert_eq!(a, b);
    }
    #[test]
    fn features_and_generated_objects_are_bounded_and_repeatable() {
        for feature in [
            Feature::Ridge,
            Feature::Canyon,
            Feature::Forest,
            Feature::Road,
        ] {
            let mut layout = plain(2048, 80).unwrap();
            generate_feature(&mut layout, feature, [1024, 1024], 192, 128, 42).unwrap();
            match feature {
                Feature::Ridge => assert_eq!(layout.peaks.len(), 1),
                Feature::Canyon => assert_eq!(layout.canyons.len(), 1),
                Feature::Forest => assert_eq!(layout.forest_regions.unwrap().len(), 1),
                Feature::Road => assert_eq!(layout.roads.len(), 1),
            }
        }
        for recipe in [
            ObjectRecipe::House,
            ObjectRecipe::Tower,
            ObjectRecipe::Rocks,
            ObjectRecipe::Grove,
        ] {
            let mut a = plain(2048, 80).unwrap();
            let mut b = a.clone();
            stamp_object(&mut a, recipe, [1024, 1024], 42).unwrap();
            stamp_object(&mut b, recipe, [1024, 1024], 42).unwrap();
            assert_eq!(a, b);
        }
        let mut ridge = plain(2048, 80).unwrap();
        generate_feature(&mut ridge, Feature::Ridge, [1024, 1024], 256, 512, 42).unwrap();
        let ground = surface_height(&ridge, [1024, 1024]);
        assert!(ground > 80);
        stamp_object(&mut ridge, ObjectRecipe::House, [1024, 1024], 42).unwrap();
        assert_eq!(ridge.blocks[0].min[1], ground);
    }
}
