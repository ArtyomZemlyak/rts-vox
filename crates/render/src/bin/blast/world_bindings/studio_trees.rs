//! A world-kit retains "pine" on the four owner blocks, never the Studio
//! variant ID. Match the exact translated and uniformly scaled signature.
//! The companion Python test derives these rows from studio_models.source.
use super::{BTreeMap, BindingSource, CONIFERS, pack};

type Rows = [[i32; 7]; 4];

// Indices into CONIFERS. Order is default (open bole), fir, young.
const FORMS: [(usize, Rows); 3] = [
    (2, [
        [0, 0, 0, 4, 18, 4, 5],
        [-10, 18, -10, 14, 30, 14, 4],
        [-7, 30, -7, 11, 42, 11, 4],
        [-4, 42, -4, 8, 54, 8, 4],
    ]),
    (1, [
        [0, 0, 0, 4, 9, 4, 5],
        [-12, 9, -12, 16, 26, 16, 4],
        [-9, 26, -9, 13, 43, 13, 4],
        [-5, 43, -5, 9, 60, 9, 4],
    ]),
    (3, [
        [0, 0, 0, 4, 8, 4, 5],
        [-6, 8, -6, 10, 16, 10, 4],
        [-4, 16, -4, 8, 24, 8, 4],
        [-2, 24, -2, 6, 32, 6, 4],
    ]),
];

pub(super) type Profiles = BTreeMap<[i32; 3], usize>;

// sites.js::treeGrowth and studio_sites._grove. Centred unit-scale trees
// share one seed for all six vertical boundaries, including the joins.
fn growth(x: i32, z: i32) -> i32 {
    let seed = (x.div_euclid(28) as u32).wrapping_mul(73_856_093)
        ^ (z.div_euclid(28) as u32).wrapping_mul(19_349_663);
    88 + (super::mix32(seed ^ 0x63d8_3595) % 25) as i32
}

// The older field_parts::pine assets have different tier widths and skirts.
// Keep these separate from the three hand-authored Studio profiles above.
pub(super) const FIELD: usize = 6;
const fn field_rows(h: i32) -> Rows {
    let r = h * 27 / 100;
    let m = r * 4 / 5;
    let t = r / 2;
    let stem = h * 4 / 10;
    let mid = h * 7 / 10;
    let top = h * 9 / 10;
    [
        [0, 0, 0, 4, stem, 4, 5],
        [2-r, stem, 2-r, 2+r, mid, 2+r, 4],
        [2-m, mid, 2-m, 2+m, top, 2+m, 4],
        [2-t, top, 2-t, 2+t, h, 2+t, 4],
    ]
}
const FIELD_FORMS: [(usize, Rows); 3] = [
    (FIELD, field_rows(47)),
    (FIELD, field_rows(56)),
    (FIELD, field_rows(68)),
];

// world_kit.py writes the complete core first, followed by optional owners.
// A missing trunk, foreign UV chart or custom tree keeps its original binding.
pub(super) fn stock_core(shapes: &[u8]) -> bool {
    shapes.starts_with(pack::SHAPES)
}

fn profile(blocks: &[[i32; 7]], kinds: &[String], field: bool) -> Option<usize> {
    let four = blocks.get(..4)?;
    if !kinds.get(..4)?.iter().all(|k| k == "pine")
        || (blocks.get(4).is_some_and(|b| b[6] == 4)
            && kinds.get(4).is_some_and(|k| k == "pine"))
    {
        return None;
    }
    let stem = four[0];
    let width = stem[3].checked_sub(stem[0])?;
    if !matches!(width, 4 | 8 | 12) {
        return None;
    }
    let exact = |percent| {
        let extra = if field { &FIELD_FORMS[..] } else { &[] };
        FORMS.iter().chain(extra).find_map(|(index, rows)| {
            four.iter().zip(rows).all(|(row, expected)| {
                row[6] == expected[6] && (0..6).all(|j| {
                    let raw = expected[j] * (width / 4);
                    let delta = if j % 3 == 1 { (raw * percent + 50) / 100 } else { raw };
                    stem[j % 3].checked_add(delta) == Some(row[j])
                })
            }).then_some(*index)
        })
    };
    exact(100).or_else(|| (width == 4).then(|| exact(growth(stem[0]+2, stem[2]+2))).flatten())
}

pub(super) fn scan(source: BindingSource<'_>, field: bool) -> Profiles {
    let mut roots = Profiles::new();
    if let BindingSource::Layout(map, Some(kit)) = source {
        for (i, row) in kit.blocks.iter().enumerate() {
            if row[6] != 5 { continue; }
            if let Some(form) = profile(&kit.blocks[i..], &kit.kinds[i..], field) {
                // The layout can have a uniform vertical adjustment relative to the kit.
                let b = &map.blocks[i];
                let half = (row[3] - row[0]) / 2;
                roots.insert([b.min[0] + half, b.min[1], b.min[2] + half], form);
            }
        }
    }
    roots
}

// Share the three authored forms across scenes. Add one field family
// only when needed. Never load industrial meshes here.
pub(super) fn modules(bytes: &[u8], field: bool) -> pack::Library {
    let mut names: Vec<_> = FORMS.iter().flat_map(|(i, _)| {
        let tree = &CONIFERS[*i];
        tree.crown.into_iter().chain([tree.limbs])
    }).collect();
    // Use the PG pine's exact envelope but give it private names. Replacing
    // "pine" or publishing "pine_limbs" would change unrelated forest cells.
    let base = &CONIFERS[0];
    let parts = || base.crown.into_iter().chain([base.limbs]);
    if field {
        names.extend(parts());
    }
    let mut lib = pack::decode_builtin_subset(bytes, &names).expect("built-in conifer library");
    if field {
        let alias = &CONIFERS[FIELD];
        for (from, to) in parts().zip(alias.crown.into_iter().chain([alias.limbs])) {
            let entry = lib.remove(from).expect("decoded field pine");
            lib.insert(to.into(), entry);
        }
    }
    lib
}

pub(super) fn fixed(name: &str) -> Option<usize> {
    FORMS.iter().map(|(i, _)| *i).chain([FIELD]).find(|&i| CONIFERS[i].crown[0] == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_pines_require_stock_geometry_and_complete_owner_tiers() {
        let mut changed = pack::SHAPES.to_vec();
        assert!(stock_core(&changed));
        assert!(!stock_core(&changed[..changed.len() - 1]));
        changed.extend_from_slice(b"optional modules");
        assert!(stock_core(&changed));
        changed[24] ^= 1;
        assert!(!stock_core(&changed));

        let kinds = vec![String::from("pine"); 5];
        // A 56 dm field pine, translated to the stem's minimum corner.
        let rows = [
            [0, 0, 0, 4, 22, 4, 5],
            [-13, 22, -13, 17, 39, 17, 4],
            [-10, 39, -10, 14, 50, 14, 4],
            [-5, 50, -5, 9, 56, 9, 4],
        ];
        assert_eq!(profile(&rows, &kinds, false), None);
        assert_eq!(profile(&rows, &kinds, true), Some(FIELD));
        assert_eq!(profile(&rows[..3], &kinds, true), None);
        let mut fifth = rows.to_vec();
        fifth.push(rows[3]);
        assert_eq!(profile(&fifth, &kinds, true), None);
        for (form, template) in FORMS.into_iter().chain(FIELD_FORMS) {
            for scale in 1..=3 {
                let mut data = template;
                for row in &mut data {
                    for j in 0..6 {
                        row[j] = row[j] * scale + [112, 97, 168][j % 3];
                    }
                }
                assert_eq!(profile(&data, &kinds, true), Some(form));
                data[2][3] += 1;
                assert_eq!(profile(&data, &kinds, true), None);
            }
            let mut grove = template;
            let percent = growth(198, 114);
            for row in &mut grove {
                for j in [0, 3] { row[j] += 196; }
                for j in [2, 5] { row[j] += 112; }
                for j in [1, 4] { row[j] = 90 + (row[j] * percent + 50) / 100; }
            }
            assert_eq!(profile(&grove, &kinds, true), Some(form));
        }
    }

    #[test]
    fn grove_height_must_match_the_world_cell_seed() {
        let names = vec![String::from("pine"); 4];
        for (form, template) in FORMS {
            let mut changes = 0;
            for i in 1..128 {
                let mut data = template;
                let percent = growth(28*i+2, 2);
                for row in &mut data {
                    for j in [0,3] { row[j] += 28*i; }
                    for j in [1,4] { row[j] = (row[j] * percent + 50) / 100 + 10; }
                }
                assert_eq!(profile(&data, &names, false), Some(form));
                if percent.abs_diff(100) >= 6 {
                    data[1][4] += 1;
                    assert_eq!(profile(&data, &names, false), None);
                    changes += 1;
                }
            }
            assert!(changes > 10);
        }
    }

    #[test]
    fn complete_owner_groups_only() {
        for (form, template) in FORMS {
            for scale in 1..=3 {
                let mut data = template;
                let x = (1..500).map(|i| 28*i).find(|x| growth(*x+2,431)==100).unwrap();
                for row in &mut data {
                    for j in 0..6 { row[j] = row[j] * scale + [x, 291, 429][j%3]; }
                }
                let mut names = vec![String::from("pine"); 5];
                assert_eq!(profile(&data, &names, false), Some(form));
                assert_eq!(profile(&data[..3], &names, false), None);
                for n in 0..4 {
                    names[n] = "frame".into();
                    assert_eq!(profile(&data, &names, false), None);
                    names[n] = "pine".into();
                    for j in 0..7 {
                        let mut changed = data;
                        changed[n][j] += 1;
                        assert_eq!(profile(&changed, &names, false), None);
                    }
                }
                let mut extra = data.to_vec();
                extra.push(data[3]);
                assert_eq!(profile(&extra, &names, false), None);
            }
        }
    }
}
