//! Golden-хеш эталонного сценария — **тестом, а не глазами**.
//!
//! `docs/03-determinism.md` объявляет golden-хеш центральной проверкой
//! проекта: «изменение любого из перечисленного ломает golden-файлы».
//! Эталонный сценарий — бой на полигоне (ADR-662): тот же прогон,
//! что печатает `sim-cli --ticks 600 --dump-hash`, и то же число,
//! что записано в `docs/11-roadmap.md`.
//!
//! **Числа здесь и в каноне обязаны совпадать.** Если этот тест упал,
//! а изменение симуляции было намеренным, — новый хеш записывается
//! и сюда, и в `docs/11-roadmap.md`, одним коммитом. Если изменение
//! не было намеренным, тест только что нашёл десинк.
//!
//! Хеш — свёртка снимка состояния целиком, рельеф полигона входит
//! в него вместе с юнитами, обломками и волнами: отдельного слепка
//! мира, как у прежнего ядра (ADR-217), не нужно.

use modding::explosion::ExplosionConfig;
use modding::range::RangeLayout;
use modding::range_skirmish::WorldBattle;
use sim_core::blast::battle::Weapon;
use sim_core::blast::BlastRange;

/// Хеш шестисотого тика эталонного боя.
// ADR-688: непринятые контактные срезы растений сохраняются после ухода
// корпуса и продолжаются при появлении места. Windows 1/4/8 — analysis/254.
// ADR-691: начала детальных поисков на месте ограничены бюджетом тика
// (сверх него поиск ставится без работы), плотная сетка дальнего поиска оплачивается,
// корпус без коридора старта ведётся к узлу-входу. Снято на Linux
// (1/4/8 потоков физики одинаково), analysis/261.
// ADR-690 поверх ADR-691: грунт/дёрн/дорога требуют вчетверо больше
// fracture-энергии. Баланс намеренно меняет бой; точный кэш цены сам
// по себе состояния не меняет. Свежий Windows CLI, analysis/262.
// ADR-697: квоты быстрых взрывов намеренно меняют межтиковый темп
// разрушения. Windows 1/4/8 — analysis/268, формат снимка прежний.
// ADR-718: contact capture survives a full claim queue; blocked felling
// records no longer prevent bounded cleanup of later stale entries.
// ADR-719: spider elevation solves the fixed mount and barrel offset,
// removing feedback from the previous pitched muzzle. Windows CLI 1/4/8.
// ADR-721: buried destructible concrete foundations and rigid support
// of stationary buildings intentionally change terrain and combat.
// ADR-722: T3 siege guns and cleared pads are appended to both armies.
// ADR-723: rounded terrain, trench routes and the industrial district change
// the authored map; Windows headless 1/4/8 agree (analysis/298).
// ADR-724: snapshot-based following changes accepted motion; Windows
// headless 1/4/8 agree (analysis/299). Wire format is unchanged.
// ADR-725: doubled Strider speed; Windows physics 1/4/8 agree (analysis/300).
// ADR-726: shared attack-distance balance and centre-based admission;
// Windows physics 1/4/8 agree (analysis/301).
// ADR-739/740: stronger T3 charge and growing physical radius; physics 1/4/8 agree (analysis/313).
// ADR-754/755: corrected diagonal support patches and Strider speed 84;
// Windows physics 1/4/8 agree (analysis/338).
// ADR-758: doubled T3 siege reach and matching acquisition radius;
// Windows physics 1/4/8 agree. Prior ADR-756 hash: 01f7e33e10af3d47.
// ADR-792: 20 Hz, coarser conserved debris groups and normalized stream time.
// All 600 Windows CLI hashes agree on physics 1/4 (analysis/376).
// ADR-800: larger connected body panels; terrain chip splitting is unchanged.
// Geometry policy changes intentionally; snapshot wire format is unchanged.
// ADR-813: progressive route prefixes and moving turns through crushable
// forest intentionally change movement. Physics 1/4/8 agree (analysis/398).
// ADR-815: tiered mechanical grades and physical-volume fracture prices.
// All 600 tick hashes agree on physics 1/4 (analysis/400).
// ADR-882: accepted walking/support work and physical body melt.
// Both worker counts retain the full authored battle and all load assertions.
// ADR-884: physical T3 barrel/trunnion and explicit geometry snapshot slots.
// ADR-885 preserves pending support-source events across cold restores.
// Integration627 transports the authored knee plane with its rest axis,
// credits an already raised recovery instead of adding the descent as lift,
// and withdraws unreachable support before publishing a failed stance fit.
// Physical poses/combat intentionally change. All600 intermediate states
// are compared on workers1/2/4/8; actual combat-load assertions stay.
// ADR-891..897: real_foot_supports, three-mode INT8 locomotion v5 (NavHead),
// continuum-fixes + submerged limb quenching, and tactical battle_ai_ml Hybrid.
// All 600 intermediate states agree on workers 1/2/4/8; combat-load assertions stay.
const GOLDEN_600: u64 = 0x51f8_3ce9_a2b1_f5ce;

/// Сценарий собирается **из тех же данных, что у игры**: `include_str!`
/// разворачивается на сборке, ввода-вывода в тесте нет, а литералы
/// здесь были бы вторым источником правды.
fn reference() -> BlastRange {
    let config = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
    let layout = RangeLayout::from_ron(include_str!("../../../data/range-km.ron")).unwrap();
    let preset = WorldBattle::from_ron(include_str!("../../../data/battle-world.ron")).unwrap();
    BlastRange::world_battle(config, layout, preset).unwrap()
}

/// **Эталонный бой даёт записанный хеш**, и прогон нагружает то, что
/// хеш объявляет покрытым (ADR-116): обе армии стреляют, юниты гибнут,
/// слой обрушения роняет рельеф, взрывные попадания есть, обломки летят. Хеш над
/// холостой фазой не закреплял бы ничего.
#[test]
fn the_reference_battle_hashes_what_was_recorded() {
    let mut previous = None;
    let mut reference_hashes = Vec::new();
    for workers in [1, 2, 4, 8] {
        let mut sim = reference();
        sim.set_physics_workers(workers);
        sim.set_navigation_workers(workers);
        let mut blast = false;
        for tick in 0..600 {
            sim.step();
            let hash = sim.state_hash();
            if workers == 1 {
                reference_hashes.push(hash);
            } else {
                assert_eq!(
                    hash,
                    reference_hashes[tick],
                    "reference worker{workers} tick{}",
                    tick + 1
                );
            }
            blast |= sim.battle.impacts.iter().any(|i| {
                matches!(
                    i.weapon,
                    Weapon::Blast
                        | Weapon::Canister
                        | Weapon::Siege
                        | Weapon::Energy
                        | Weapon::Annihilation
                )
            });
        }
        let fired = [true, false].map(|side| {
            (0..sim.units.len())
                .filter(|&id| sim.allied(id) == side)
                .map(|id| sim.battle.actors[id].fired)
                .sum::<u32>()
        });
        let dead = sim.units.iter().filter(|u| !u.status.alive).count();
        assert!(
            fired.iter().all(|&n| n > 0),
            "сторона не стреляла: {fired:?}"
        );
        assert!(dead > 0, "за 600 тиков боя никто не погиб");
        assert!(sim.collapsed_cells > 0, "слой обрушения не работал");
        assert!(blast, "ни одного взрывного попадания");
        assert!(!sim.matter.debris.fragments.is_empty(), "нет обломков");
        assert!(sim.matter.economy.ledger.balanced());
        // Маршруты боя строятся продолжением по тикам (ADR-680): работа
        // дальнего поиска входит в прогон, а не обходит его.
        assert!(sim.coarse_work > 0, "дальний поиск не работал");
        let hash = sim.state_hash();
        eprintln!("golden600 workers={workers} hash={hash:016x}");
        if let Some(prior) = previous {
            assert_eq!(hash, prior, "golden workers1/2/4/8");
        }
        previous = Some(hash);
    }
    assert_eq!(
        previous.unwrap(),
        GOLDEN_600,
        "intentional current reference hash"
    );
}
