//! Shared battle layouts for the client, the preview atlas and headless replay.
use modding::range::{RangeBlock, RangeLayout, RangeReady, RangeUnitDef, RangeUnitKind};
use modding::range_frontier::{Contest, Faction};

pub const SIDE: usize = 220;

pub struct Field {
    pub name: &'static str,
    pub starts: [[i32; 2]; 2],
    pub preserve_terrain: bool,
    source: &'static str,
}

macro_rules! field {
    ($id:literal, $name:literal, $a:expr, $b:expr) => {
        Field {
            name: $name,
            starts: [$a, $b],
            preserve_terrain: false,
            source: include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../data/range-",
                $id,
                ".ron"
            )),
        }
    };
}

const PROVING_GROUND_V2: Field = Field {
    name: "Полигон v2",
    starts: [[1200, 1500], [8800, 8500]],
    preserve_terrain: true,
    source: include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../data/range-proving-ground-v2.ron"
    )),
};

// Positions match the authored bases. The imported city uses the two valley entrances.
pub const FIELDS: &[Field] = &[
    field!("km", "Лесной полигон", [1666, 1666], [8333, 8333]),
    field!("kamenets-km", "Каменец", [2480, 4640], [7520, 5360]),
    field!("alpine-pass", "Горный перевал", [1200, 1500], [8800, 8500]),
    field!("quarries", "Каньонный рубеж", [1200, 1500], [8800, 8500]),
    field!("ore-junction", "Рудничный узел", [1350, 1450], [8650, 8550]),
    field!("wind-ridge", "Ветреный хребет", [1400, 8500], [8600, 1500]),
    field!(
        "basalt-rift",
        "Базальтовый разлом",
        [1270, 5040],
        [8730, 4960]
    ),
    field!("caldera", "Кальдера", [1050, 5000], [8950, 5000]),
    PROVING_GROUND_V2,
];

// The atlas only needs the ordinary commander catalogue.
#[allow(dead_code)]
pub fn faction_arg(word: &str) -> Option<Faction> {
    match word {
        "terrans" => Some(Faction::Terrans),
        "cybers" => Some(Faction::Cybers),
        "aliens" => Some(Faction::Aliens),
        "mycelium" => Some(Faction::Mycelium),
        _ => None,
    }
}

#[allow(dead_code)]
pub fn default_rival(player: Faction) -> Faction {
    if player == Faction::Mycelium {
        Faction::Terrans
    } else {
        Faction::Mycelium
    }
}

/// Return the scenario identifier and its fully deployed, validated layout.
/// Keep the authored colony seats. Commander contests always use v2, even
/// if another map starts preserving its own terrain in the catalogue.
#[allow(dead_code)]
pub fn mineral_field(
    player: Faction,
    rival: Faction,
) -> Result<(&'static str, RangeLayout), String> {
    if player == rival {
        return Err("choose two distinct factions".into());
    }
    if [player, rival].contains(&Faction::Mycelium) {
        return Ok((
            "living-veins",
            modding::range_frontier::living_veins(player, rival)?,
        ));
    }
    let field = &PROVING_GROUND_V2;
    let stock = modding::range_economy::Balance::stock().initial_matter;
    let map = prepare(field.layout()?, Some(field), false, [stock; 2])?;
    let rules = Contest {
        player,
        rival,
        ..Contest::stock()
    };
    Ok(("proving-ground-v2", rules.deploy(map)?))
}

impl Field {
    pub fn direction(&self, second: bool) -> &'static str {
        match (self.starts[usize::from(second)][1], second) {
            (0..=3333, false) => "СЕВЕРО-ЗАПАД",
            (0..=3333, true) => "СЕВЕРО-ВОСТОК",
            (6667.., false) => "ЮГО-ЗАПАД",
            (6667.., true) => "ЮГО-ВОСТОК",
            (_, false) => "ЗАПАД",
            (_, true) => "ВОСТОК",
        }
    }

    pub fn layout(&self) -> Result<RangeLayout, String> {
        let map = RangeLayout::from_ron(self.source)?;
        let editor = modding::range::RangeEditor::from_ron(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../data/range-editor.ron"
        )))?;
        let level = map
            .ground_level
            .max(sim_core::blast::FLOOR + editor.subsoil_units);
        map.with_ground_level(level)
    }
}

/// Keep workshop maps on their own terrain. Only menu starts use the catalogue.
pub fn prepare(
    layout: RangeLayout,
    field: Option<&Field>,
    swap: bool,
    stock: [u64; 2],
) -> Result<RangeLayout, String> {
    prepare_with_doctrine(
        layout,
        field,
        swap,
        stock,
        modding::range_economy::AiDoctrine::Adaptive,
    )
}

#[allow(dead_code)] // Used by blast binary; battle-atlas example shares this module.
pub fn prepare_with_doctrine(
    layout: RangeLayout,
    field: Option<&Field>,
    swap: bool,
    stock: [u64; 2],
    doctrine: modding::range_economy::AiDoctrine,
) -> Result<RangeLayout, String> {
    prepare_with_doctrines(layout, field, swap, stock, None, doctrine)
}

#[allow(dead_code)] // Used by blast binary; battle-atlas example shares this module.
pub fn prepare_with_doctrines(
    mut layout: RangeLayout,
    field: Option<&Field>,
    swap: bool,
    stock: [u64; 2],
    allied_doctrine: Option<modding::range_economy::AiDoctrine>,
    doctrine: modding::range_economy::AiDoctrine,
) -> Result<RangeLayout, String> {
    let width = layout.size[0] as i32;
    let depth = layout.size[2] as i32;
    if width < 3600 || depth < 3600 {
        return Err("Карта слишком мала для боя командиров".into());
    }
    let y = layout.ground_level;
    layout.size[1] = layout.size[1].max(sim_core::blast::placement::catalogue_height(y));
    layout.battle = true;
    layout.endless_battle = false;
    layout.expedition = None;
    // A fresh pair of commander starts replaces any authored contest.
    layout.frontier = None;
    layout.colony = None;
    layout.idle_enemies = false;
    layout.units.clear();
    layout.clear_unit_bodies();
    layout.unit_yaws.clear();
    if let Some(course) = &mut layout.course {
        course.patrols.clear();
    }
    let mut starts = field.map_or(
        [[width / 6, depth / 6], [width * 5 / 6, depth * 5 / 6]],
        |map| map.starts,
    );
    if swap {
        starts.swap(0, 1);
    }
    let preserve = field.is_some_and(|map| map.preserve_terrain);
    for (side, [x, z]) in starts.into_iter().enumerate() {
        if !preserve {
            // Imported relief can drop below the nominal ground. Blend flat pads
            // into the valley so there is no vertical lip at the edge of a base.
            if let Some(grid) = layout.heightfield.as_mut().filter(|_| field.is_some()) {
                for (i, height) in grid.heights.iter_mut().enumerate() {
                    let col = i as i32 % grid.size[0] as i32;
                    let row = i as i32 / grid.size[0] as i32;
                    let dx = grid.origin[0] + col * grid.cell + grid.cell / 2 - x;
                    let dz = grid.origin[1] + row * grid.cell + grid.cell / 2 - z;
                    let t = (dx.abs().max(dz.abs()) - 620).clamp(0, 300);
                    *height = y + (*height - y) * t / 300;
                }
            }
            let radius = if layout.heightfield.is_some() && field.is_some() {
                600
            } else {
                850
            };
            layout.blocks.push(RangeBlock {
                min: [(x - radius).max(1), y, (z - radius).max(1)],
                max: [
                    (x + radius).min(width - 1),
                    (y + 220).min(layout.size[1] as i32),
                    (z + radius).min(depth - 1),
                ],
                material: 0,
            });
        }
        layout.units.push(RangeUnitDef {
            kind: RangeUnitKind::Commander,
            allied: side == 0,
            at: [x, y, z],
            weapon: None,
        });
    }
    let mut economy = modding::range_economy::RangeEconomy::stock();
    if let Some(ai) = economy.balance.as_mut().and_then(|b| b.ai.as_mut()) {
        ai.doctrine = doctrine;
        ai.allied_doctrine = allied_doctrine;
    }
    layout.economy = Some(economy);
    if layout.strata.is_none() {
        let mut canonical = starts;
        if canonical[0] > canonical[1] {
            canonical.swap(0, 1);
        }
        let seed = (layout.size[0] ^ layout.size[2].rotate_left(7))
            .wrapping_mul(0x9e37_79b9)
            ^ (canonical[0][0] as u32).wrapping_mul(0x85eb_ca6b)
            ^ (canonical[0][1] as u32).wrapping_mul(0xc2b2_ae35)
            ^ (layout.canyons.len() as u32).wrapping_mul(0x27d4_eb2f)
            ^ (layout.peaks.len() as u32).wrapping_mul(0x1656_67b1);
        layout.strata = Some(strata_for_field(field.map(|f| f.name), seed));
    }
    layout.ready = Some(RangeReady {
        commander_stock: stock[0],
        enemy_commander_stock: Some(stock[1]),
        ..Default::default()
    });
    Ok(layout)
}

#[allow(dead_code)] // Used by blast binary; battle-atlas example shares this module.
pub fn field_strata_summary(name: &str) -> &'static str {
    match name {
        "Рудничный узел" => "ГЕОЛОГИЯ: ФЕРРИТ · БОГАТЫЕ ЖИЛЫ",
        "Каньонный рубеж" | "Базальтовый разлом" => "ГЕОЛОГИЯ: ОТКРЫТЫЙ ФЕРРИТ · ЭНЕРГОШВЫ",
        "Кальдера" => "ГЕОЛОГИЯ: ЭНЕРГОПЛАСТЫ · ГЛУБИННАЯ РУДА",
        "Горный перевал" | "Ветреный хребет" => "ГЕОЛОГИЯ: СКЛАДЧАТАЯ ПОРОДА · ГРАВИЙ",
        _ => "ГЕОЛОГИЯ: КОРЕННАЯ ПОРОДА · РУДНЫЕ ВЫХОДЫ",
    }
}

fn strata_for_field(name: Option<&str>, seed: u32) -> modding::range::RangeStrata {
    let mut s = modding::range::RangeStrata::stock_for_seed(seed);
    match name {
        Some("Рудничный узел") => {
            s.ferrite_band = 18;
            s.ferrite_cutoff = 92;
            s.rich_band = 20;
            s.rich_cutoff = 112;
        }
        Some("Каньонный рубеж" | "Базальтовый разлом") => {
            s.overburden = 10;
            s.fold_amp = 30;
            s.ferrite_band = 16;
            s.ferrite_cutoff = 98;
            s.energy_cutoff = 114;
        }
        Some("Кальдера") => {
            s.overburden = 12;
            s.energy_band = 14;
            s.energy_cutoff = 98;
            s.rich_depth = 78;
            s.rich_cutoff = 118;
        }
        Some("Горный перевал" | "Ветреный хребет") => {
            s.tilt_x_milli = 26;
            s.tilt_z_milli = -22;
            s.fold_amp = 26;
        }
        _ => {}
    }
    debug_assert!(s.valid());
    s
}

/// Free-placement sandbox on any menu battlefield: preserves terrain/survey identity,
/// keeps enemies idle and battle endless, and opens the full unit catalogue immediately.
#[allow(dead_code)] // Used by blast binary; battle-atlas example shares this module.
pub fn prepare_sandbox(
    layout: RangeLayout,
    field: Option<&Field>,
    swap: bool,
    stock: [u64; 2],
) -> Result<RangeLayout, String> {
    let mut layout = prepare(layout, field, swap, stock)?;
    layout.endless_battle = true;
    layout.idle_enemies = true;
    // Track construction draws from the side store, not the commander tank.
    // Budget one 100 m surface lane at the normal quote. apply_ready funds
    // this shared store once, through the same ledger as authored scenarios.
    if let (Some(bank), Some(ready)) = (
        layout.economy.as_ref().and_then(|e| e.bank),
        layout.ready.as_mut(),
    ) {
        let quote = modding::rail::RailTuning::stock_ref().track_cost_iu_per_lane_cell;
        ready.store = quote.saturating_mul(1_000).min(bank.base_store);
    }
    Ok(layout)
}

#[test]
fn rail_sandbox_starts_with_a_capped_store_without_changing_battles_or_commander_tanks() {
    let field = &FIELDS[0];
    let raw = field.layout().unwrap();
    let stock = [12_000_000, 9_000_000];
    let mut battle = prepare(raw.clone(), Some(field), false, stock).unwrap();
    let sandbox = prepare_sandbox(raw, Some(field), false, stock).unwrap();
    let ready = sandbox.ready.as_ref().unwrap();
    let cap = sandbox.economy.as_ref().unwrap().bank.unwrap().base_store;
    assert!(ready.store > 0 && ready.store <= cap);
    assert_eq!(ready.commander_stock, stock[0]);
    assert_eq!(ready.enemy_commander_stock, Some(stock[1]));
    assert_eq!(battle.ready.as_ref().unwrap().store, 0);
    battle.endless_battle = true;
    battle.idle_enemies = true;
    battle.ready.as_mut().unwrap().store = ready.store;
    assert!(battle == sandbox);
}
