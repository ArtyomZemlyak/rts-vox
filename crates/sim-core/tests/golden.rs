//! Golden-хеш эталонного сценария — **тестом, а не глазами**.
//!
//! `docs/03-determinism.md` объявляет golden-хеш центральной проверкой
//! проекта: «изменение любого из перечисленного ломает golden-файлы».
//! Эталонный сценарий — бой на полигоне (ADR-662): тот же прогон,
//! что печатает `sim-cli --ticks 600 --dump-hash` с тем же каталогом, и то же число,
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
// ADR-898..899: body column/cavity buoyancy, occluded full-donor water transfer,
// intra-brick 6-connected basins, impact pore moisture, trajectory sheet quench,
// bounded melt drain (87), snapshot modes/packs (88), exact voxel LOS + spatial
// tactical filtering, Diagonal rim unwedge, chained NavHead probe, and biped
// moving_steering corner handoff.
// ADR-900: locality-bounded multi_traffic inside step_neighbor_region (max_rim_evals
// 36, bounded allow_continuation, unconditional local_rubble), paged Probe::window
// above 512x512, bare-tile bitmask fast path in walking_ml::sample_terrain_probe,
// bounded flat_hull_detour span/pose budget, search_slice_limit 48 for Commander/RazlomT3,
// deferred orders_retarget coarse guard, and LOS ridge scan guard. All 600 intermediate
// states agree on workers 1/2/4/8; combat-load assertions stay.
// ADR-902: dead-wreck clearance and collapsed walker hulk height in Obstacle::of_unit /
// overlaps_obstacle, symmetric Spider footprint [56, 56], multi-leg StartCorridor / Entry
// recovery and 8-leg max_rim_evals 28, SPIDER_SEARCH_SLICE 96 + stale blocked prefix
// restart (>= 48 ticks), cached target aim geometry + double-buffered gas_pools, and
// multiped head-on passing yaw/warning coordination + NavHead pass_break sign alignment.
// ADR-904: tight occupied part bounds in UnitVoxels/HitFrames, 4096-cell part-clamped
// voxel contact for forest fragments and merged piles, open-undercarriage walker
// non-eviction, solid-ground-gated bulldoze impulse, and zero explosive launch on
// mechanically crushed vegetation.
// ADR-905: tracked building-bypass and anti-recollision invariants (concrete-pad pose
// proof in flat_hull_detour, suppressed dead-end frontier prefixes near stationary
// blockers or post-escape, chord-checked provisional hold, hull-clear rolling_correction,
// preserved escape attempt count until waypoint arrival, symmetric plan_margin in
// hunt_pose_clear, turn-radius local_goal guard, non-reversal orbit_passed, and
// zero-displacement tangent yaw oscillation guard).
// ADR-906: Crawler multi-trip borehole standoff (crawler_dig_standoff, crawler_store_standoff,
// select_crawler_bay, dig_approach/reclaim_approach haul return, recovering() re-queue guard,
// economic_face dock/borehole clearance, 32-slot thermal breach spill reserve), parallel-wall
// reverse unwedge prefix (wall_reverse_unwedge_prefix + continuous astern escape), flank-aware
// flat_hull_detour, stationary-only hunt_pose_clear margin, and Obstacle::has_goal final-slot
// rollout inside step_neighbor_region.
// ADR-907: every-tick 20 Hz ballistic gravity integration for airborne molten droplets (including
// the solidification tick), restricting melt_moves_per_tick / divisor throttling strictly to
// landed downhill viscous creep, preserving downward velocity along vertical liquid contacts,
// excluding liquid droplets from debris_wake bulldozing, and inheriting exact Motion::velocity()
// in melt_unit_with_room / step_sections_in.
// ADR-908: non-omnidirectional walker (!omnidirectional_walk(), Strider/Spider) building-bypass
// and anti-recollision parity with tracked hulls: 8-step in_place_rotation_clear and first-leg
// OBB chord check in flat_hull_detour/try_unwedge_start_inner/try_direct_entry, stationary-blocker
// initial-chord guard on prefer_global_coarse and corridor_fallback with 384-unit corridor_bypass_goal,
// velocity/diagonal-scaled escape_left + astern escape continuation + preserved escape counter
// until waypoint arrival, suppressed post-escape Hunt prefix_route(), and rejected zero-displacement
// tangent yaw oscillation. All 600 intermediate states agree on workers 1/2/4/8; wire format is
// unchanged.
// ADR-909: Variant B physical foot support and clearance-gated hull collision for all large
// destroyed/detached structures without polluting Rubble.0 terrain floor: Rubble.5 Structures
// (SupportRef kind 3, cached by dent-free (id, content, pose) via Arc with in-place dense
// column-bar splatting, 131_072/tick budget, and optional snapshot envelope 90) exposes exact
// world column bounds for dead unit/building hulls, detached Chunk sections (f.chunk.is_some()),
// and unbaked collapsed Body slabs to Probe::support_sample_at/cell (commutative merge, archway
// gap), Probe::foot_floor_cell, Structures::touches posture checks, and leg_supports plateau
// clamps; Obstacle::of_unit computes memoized actual remaining voxel height for all dead hulls
// (preserving dead walker footprints, keeping full blocking-ruin footprints, and gating crossing
// by per-chassis step/straddle caps), and tracked_step_height-derived debris obstacles/bounds
// cover orders, battle, haul, economy, production, and traffic. All 600 intermediate states
// agree on workers 1/2/4/8.
// ADR-911: classical Rules was the temporary runtime default (`0x46bf_3c2f_92aa_0c5c`).
// ADR-912: Salvo Hybrid v18 (`data/battle-ai-ml.ron`, `SALVO_HYBRID_VERSION = 18`) replaces
// ADR-911 as the runtime tactical default (`Controller::default_ml() -> stock_ml()`), with
// 3D muzzle-to-torso LOS (`terrain_los_endpoints`), exact `ADR-040` standing-shield dome
// trajectory interception (`shot_crosses_standing_shield`), shared per-tick `UnitTacticalMeta`,
// pre-contact `TargetHead` flanking/salvo scoring, and anchored close-contact hybrid overrides
// (`0xbc9f_d46a_9485_cf01` / `0x3ff1_d9b3_9fcc_e75c` after P0-A..P2-B.1 bit-exact engine work).
// ADR-913 & ADR-914: bounded autonomous AI-battle ceilings (`data/range-battle.ron`), zero-pop
// wave frontier guard, `resume_ground` subcell/work accounting, tick-rotated `RazlomT3` service,
// capped autonomous pool pressure relief (`autonomous_pool_caps`), and deterministic re-baking
// of settled natural mineral debris back into `World` terrain via `Ledger::unreveal_ground`
// (`0x57fd_c3c9_4f21_0b3b`).
// ADR-916: `Edit::pulverize_if` (`0xfffa_0000`) & two-phase CAS world-deposit reconciliation for
// `melt` and `rebake`, `says` CAS accounting guard, `PlanningGate` + dead-unit navigation purge +
// `Shape::passability_key()` + `finish_factory_launches` pre-snapshot ordering + Commander leg
// repair unbuckling, separated `UnitBody::edit_rev` / `RangeUnit::geom_rev` vs `seg_frames`, and
// mid-fight `save/load` parity (`set_grade_slack`, `World::refresh_dirty_floor_tiles`,
// `Structures::changes` into `changed`, `Motion::sync_emergency_swing`, unconditional envelope 90
// when `Structures` is non-empty). All 600 intermediate states agree on workers 1/2/4/8 and across
// 300+300 mid-battle snapshot roundtrip; combat-load assertions stay.
// ADR-918: parked-ground wave hibernation (`WaveHibernation` / envelope `92`, skipping Rayon
// frontier + contact scans and serial `step_with_room_observed` when all pending wave cells are
// parked at `claim_room == 0` under unchanged domain `World`/claim digests and unit bounds),
// residue-bucketed `SuspectBuckets` (`id % period`, `O(due)`) + sleeping parked-history gating in
// `prepare_debris_phase`, persistent round-robin `rebake_cursor_id` with `rebake_batch_hysteresis`
// (`2048`) and preserved `rubble_fresh`, persistent single-wrap `felling_cursor` with universal
// `non_pulverizing_hull_reserve` across felling/collapse/melt, and `Foot::recover_to` swing
// readiness reset (`0x01e6_f434_77bf_c530`, bit-exact on workers 1/2/4/8 and 300+300 save/load).
// ADR-919: autonomous-battle canopy foliage pulverization (`canopy_pulverize_materials: [4]` in
// `data/range-battle.ron`, active strictly under `battle_mode && autonomous && phase != Setup` and
// cleared immediately on manual takeover) routes detached `Mat 4` foliage across `Matter::ground`,
// `ground_or_pulverize_scaled`, `felling_phase_with_dust`, `collapse_crumble`, and `collapse_plate`
// (with `!w.has_pending_dig` dedup in `plate::fracture_iter`) to `Edit::pulverize_if` ->
// `Sink::Pulverised`, preserving cohesive `Mat 5` timber trunks and manual/fixture physical tests
// (`0xc68d_4a2c_17f0_3561`, bit-exact on workers 1/2/4/8 and 300+300 save/load).
// Live INT8 DamageRouteHead (`24 -> 16 -> 4` SCReLU in `data/walking-ml.ron` with
// `DamageOpeningDetour` / optional snapshot envelope `93`), heavy Spider suspension & cadence
// (`data/spider.ron`, `data/walking-terrain.ron`), inelastic dead-walker collapse with own-wreck
// probe exclusion, severed `Mat 5` trunk crumble on pulverized battle canopies, smoothed
// `burst_rebake` hysteresis, transfer-scoped `Body::awaiting_removal`, non-flooding `extra_dust`
// canopy contacts, and reserve-aware autonomous pool pressure relief (`0x5030_ec78_df5d_00eb`,
// bit-exact across all 600 ticks on workers 1/2/4/8 and mid-fight save/load).
// Post-explosion tree destruction loop & laser thermal/debris buffer fixes: dedicated
// `pending_transfer_digs` + 6-connected cohesive sub-island splitting and retained-floor /
// cycle-fusion handling in `CollapseLayer`, tall-pine (`<= 384` cells, `< 6x6` footprint) severed
// trunk crumble, atomic `crumb_room`-budgeted `plate::fracture_iter_budgeted` weak-support crush,
// `Heat` pending-dig burnout dedup with exact molten snapshot retention and thermally-active
// conduction/burn receiver filtering (preventing inert underground soil floods), bounded detached
// molten droplet superheat, `Thermals` scaled `work_limit` & dead-wreck pressure shedding,
// autonomous settled overflow weathering, and non-FIRE `release_nuclear_crowns`
// (`0x2181_277d_d62d_7060`, bit-exact across all 600 ticks on workers 1/2/4/8 and 300+300 save/load).
// Authored physical assembly joints (`linked_parts` default on stock rigs, thresholded pin retention,
// conserved blast impulse release envelopes `95`, bounded section-on-chip wake/push in `COMPACT_WAKE`,
// and rigid-axle floor support clamping) intentionally change post-impact detachment and motion
// (`0x0398_3231_6a49_1022`, bit-exact across all 600 ticks on workers 1/2/4/8 and 300+300 save/load).
// Shared compact/dense section-on-chip push (B1), removal of the 512-cell section-push skip (B8),
// parked resting-chip wake fix (`working_room > 0`), and rigid-axle slope plane alignment (M1)
// (`0xc17c_4c73_4a67_e869`, bit-exact across all 600 ticks on workers 1/2/4/8 and 300+300 save/load).
// Multi-leg gait/IK & deep-bore integration (`bf77334b`) plus sequential `segment_proofs` eviction,
// 35-unit tactical/economic AI parity, and cell-volume-scaled stream body fracture budgets
// (`0xb31c_7212_905b_da17`, bit-exact across all 600 ticks on workers 1/2/4/8 and 300+300 save/load).
// Local detours can take a single checked corner. On the classic map,
// tank 14 now aims at [3383, 2536] on tick 1 instead of [3383, 2423].
// ADR-933 changes external impulse response. Body catalogues differ even
// at tick zero. Subsequent combat firing/fire-lane fixes (f4ab48f0 discrete
// commander energy cycle; d7780149/8e343b9f/67314220/a65c771a/8aecd0c9/2722533b
// direct fire-lane, friendly-fire and launch-corridor guards) intentionally
// update the 600-tick battle outcome from 6e359b498a9daacd / c89631df5e7191d4
// to 435c4b0f7c02eb15 (Classic) and c2341fb166a73cfc (Foundry). Both keep
// the full 1/2/4/8 worker matrix and 300+300 snapshot replay below.
#[cfg(not(feature = "foundry"))]
const GOLDEN_600: u64 = 0x435c_4b0f_7c02_eb15;
#[cfg(feature = "foundry")]
// The interim 62bb_5345_7170_b9b2 run used stale planner scratch.
// Restoring tick 93 used to change Strider 19's first corner at tick 94.
// ADR-937 uses the persisted blockage state in both paths.
const GOLDEN_600: u64 = 0xc234_1fb1_66a7_3cfc;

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
        let mut snap_300 = None;
        for tick in 0..600 {
            sim.step();
            let hash = sim.state_hash();
            if workers == 1 {
                reference_hashes.push(hash);
                if tick == 299 {
                    snap_300 = Some(sim.snapshot());
                }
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
        if let Some(bytes) = snap_300 {
            let mut restored =
                BlastRange::restore(sim.config, &bytes).expect("tick-300 golden snapshot restore");
            restored.set_physics_workers(1);
            restored.set_navigation_workers(1);
            assert_eq!(restored.state_hash(), reference_hashes[299]);
            for tick in 300..600 {
                restored.step();
                assert_eq!(
                    restored.state_hash(),
                    reference_hashes[tick],
                    "golden 300+300 restore tick{}",
                    tick + 1
                );
            }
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

#[cfg(feature = "foundry")]
#[test]
fn foundry_mid_battle_snapshot_restores_across_coarse_searches() {
    let mut sim = reference();
    sim.set_physics_workers(2);
    sim.set_navigation_workers(2);
    let mut replay_94 = None;
    for tick in 1..=300 {
        sim.step();
        if let Some(expected) = replay_94.take() {
            assert_eq!(tick, 94);
            assert_eq!(sim.state_hash(), expected, "deferred walker recovery at tick 94");
        }
        if matches!(tick, 93 | 219 | 300) {
            let bytes = sim.snapshot();
            let mut last_sec = ("", 0usize, None);
            let restored = BlastRange::restore_observed(sim.config, &bytes, |sec, off, idx| {
                last_sec = (sec, off, idx);
            });
            let mut restored = restored.unwrap_or_else(|| {
                let unit_info = last_sec.2.and_then(|uid| sim.units.get(uid).map(|u| (uid, u))).map(|(uid, u)| {
                    let m = &u.motion;
                    format!(
                        "id={uid} kind={:?} alive={} pos={:?} vel={:?} speed={} descend={} up={:?} load={:?} rec={:?} dest={:?} partial={} cursor={} path_len={} route_len={} wp={} rigs={} feet={} searching={} coarse={:?}",
                        u.kind, u.status.alive, m.pos, m.drive.vel, m.speed, m.chassis.descend, m.hull.up, m.hull.load, m.recovery_state(), m.destination, m.partial_path, m.cursor, m.path.len(), m.route.len(), m.waypoint, m.rigs().len(), m.feet.len(), m.searching(), m.coarse_waited()
                    )
                });
                panic!(
                    "foundry snapshot restore failed at tick {tick} last_sec={last_sec:?} unit={unit_info:?}"
                );
            });
            restored.set_physics_workers(2);
            restored.set_navigation_workers(2);
            assert_eq!(restored.state_hash(), sim.state_hash(), "hash mismatch at tick {tick}");
            if tick == 93 {
                restored.step();
                replay_94 = Some(restored.state_hash());
            }
            if tick == 300 {
                for extra in 1..=10 {
                    sim.step();
                    restored.step();
                    assert_eq!(
                        restored.state_hash(),
                        sim.state_hash(),
                        "post-restore divergence at tick {}",
                        tick + extra
                    );
                }
            }
        }
    }
}
