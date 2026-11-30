# 731 — Deep Research: Walker Locomotion, Navigation & Coupled Motion Load (2026-11-27)

## 1. Empirical Baseline & The New Engine Bottleneck

Following the completion of Item #1 (`V3-Lite` GPU Fragment Instancer, `docs/analysis/728-fragment-rendering-deep-research-20261126.md`: `fragments_ms` `15.80 -> 4.87 ms`) and Item #2 Stage A (Incremental Rubble & Debris Spatial Indexing, `docs/analysis/730-debris-and-rubble-physics-deep-research-20261126.md`: `rubble` `16.14 -> 4.69 ms`, `debris` `25.43 -> 13.91 ms`), **`motion` and its directly coupled combat/order phases now consume ~58–62% of the entire `20 Hz` simulation tick**.

### 1.1 Post-Stage-A Telemetry (`out/performance/stage-a-verify-20261126/`)

1. **Native Battle (`native-world-95s/world-battle.analysis.md`, `1,201` traced steps, `8` physics / `8` navigation workers, `58.830 ms/step` core total):**
   - **`motion` total:** **`29.994 ms` mean** (`51.0%` of core tick), **`62.764 ms` p99**; in late combat (`80..95s`), `motion` climbs to **`41.84–50.94 ms/tick`** (exceeding the entire `50 ms` `20 Hz` real-time budget by itself).
   - **Coupled "near-motion" combat/order work (`battle_orders`):**
     - `orders_misc` (`range_battle.rs:2939–3854`): **`2.846 ms` mean** (`117,569` intervals) — dominated by target acquisition, `CachedTargetAim::eval` (`armour_cover_along_ray_bounded` 3D body-voxel ray-march on damaged targets), and `artillery::solve_moving` (`orders_pose` itself is only `0.102 ms` mean).
     - `orders_laser_query` + `orders_laser_halo` (`range_battle.rs:3628, 3808, 3864`): **`1.129 + 0.387 = 1.516 ms` mean** (combined `motion + orders` = **`34.5+ ms/tick` = `~58.7%` of core tick**).
2. **Headless `1,800`-Tick Battle (`playable-world.txt`, `64 -> 73` units, up to `444,453` fragments & `3,128,365` `felling_pending`):**
   - Across `1,800` ticks: `motion` = **`27.594 ms` mean**, **`52.020 ms` p95**, **`60.265 ms` p99**, **`66.821 ms` max**.
   - Peak combat window (`901..1200`): `tick` = `71.957 ms` mean -> **`motion` = `44.053 ms` mean (`61.2%` of tick)**: `route_us = 18,792` (**note:** in `bench_battle.rs:1023–1033`, `route_us` aggregates `motion_traffic + motion_coarse + motion_routes_ground`!), `felling_us = 14,654`, `commit_us = 10,240`, `contact_us = 49`.
   - Early engagement window (`301..600`): **`battle_orders_us` reaches `9.982 ms` mean** (`bench_battle.rs:118–142`, combining `orders_misc` + `orders_laser_*`; `4.803 ms` in `601..900`, `4.965 ms` in `1501..1800`).

### 1.2 Disjoint Sub-Phase Breakdown of `motion` (`native-world-95s`)

| Sub-Phase | Code Location | `95s` Mean, ms | `95s` p99 / Max, ms | Share of `motion` | Execution Mode Today | Actual Work Performed |
|---|---|---:|---:|---:|---|---|
| **`motion_commit`** | `blast.rs:9877–10023` | **9.855** | **21.142** p99 | **32.9%** | **1-thread serial** (`motion_order`) | `accept_local_hunt`, `"terrain_pose"` (`9144..11341`: steering, cold `Probe` checks, `refresh_footing`, `NavHead`, walker `support_window`), collision, `fit_stance_height` |
| **`motion_traffic`** | `blast.rs:9521–9639` | **9.032** | **24.663** p99 / **35.474** max | **30.1%** | **1-thread serial** (`0..units.len()`) | `terrain_changed_in_world` (`segment_still_passable` + `safe_segment_prefix`) + `traffic_hints` |
| **`motion_felling`** | `blast.rs:10131–10145`, `range_matter.rs:542` | **7.234** *(peak `14.654`)* | **21.533** p99 | **24.1%** | **1-thread serial** | `fell_with_room` + `step_felling_with_room` scanning up to `156,419` canopy cells/tick (`backlog / 20`) |
| **`motion_routes_ground`** | `blast.rs:9797–9861` | **2.171** | **5.125** p99 | **7.2%** | 8-thread `par_chunks_mut(1)` | `prepare_local_hunt_tasks` (`4,853.7 ms` incl., max job **`5.345 ms`**) + `prepare_ground` (`1,548.4 ms` incl.) |
| **`motion_coarse`** | `blast.rs:9647–9734`, `range_motion.rs:7166` | **1.166** | **4.771** p99 / **20.068** max | **3.9%** | **1-thread serial** (2 rounds) | Whole-map `coarse::Search` (`2,097,152` tile reads/tick across up to `15` concurrent searches) |
| **`motion_feet`** | `blast.rs:10024–10042` | **0.429** | **0.859** p99 | **1.4%** | 8-thread `par_iter_mut` | Deferred `finish_feet` + articulated `update_pose` (`1,570.6 ms` incl. across `87,673` jobs) |
| **`motion_contacts`** | `blast.rs:10043–10128` | **0.106** | **2.874** p99 | **0.4%** | 1-thread serial | Pairwise shove transfer & `contact_damage` |

### 1.3 The Dual Core Paradoxes

1. **The Serial Bottleneck Paradox (`91.3%` Single-Threaded):** Out of `29.994 ms` of `motion` in `native-world-95s`, **`27.393 ms` (`91.3%`) executes strictly on 1 CPU core** (`motion_commit` + `motion_traffic` + `motion_felling` + `motion_coarse` + `motion_contacts`), leaving `7` of `8` `navigation_pool` worker threads completely idle.
2. **The Concentration Paradox (`6–8` Walkers = `70%` of `motion_commit`):** Cross-referencing `playable-world.txt:23–25, 35–37, 47–49, 59–61, 71–73, 83–85` against `data/battle-world.ron:7–71` proves that **every single top consumer in `motion_commit` is a 4-legged `Strider` (`id=5, 18, 19, 20, 21, 42, 43, 44`) or 8-legged `Spider` (`id=22, 23, 46, 47`)**:
   - In `901..1200`, `motion_terrain_window` reports `pose_collision_crush_rest_us = [7024, 36, 55, 1]`: **`98.7%` (`7.024 ms`) sits inside `"terrain_pose"` (`range_motion.rs:9144–11341`), whereas post-11341 `"terrain_collision"` (which includes hull collision + `'lip` feelers!) costs only `24–58 us` total across all units, and vegetation crush costs `55 us`!**
   - Just **four individual walkers** (`id=18` `Strider`: `1,683 us/tick`, `id=19` `Strider`: `1,340 us/tick`, `id=43` `Strider`: `1,183 us/tick`, `id=47` `Spider`: `982 us/tick`) burn **`5.19 ms/tick` (`>10%` of the entire `20 Hz` frame budget) on 1 thread**!

---

## 2. Seven Exact Root Causes in Source Code (Adversarially Audited)

### 2.1 RC-1: `refresh_footing` Cache Sabotage & `19` Cold `Probe::with_yield` Call Sites Inside `"terrain_pose"`
- **Locations:** `crates/sim-core/src/range_motion.rs:4552–4580, 6898, 7278, 7400, 8949, 9371, 10244, 10257–10297, 12095`; `crates/sim-core/src/range_steering.rs:693`.
- **Mechanism:**
  1. During parallel `motion_routes_ground` (`blast.rs:9849`), `Motion::prepare_ground` (`range_motion.rs:8949`) extracts the walker's persistent column cache via `std::mem::take(&mut self.terrain_columns)` into `PreparedGround.probe`, leaving `self.terrain_columns` **empty (`Columns::default()`)**.
  2. During serial `motion_commit`, `step_observed_ground` calls `self.refresh_footing(w, rubble, b, Some(changed))` at **line `10244` — thirteen lines BEFORE `let (mut ground, current) = match prepared` (`line 10257`)**! Because `self.terrain_columns` is empty, `refresh_footing` (`line 4552`) builds a **cold `Probe::for_local`**, scans world/rubble columns under dirty soles, and stores them into `self.terrain_columns` (`line 4580`), only for `line 12095` (`self.terrain_columns = ground.take_columns()`) to **overwrite and discard** `refresh_footing`'s pages with `p.probe`'s pages! (Downstream `fit_stance_height:4598` and `step_feet:3048` do properly preserve `self.terrain_columns` via `Probe::for_search`, which shares the exact same `Columns` representation as `Probe::for_local`, `crates/nav/src/vehicle.rs:982–990`.)
  3. Furthermore, `"terrain_pose"` (`lines 9144..11341`) spans **2,197 lines** containing **multiple hot-path cold `Probe::with_yield` (`Columns::default()`) allocations** that bypass `self.terrain_columns` completely: `moving_steering` (`range_steering.rs:693`), `passing_way_clear` (`range_motion.rs:6898`, called at `9490–9666, 9870, 10623`), `try_unwedge_start_inner` (`7400`, called via `try_unwedge_start_avoiding` at `10056, 10132`), `try_direct_entry` (`7278`), and `step_observed_ground:9371`.

### 2.2 RC-2: Combinatorial Walker Support-Window & Multi-Horizon Braking Cascade (`"terrain_pose"` = `5.4–7.0 ms` Serial)
- **Locations:** `crates/sim-core/src/range_motion.rs:3809–4223, 10688–11314`; `crates/sim-core/src/gait.rs:2213–3220`.
- **Mechanism:**
  1. When a walker (`Strider` / `Spider`) steps onto cratered rock, rubble slag, or narrow multi-unit approaches (`multi_traffic = true`, `range_motion.rs:10728–10740`), `max_rim_evals` jumps from `20` to **`72`** and `allow_continuation` jumps from `5..10` to **`20` trials** (`line 10773`).
  2. Once nominal `fits(next, delta, true)` (`line 10791`) rejects, a single walker evaluates up to **`15–30+` candidate trials** on 1 thread (`SHARES` `nom_cap` ladder `11007`, `actual_cap` `11017`, `fallbacks` `11046`, `veer_trials` `±14°/±28°` `11103`, 4-step binary speed refinement `11122`, and 4-step `pacing` `11181`).
  3. Each `walking_motion_fits` call (`line 3809`) runs `advance_walking_feet_heel_guard` + `braking_support_window(..., brake_linear: true)` (`line 3909`, up to `40` simulated future ticks at `line 4027`). When `allow_continuation` is active and `brake_linear: true` rejects (`line 3915`), it runs a **second** `24`-step `braking_support_window(..., brake_linear: false)` (`line 4029`), which upon `ready` (`line 4189`) chains recursively into a **third** `40`-step `braking_support_window(..., brake_linear: true)` (`line 4192`) — **up to `64` multi-leg stance/frame/sole physics ticks per trial**!
  4. Across those `64 ticks × 20 trials`, `walking_ride_preview` (`lines 3970–3999, 4057`) invokes `support_floors` up to **`2,560` times per walker per tick** (twice per future step with lookahead), even when multiple trials share `(pos, head)` trajectory prefixes or converge to identical low-speed poses!
  5. Inside rejected footholds, `eval_rim_alternative` (`gait.rs:2805`) scores up to `48` candidate contacts (`score_foothold_candidate` — `manipulability_cost` on `Strider` since `quad_motor_weight_milli == 0` and `width >= 6`, plus full INT8 `FootholdHead` + `MotorHead` + `NavHead` on `Spider` — followed by `contact_with_flat` + 9-probe `support_count` surface sampling), and recomputes `Sole` probe extents (`min`, `max`, `width`, `sole_depth`) dynamically on every call. `fit_stance_height` (`line 4608`) also heap-clones `self.feet.clone()` every tick.

### 2.3 RC-3: Serial `motion_traffic` (`9.03 ms` Mean / `24.66 ms` p99 / `35.47 ms` Max) & Cold-Probe Full-Segment Re-Sweeps
- **Locations:** `crates/sim-core/src/blast.rs:9588–9639`; `crates/sim-core/src/range_motion.rs:8281–8435, 8454–8624`.
- **Mechanism:**
  1. Both `terrain_changed_in_world` (`blast.rs:9589–9599`) and `traffic_hints` (`blast.rs:9625–9638`) iterate **serially on 1 thread**, despite reading strictly shared immutable references (`&self.world`, `&self.rubble`, `&changed`, `&traffic`, `&traffic_index`) and mutating only disjoint `u.motion` / `traffic_hints[id]` elements.
  2. In active combat, `changed` (`nav::vehicle::Changed`) is non-empty on ~99.8% of ticks near the central quarry where most unit routes (`self.path`) converge.
  3. While tracked hulls (`self.rigs.is_empty()`) exit in `O(1)` when `changed.touches_segment` hits (`range_motion.rs:8575`), **walkers (`!self.rigs.is_empty()`, `lines 8561–8574`) call `self.segment_still_passable(...)`** on every touched segment:
     - `segment_still_passable` (`lines 8295–8345`) runs `corridor_segment_clear` across the entire chord `seg_from -> seg_to` (`300–1,200` world units), constructs a **brand-new cold `Probe::with_yield` (`Columns::default()`)** at `line 8316`, and evaluates `pose_crush_flag(pt, head, shape)` every `4` world units (`100–300` full hull poses!) — **including all clean sub-intervals hundreds of metres away from `changed`**.
     - On future segments (`seg_idx > self.cursor`, where `seg_from`, `seg_to`, and `pose_head` are invariant across ticks!), nothing is memoized when `segment_still_passable` returns `true`: the next tick's nearby explosion triggers the exact same full-chord cold re-sweep again.
     - When `seg_idx == self.cursor` returns `false`, `line 8599` calls `self.safe_segment_prefix(...)` (`line 8347`), constructing **a second cold `Probe::with_yield`** (`line 8364`) and **re-evaluating `step = 0..=steps` `pose_crush_flag` a second time**!

### 2.4 RC-4: `motion_felling` (`7.23 ms` Mean in `95s`, `14.65 ms` Mean in `901..1200`) — `3.13M` Queued Canopy Voxels + `backlog / 20` Zero-Room Spin
- **Locations:** `crates/sim-core/src/blast.rs:10138–10145`; `crates/sim-core/src/range_matter.rs:691–863`; `crates/sim-core/src/range_felling_front.rs:25–124`.
- **Mechanism:**
  1. `blast.rs:10138–10145` overrides `felling.cells_per_tick` in autonomous battles to `felling_pending.div_ceil(20)`. At `felling_pending = 3,128,365`, `felling.cells_per_tick` balloons to **`156,419` cells every tick** — violating the bounded per-tick ceiling rule (`CLAUDE.md:91–97`, `ADR-114`, `ADR-116`).
  2. Simultaneously, `routine_fragment_room()` is **`0`** (`fragment_records` = `273k–444k`), and `data/range-navigation.ron` configures wood/foliage felling as physical fragments (`!has_yielding_dust`).
  3. In `step_felling_with_room` (`range_matter.rs:707–845`), `mark_verified` (`line 835`) is gated on `w.chunk_of(...).is_some_and(|ci| w.chunk_fresh(ci))`! In **every battle-damaged chunk** (`!w.chunk_fresh(ci)` — permanently `false` after the first explosion/cut in that chunk!), `is_verified` is **never set**, so 1 CPU core spins through **`156,419` frontier entries every tick**, probing `w.on_frame`, `self.debris.claimed(q)`, `w.material_cached`, and `self.debris.can_claim_without_room(...)` while admitting almost zero fragments!

### 2.5 RC-5: Serial `motion_coarse` (`1.17 ms` Mean / `20.07 ms` Max in `95s`)
- **Locations:** `crates/sim-core/src/blast.rs:9647–9734`; `crates/sim-core/src/range_motion.rs:7166–7259`.
- **Mechanism:**
  - `coarse_work_per_tick = 2,097,152` and `coarse_work_per_search = 262,144` (`max_in_flight = 15`).
  - In Round `0` (`blast.rs:9668–9732`), up to `8` queued searches run `walk_coarse` + `smooth_coarse_path` **strictly serially on 1 thread**, even though `walk_coarse` and `smooth_coarse_path` read only `&self.world`, `&self.rubble`, and `&changed` (`ADR-680`), with sequential coupling confined strictly to `hand_over` (`start_left`, `ADR-691`) and leftover budget rollover.

### 2.6 RC-6: `motion_routes_ground` Barrier Stragglers (`5.35 ms` Max Job) & Disabled `LiveHulls` (`< 128` Threshold + Two Latent Guard Bugs)
- **Locations:** `crates/sim-core/src/blast.rs:9805–9858, 9894–9902`; `crates/sim-core/src/range_motion.rs:2462–2492, 9061, 9091, 10056, 10132, 12039`.
- **Mechanism:**
  1. `self.units.par_chunks_mut(1)` mixes `65+` trivial `20 us` `prepare_ground` tasks with `3–6` heavy `1.2–5.35 ms` `prepare_local_hunt_tasks` (`local_advance`) tasks, stalling 7 threads at `.unzip()`.
  2. `blast.rs:9894` hardcodes `positions.len() < 128` to disable `LiveHulls` spatial culling (`world-battle` has `64–73` units). Crucially, adversarial code audit revealed **two latent bugs in `range_motion.rs`** that were hidden only because `positions.len() < 128` kept `LiveHulls` off in `world-battle`:
     - `lines 9061, 9091`: `!others.is_empty()` tests "is this a multi-unit scenario?", NOT "is a neighbor inside `step_neighbor_region`?" — with `LiveHulls` active, an isolated walker gets `others = &[]` and silently skips resetting `escape`/`blocked`/`needs_recovery` (`9079`) and clamping `next_plan` (`9094`)!
     - `lines 10056, 10132, 12039`: `try_unwedge_start_avoiding` runs without `self.may_start` and probes diagonals `(±100, ±100)` (`100 + own.half_sum + 2` reach), exceeding `step_neighbor_region`'s `68 + own.half_sum` bound by `32` world units!

### 2.7 RC-7: Coupled "Около-Мошен" `orders_misc` (`1.93–2.85 ms` Mean) & `orders_laser_query` (`1.13–1.38 ms` Mean)
- **Locations:** `crates/sim-core/src/range_battle.rs:1400–1521, 2977, 3119–3203, 3628–3870`.
- **Mechanism:**
  - Inside `battle_orders` (`1` thread serial), `orders_misc` spends `1.93–2.85 ms/tick` running `choose_target` (`3119`), `CachedTargetAim::build` (`2977` discards `cached_target_aims` every tick!) + per-shooter `CachedTargetAim::eval(u, Some(eye))` (`1464`, executing 3D `armour_cover_along_ray_bounded` voxel ray-marches for every shooter aiming at a damaged target!), and `artillery::solve_moving` (`3194`) — all of which are pure read-only queries over `&self.units` and `&self.world`!

---

## 3. Hard Engine Invariants (`CLAUDE.md`, `docs/13-gpu.md`, `ADR-080`, `ADR-092`, `ADR-680`, `ADR-691`, `ADR-866`)

Every candidate architecture must strictly obey:
1. **Strict Fixed-Point, Safe Rust & Order-Invariant Determinism (`CLAUDE.md:27–70`, `sim-core/lib.rs:11`, `modding/lib.rs:13`):** Zero `f32`/`f64`, `#![forbid(unsafe_code)]` in `sim-core` and `modding`, zero `HashMap`/`HashSet` iteration, bit-identical results across `1, 2, 4, 8` worker threads.
2. **Spatial Commit Order (`blast.rs:9536–9540, 9790–9793`):** Accepted unit positions commit in `(pos.x, pos.z, id)` order; any parallel speculation MUST validate its exact neighbor read-set against live `positions` in `motion_order` and remap local `others` contact indices (`take_contact()`) back to canonical unit slots.
3. **Same-Tick World & Collision Visibility (`CLAUDE.md:79–89`, `docs/13-gpu.md:134–136`):** Passability, terrain holes, rock connectivity, rubble support, and body collisions MUST observe edits on the **same tick**.
4. **Data-Driven Ceilings (`CLAUDE.md:91–98, 115–117`, `ADR-114`, `ADR-116`):** Dense queues must enforce bounded per-tick caps in `data/*.ron`.
5. **Exact Matter Conservation & Snapshot Equivalence (`CLAUDE.md:73`, `ADR-426`):** `sunk_total() == 0`; transient memos (`Columns`, `SegmentProofCache`, `chunk_epoch`, `cached_target_aims`) must clear/resync on `load()`/`reset()` and yield bit-identical trajectories across mid-battle save/restore.

---

## 4. Multi-Angle Architectural Variants (Hardened After Adversarial Audit `#219`)

### Variant V1 — Speculative Data-Parallel Locomotion Pipeline (`100%` Bit-Identical to `GOLDEN_600`)

**Core Angle:** Eliminate the `91.3%` single-thread bottleneck by parallelizing `motion_traffic`, Round-0 `motion_coarse`, `orders_misc` read-only prepass, and unobstructed walker `step_observed_ground` on the 8-worker `navigation_pool`.

1. **Parallel `motion_traffic` with Per-Worker Scratch `Columns` (`blast.rs:9588–9639`):**
   - Parallelize `terrain_changed_in_world` across `self.units.par_iter_mut()`, giving each Rayon worker a transient `Columns` cache (so long route sweeps reuse terrain columns across nearby segments without evicting the walker's local foot `self.terrain_columns`!).
   - Parallelize `traffic_hints` (`par_chunks_mut`) over immutable `&traffic` and `&traffic_index`.
2. **Speculative Parallel Walker Step (`PreparedWalkerStep`) + Dynamic `AtomicUsize` Job Queue:**
   - Replace `par_chunks_mut(1)` in `motion_routes_ground` (`blast.rs:9806`) with a cost-sorted work queue (`searching || !rigs.is_empty()` dispatched first via `AtomicUsize::fetch_add`, writing into disjoint per-`id` slots).
   - **Strict Eligibility & Soundness Contract (P0-6):** Speculate `step_observed_ground` on a cloned `Motion` **only** when `driven && u.motion.enabled && !u.motion.rigs.is_empty() && u.kind != SkobaDrone && !manual_flight && offered.binary_search(&id).is_err() && shortcut_offers.binary_search(&id).is_err() && !u.motion.hunting() && local_hunts[id].is_none()`, applying pre-step setters (`set_traffic_hint`, `defer_feet`, `cut_limit`, `allow_start(false)`, `allow_coarse`) to the clone without consuming `u.motion.traffic_hint` on fallback.
   - Gather `prepared.blockers` + `prepared.blocker_ids` over the full worst-case step + `100`-unit unwedge region (`launch_owners[id]`, `gun_obstacle`, `has_other_units = positions.len() > 1`). In `motion_commit`, if live `positions` in that region match `prepared.blockers`, commit `PreparedWalkerStep` in `< 3 us` and map `take_contact()` through `prepared.blocker_ids[other]`; otherwise run exact serial `step_observed_ground`. (`MOTOR_SCRATCH` thread-local is already Rayon-safe via `next_pass()` generation bump + `try_borrow_mut`.)
3. **Parallel Round-0 `motion_coarse` (`blast.rs:9668–9732`):**
   - Compute exact Round-0 per-item budgets (`place == 0` gets `coarse_left.min(global_work_per_search.max(coarse_max_test()))`, `place > 0` gets `coarse_left.min(global_work_per_search)`), pick prefix `0..K` whose worst-case caps sum `<= coarse_left`, and run `walk_coarse` + `smooth_coarse_path` (`7221`, read-only!) in parallel on `navigation_pool`.
   - Commit `0..K` in deterministic `queue` order on the main thread (preserving `full_tick_budget` at `9723` and sequential `start_left` in `hand_over`), then run any under-spent Round-0 tail `K..queue.len()` before Round 1.
4. **Fix `LiveHulls` Latent Guards & Lower Threshold (`128 -> 24`, `blast.rs:9894`, `range_motion.rs:2462, 9061, 9091`):**
   - Pass explicit `has_other_units: bool` (`positions.len() > 1`) for the `9061` and `9091` guards in `step_observed_ground`, and widen `step_neighbor_region` (`2462`) to cover the `100`-unit diagonal unwedge reach (`100 + half_sum + 2`, or return `None`) whenever `!self.rigs.is_empty() && (self.blocked_ticks >= 3 || self.escape >= ESCAPES)` before lowering `128 -> 24`.

---

### Variant V2 — Algorithmic Pruning, Cold-Probe Elimination & Epoch Memoization (`100%` Bit-Identical to `GOLDEN_600`)

**Core Angle:** Cut single-core instruction count and redundant voxel/ray queries by `4–10x` while preserving `100%` bit-exact simulation outputs.

1. **Eliminate Hot-Path Cold `Probe::with_yield` Allocations & Fix `refresh_footing` Order (`range_motion.rs`, `range_steering.rs`):**
   - Unpack `PreparedGround` (`10257`) **before** `refresh_footing` (`10244`) and pass `&mut ground` into `refresh_footing`, `passing_way_clear` (`6898`), `try_unwedge_start_inner` (`7400`), `try_direct_entry` (`7278`), `step_observed_ground:9371`, and `moving_steering` (`range_steering.rs:693`), keeping `self.terrain_columns` warm across the entire step.
2. **Braking Support-Floor Memo, `FeetScratch` & Precomputed `Sole` Extents (`range_motion.rs:3809–4223, 4608`, `gait.rs`):**
   - Add an exact tick-local `(pos, head) -> [Fx; 4]` `support_floors` memo inside `MotorScratch` so `walking_ride_preview` (`up to 2,560 calls/walker/tick` across `20 trials × 64 steps`) never recomputes identical braking-tail or shared-prefix floor poses.
   - Precompute invariant `Sole` geometry (`min_x`, `max_x`, `width`, `sole_depth`, `l1_radius`, `rim_sole_sig`, `probes_len`) on `Sole` construction (`gait.rs`) and replace `self.feet.clone()` in `fit_stance_height` (`4608`) with `FeetScratch`.
   - *(Note from `#219` P0-1: do NOT hoist lossy `RimTable` across `'lip` feelers or share `alt_memo` with `support_window` — `RimKey` quantizes coordinates and skips `rim_evals` increments on hits, which would break bit-identity for `< 58 us` total work!)*
3. **Fused `segment_still_passable`/`safe_segment_prefix` & Future-Segment `SegmentProofCache` (`range_motion.rs:8281–8435`):**
   - Fuse `segment_still_passable` + `safe_segment_prefix` on `seg_idx == self.cursor` while **preserving the full `0..=steps` pose loop when `corridor_segment_clear` fails and `dist >= 40`** (`P0-5`, so `last_ok` and `corridor_segment_clear(..., seg_from, safe_pt)` match bit-for-bit!).
   - Restrict `SegmentProofCache` strictly to **future segments (`seg_idx > self.cursor`)** where `(seg_from, seg_to, pose_head, shape)` is invariant across ticks: always re-check `corridor_segment_clear`, and re-evaluate `pose_crush_flag(step)` only for steps whose exact `nav::vehicle::reach(shape)` box touches `changed`!
4. **Sound Epoch-Verified Skip in `step_felling_with_room` (`range_matter.rs`, `range_felling_front.rs`, `voxel/world.rs`):**
   - Maintain monotonic `chunk_epoch: Vec<u64>` on `World`, bumped on **all** chunk mutation/reset/load sites (`crates/voxel/src/world.rs:1314, 1430, 1479, 1533, 1797, 1993`).
   - Bind `[u64; 4]` chunk epochs to `Front::words` (one 64-Z word spans up to `4` `16³` chunks!) and `u64` chunk epoch to `Front::nearby` entries (clearing `verified` on epoch mismatch; `Front::branches` runs normally).
   - Fast-skip verified runs when `*room == Some(0)`, `!has_yielding_dust`, **`self.debris.claims() == 0`** (`P0-3B`, guaranteeing `self.debris.claimed(q)` is `false`), zero open merge boxes in `self.debris` overlap the run, and the 3-way merge cursor (`head_word`, `cursor.branch`, `P0-3C`) does not interleave an earlier key!
5. **Parallel Read-Only Prepass for `orders_misc` + Persistent `cached_target_aims` (`range_battle.rs`, `blast.rs`):**
   - Persist `cached_target_aims` on `BlastRange` (cleared on `load()`/`reset()`, resized in `production_phase`) AND run a parallel read-only prepass on `navigation_pool` for `choose_target` + `CachedTargetAim::eval` (`armour_cover_along_ray_bounded`) + `artillery::solve_moving` (`1.93–2.85 ms -> ~0.4–0.6 ms`!).

---

### Variant V3 — Bounded Work-Queue Pacing & Data-Driven Trial Budgets (Intentional Rules Evolution — `ADR` + `data/*.ron` + `GOLDEN_600` Update)

1. **Bounded Canopy Felling Ceiling (`blast.rs:10138–10145`, `data/range-navigation.ron`):** Replace `backlog = felling_pending / 20` with an authored `max_battle_cells_per_tick` cap (`4,096..8,192`) and skip non-dust felling scans when `routine_fragment_room() == 0`.
2. **Data-Driven Walker Motor & Rim Budgets (`data/walking-terrain.ron`):** Move hardcoded `multi_traffic` caps (`max_rim_evals = 72 -> 24`, `allow_continuation = 20 -> 8`, braking `horizon = 40 -> 20`) into `.ron`.
3. **Bounded `global_work_per_tick` (`data/range-navigation.ron`):** Cap `2,097,152 -> 524,288` if post-Stage-A profiling still shows multi-search spikes.

---

### Variant V4 — Multi-Rate / Hierarchical Walker Physics LOD (Evaluated & Rejected)

- **Why Rejected:** Violates same-tick voxel terrain/damage authenticity (`CLAUDE.md:12–15, 79–84`), breaks `Blob` save schema, risks ankle/lane pop on shell impacts, and is unnecessary once **Stage A (`V1 + V2 + V5a`)** delivers a `~5x` `motion` reduction with `100%` `20 Hz` physical fidelity.

---

### Variant V5 — Safe Autovectorized CPU INT8 Unrolling vs GPU Batch Inference (`crates/modding/src/walking_ml.rs`, `crates/gpu/src/ml_batch.rs`)

1. **V5a — Safe 4-Way Unrolled `i32` MLP Accumulation in `crates/modding/src/walking_ml.rs:267–318` (`100%` Bit-Identical, `#![forbid(unsafe_code)]`-Compliant):**
   - Both `crates/modding` and `crates/sim-core` enforce `#![forbid(unsafe_code)]` (`P0-2`, ruling out raw `unsafe` AVX2 intrinsics and avoiding `VPMADDUBSW` `u8 × i8` / `i16`-saturation hazards). Safe 4-way slice-chunked `i32` dot-product unrolling in `crates/modding/src/walking_ml.rs` lets LLVM autovectorize cleanly with `100%` bit-exact `i32` arithmetic and zero lag.
2. **V5b — GPU `ml_batch.rs` (`docs/13-gpu.md:134–152`):**
   - Same-tick locomotion/collision on GPU is rejected (`Fx` `i64` banned in WGSL, `49+ us` round-trip, zero-lag rule). `1..2`-tick pipelined `ml_batch.rs` remains ready for `1,000–5,000` unit advisory `NavHead` scaling in Stage 5+.

---

## 5. Multi-Angle Comparison Matrix

| Criterion | **V1: Speculative Parallel Pipeline** | **V2: Algorithmic & Cache Pruning** | **V3: Bounded Pacing & `.ron` Caps** | **V4: Multi-Rate Physics LOD** | **V5a: Safe Autovec INT8** | **Stage A (`V1 + V2 + V5a`)** | **Stage A + V3 (`Stage B`)** |
|---|---|---|---|---|---|---|---|
| **`GOLDEN_600` Bit-Identical?** | **YES (`100%`)** | **YES (`100%`)** | No (intentional ADR) | No (major physics change) | **YES (`100%`)** | **YES (`100%`)** | Intentional ADR |
| **`#![forbid(unsafe_code)]` & Save Blob?** | **100% safe, 0 Blob diff** | **100% safe, 0 Blob diff** | `data/*.ron` only | Breaks `Blob` | **100% safe, 0 Blob diff** | **100% safe, 0 Blob diff** | `data/*.ron` only |
| **`motion` Mean (`95s`: `30.0 ms`)** | `~9.5–11.5 ms` | `~9.0–11.0 ms` | `~18.0–21.0 ms` | `~8.0–12.0 ms` | `~29.0 ms` | **`~4.5–6.2 ms` (`~5x` faster)** | **`~3.5–4.8 ms` (`~7x` faster)** |
| **`motion` Peak (`44.1 ms` / `66.8 ms` max)** | `~18–22 ms` | `~12–16 ms` | `~16–22 ms` | `~15–20 ms` | `~42.5 ms` | **`~6.5–9.5 ms` (`~5–6x` faster)** | **`~5.0–7.0 ms` (`~8x` faster)** |
| **Coupled `orders_misc` (`2.85 ms` mean)** | **`~0.5–0.7 ms`** (prepass) | `~2.2 ms` (cache only) | Unchanged | Unchanged | Unchanged | **`~0.4–0.6 ms` (`~5x` faster)** | **`~0.4–0.6 ms`** |
| **Player-Visible Fidelity** | **100% identical** | **100% identical** | Smooth bounded felling & detours | Risk of leg/crater pop | **100% identical** | **100% identical** | **100% physical + smoother FPS** |

---

## 6. Hardened Execution Plan (Incorporating All `#219` P0/P1/P2 Fixes)

### Stage A — `100%` Bit-Identical Optimization (`GOLDEN_600 = 0x25d8_ffb0_4a32_01af` & `1800`-Tick Hash `9b2776e77cd840f3` Preserved)

Ordered from highest-ROI / lowest-complexity to speculative commit parallelism (`#219` Section 4):

1. **Step A0 — Fine Sub-Phase Telemetry Split (`bench_battle.rs`, `range_motion.rs`):**
   - Split `bench_battle.rs:1023–1033` `route_us` into distinct `traffic_us`, `coarse_us`, and `routes_ground_us` counters, and sub-bucket `"terrain_pose"` (`range_motion.rs:9144..11341`) into `steering`, `passing_clear`, `refresh_footing`, `unwedge`, `ml_nav`, and `support_window` so every Stage A step is measured with microsecond precision.
2. **Step A1 (Felling) — Sound Epoch-Verified Run Skip in `step_felling_with_room` (`voxel/world.rs`, `range_felling_front.rs`, `range_matter.rs`):**
   - Add monotonic `chunk_epoch: Vec<u64>` on `World` bumped across all 6 chunk mutation/reset/load sites (`world.rs:1314, 1430, 1479, 1533, 1797, 1993`).
   - Bind `[u64; 4]` chunk epochs on `Front::words` (64-Z span = up to 4 chunks) and `u64` epoch on `Front::nearby`, clearing `verified` on mismatch; fast-skip verified runs when `*room == Some(0) && !has_yielding_dust && self.debris.claims() == 0`, zero open merge boxes in `self.debris` overlap the run, and 3-way merge bounds (`head_word`, `cursor.branch`) hold. (`7.23–14.65 ms -> < 0.5 ms`.)
3. **Step A2 (`motion_traffic`) — Parallel `terrain_changed_in_world` + Worker `Columns` + Fused Prefix + `seg_idx > cursor` `SegmentProofCache` (`blast.rs`, `range_motion.rs`):**
   - Parallelize `terrain_changed_in_world` (with per-worker transient `Columns` scratch so walker local `terrain_columns` are never evicted!) and `traffic_hints` on `navigation_pool`.
   - Fuse `segment_still_passable` + `safe_segment_prefix` (preserving the full `0..=steps` `last_ok` loop when `corridor_segment_clear` fails and `dist >= 40`), and add `SegmentProofCache` strictly for `seg_idx > self.cursor` using exact `nav::vehicle::reach(shape)` invalidation + `corridor_segment_clear`. (`9.03 ms mean / 35.47 ms max -> ~1.0–1.4 ms`.)
4. **Step A3 (Walker Single-Core) — Cold `Probe` Elimination, Braking Floor Memo, `Sole` Precompute & Safe INT8 Unroll (`range_motion.rs`, `range_steering.rs`, `gait.rs`, `modding/walking_ml.rs`):**
   - Unpack `PreparedGround` before `refresh_footing` (`10244`) and thread `&mut ground` (`self.terrain_columns`) into `refresh_footing`, `passing_way_clear`, `try_unwedge_start_inner`, `try_direct_entry`, `step_observed_ground:9371`, and `moving_steering`.
   - Add exact `(pos, head) -> [Fx; 4]` `support_floors` memo in `MotorScratch` for `walking_ride_preview`, replace `self.feet.clone()` (`4608`) with `FeetScratch`, precompute `Sole` extents on construction, and apply safe 4-way `i32` unrolling in `crates/modding/src/walking_ml.rs` (keeping `RimTable` strictly isolated per `'lip` feeler!).
5. **Step A4 (`LiveHulls` + Speculative Parallel `motion_commit` & `motion_coarse`) (`blast.rs`, `range_motion.rs`):**
   - Fix both latent `LiveHulls` guards (`has_other_units: bool` at `9061`/`9091` and `100`-unit diagonal unwedge reach in `step_neighbor_region` when `blocked_ticks >= 3 || escape >= ESCAPES`), then lower `LiveHulls` threshold `128 -> 24`.
   - Add cost-sorted `AtomicUsize` dispatch + `PreparedWalkerStep` speculation (with strict eligibility, `prepared.blocker_ids` contact index mapping, and non-destructive `traffic_hint` read) + parallel Round-0 `walk_coarse`/`smooth_coarse_path` (`0..K` worst-case budget prefix + sequential `hand_over` + Round-0 tail `K..queue.len()`).
6. **Step A5 (Coupled `orders_misc`) — Parallel Read-Only Target/Aim/Artillery Prepass (`range_battle.rs`, `blast.rs`):**
   - Persist `cached_target_aims` on `BlastRange` (cleared on `load()`/`reset()`, resized in `production_phase`) and compute `choose_target` + `CachedTargetAim::eval` + `artillery::solve_moving` in a parallel read-only prepass before serial order application (`2.85 ms -> ~0.5 ms`).

### Stage B — Optional Intentional Rules & Budget Evolution (`ADR` + `data/*.ron` + `GOLDEN_600` Update)
- Evaluated after Stage A release benchmarks: cap `max_battle_cells_per_tick` in `data/range-navigation.ron` (replacing `backlog / 20`) and move `multi_traffic` trial/horizon caps (`max_rim_evals: 24`, `allow_continuation: 8`, `horizon: 20`) to `data/walking-terrain.ron`.

### Mandatory Verification & Oracle Gates
1. **`LiveHulls` `0` vs `usize::MAX` Parity Oracle:** Solo walker (`9061`/`9091` `has_other_units`) + blocked `Strider`/`Spider` triggering `try_unwedge_start_avoiding` with obstacles at distance `70..105`.
2. **Felling Epoch & Claims Oracle:** `optimized == unoptimized` across battle-edited chunks (`!chunk_fresh`), `room == Some(0)`, active `debris.claims()` (`motion_mj > 0`), `Front::words` 4-chunk Z-spans, `Front::nearby`/`branches` 3-way merge, and chunk load/reset.
3. **`SegmentProofCache` & Fused Prefix Oracle:** Exact parity against cold `segment_still_passable` + `safe_segment_prefix` across partial craters, rubble changes, and `corridor_segment_clear == false` at `dist >= 40`.
4. **Parallel `motion_coarse` Round-0 Oracle:** `> 8` concurrent searches, under-spending early searches rolling budget to Round-0 tail, `place == 0` `coarse_max_test() > global_work_per_search`, and `full_tick_budget` `hand_over`.
5. **`PreparedWalkerStep` Collision & Contact Oracle:** Converging/colliding walkers verifying bit-identical `take_contact()` target IDs, shove transfer, and `contact_damage` vs serial execution across `1/2/4/8` threads.
6. **Mid-Battle Save/Restore & Full End-to-End Suites:** Mid-battle `save()`/`load()` hash equivalence covering all new transient caches; `test-fast.py --suite movement-quick --suite supports --suite walking-blasts`; `1/2/4/8`-worker `GOLDEN_600 = 0x25d8_ffb0_4a32_01af`; `1,800`-tick `bench_battle` (`9b2776e77cd840f3`); and `native-world-95s` FPS/tick profile.
