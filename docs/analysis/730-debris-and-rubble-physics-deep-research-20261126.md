# 730 — Deep Research: Debris Ballistics & Rubble Pile Physics Under Wheels (2026-11-26)

## 1. Empirical Baseline & The Core Paradox

In `world-battle --ai-vs-ai` (`docs/analysis/725-mega-performance-audit-20261125.md`), authoritative fragment physics (`debris`) and navigable rubble height/support map construction (`rubble`) consume **16.6% of total frame wall time** across `0..95s` (`8.34 ms + 6.26 ms = 14.60 ms/tick`), escalating in late battle (`playable-world` ticks `1501..1800`, `444,453` fragments, `73` live units) to **33.01 ms/tick mean (`25.43 ms` `debris` + `7.58 ms` `rubble`)** with spikes up to **`51.53 ms` (`debris`) + `44.76 ms` (`rubble`) = `96+ ms/tick`** (`~2x` the entire `50 ms` `20 Hz` real-time tick budget by itself).

### Sub-Phase Breakdown at `444,453` Fragments (`playable-world.txt`, ticks `1501..1800`)

| Sub-Phase | Code Location | Mean, ms/tick | Share of `debris + rubble` | Actual Work Performed |
|---|---|---:|---:|---|
| **`debris_settled`** (`Settled::for_phase_into`) | `crates/sim-core/src/burst.rs:7563, 10484` | **12.57** | **38.1%** | Full-array `boxes` (`1.60 ms`), `queries` (`1.19 ms`), `candidates` (`2.51 ms`), `cells` (`5.27 ms`), `clear` (`1.18 ms`) |
| **`rubble`** (`refresh_rubble` + `Sources`) | `crates/sim-core/src/burst.rs:7973, 8190, 8291` | **7.58** *(p95 `16.73`, max `44.76`)* | **23.0%** | Full-array `classify`, duplicate `Settled` for `stacked`, `>64`-hull uncached column gather, `62 MB` `Vec<Piece>` rebuild + diff |
| **`debris_merge_keys`** (`build_keys`) | `crates/sim-core/src/burst.rs:7781` | **4.16** | **12.6%** | Serial `O(N)` scan over all `444k` fragments pushing into `join_memo` |
| **`debris_wake`** (`fragment_wake_queries`) | `crates/sim-core/src/burst.rs:7701, 8920` | **1.97** *(up to `2.94`)* | **6.0%** | Scanning all `444k` fragments + `3D` support checks on `25%` (`111k`) of sleeping stones every tick |
| **`debris_compact` + `wreck_prune/append`** | `crates/sim-core/src/burst.rs:7873-7894` | **1.56** | **4.7%** | Linear `retain_live` shifting `56 MB` `fragments` + `440k` `Economy::wrecks` |
| **`debris_confirm` + `sections` + rest** | `crates/sim-core/src/burst.rs:7543` | **4.67** | **14.1%** | Dig confirmation (`1.11 ms`), `keep_on_map` (`444k` scan), hull sections (`0.44 ms`) |
| **`debris_translate` (ACTUAL FLYING PHYSICS!)** | `crates/sim-core/src/burst.rs:7750` | **0.50** (`499 us`) | **1.5%** | **Actual ballistic flight, gravity, bounces, spin & landing of all `~4,095` airborne pieces** |

**The Core Paradox:** Actual 3D physics of flying fragments (`debris_translate`) takes **`0.50 ms/tick` (`1.5%`)**. The remaining **`98.5%` (`32.5+ ms/tick`, spiking to `95 ms`)** is spent repeatedly scanning, boxing, hashing, sorting, and re-proving **`440,000` motionless sleeping stones** every `50 ms`.

---

## 2. Six Exact Root Causes in `sim-core` & `nav`

### 2.1 Blind Periodic `support_due` Polling Destroys `Settled` Sparsity (`burst.rs:8913, 10432`, `data/sim.ron:22`)
- `data/sim.ron:22` sets `rest_check_ticks: 8`. In `burst.rs:8913-8916`, `support_due` returns `true` when `phase == 0 || (damage_waiting && phase == 1)` — i.e., **`25.0%` (`2 / 8`) of ALL sleeping fragments (`111,113` fragments/tick!)** across the entire map!
- Because `Settled::for_phase_into` (`burst.rs:10432`) includes `support_due` in `asks`, `111,113` uniformly scattered sleeping fragments populate `SettledQueries` (`want`) across **virtually 100% of battlefield cells every tick**.
- Consequently, `want.intersects(c0, c1)` (`burst.rs:10579`) fails to cull anything: `SettledCells` rebuilds the spatial index for nearly all `440k` resting pieces (`12.57 ms/tick`), and `fragment_wake_queries` (`burst.rs:7697`) runs `supported(...)` 3D voxel + hull + settled queries on `111k` untouched stones in quiet map corners where neither terrain, hulls, nor neighboring fragments changed.

### 2.2 The `hulls.len() <= 64` Bitmask Cliff in `rubble` (`burst.rs:8190, 9558, 9624`)
- `burst.rs:8190`: `if floor.len() >= 1024 && hulls.len() <= 64` guards `gather_column_spans` (and its per-X-row incremental cache `stripe.cache`) because `RubbleColumnSpan::hulls` and `changed_hulls` pack hull indices into a single `u64`.
- `playable-world` starts with **64** live units. The moment economy produces unit **#65** (`64 -> 73` units in our benchmark), `rubble` **permanently drops out of the cached span path** into the uncached voxel-by-voxel `gather` + `merge_columns_observed` fallback, causing **`16.73 ms` p95 / `44.76 ms` max** spikes.

### 2.3 `support::Sources` `62 MB` Per-Tick Allocation, `124 MB` Serial Diff & `BTreeMap` Cache Thrash (`burst.rs:8291-8369`, `crates/nav/src/vehicle/support.rs:119, 163, 225`)
1. Every tick, `support_sources_with_bounds` allocates a fresh `Vec<Piece>` (`208 B x ~300,000` non-yielding pieces = **`~62 MB` heap allocation/tick**) and folds 12 `Fx` coordinates per piece into FNV-1a hashes.
2. `BlastRange::refresh_rubble` (`blast.rs:9339`) runs `Sources::changes` (`support.rs:163`), serially comparing the old `62 MB` `Vec<Piece>` against the new `62 MB` `Vec<Piece>` on 1 thread (`124 MB` RAM scan).
3. Crucially, `support_sources_with_bounds` (`burst.rs:8346`) includes **flying** fragments (`moving: true`, whose `pose` changes every tick) inside `Sources`! Therefore `self.rubble.sources() != rubble.sources()` (`blast.rs:9357`) is `true` **every single tick**, calling `replace_sources` and **destroying `Sources.pages: OnceLock<BTreeMap<[i32; 2], QueryPage>>` every tick**!
4. On the first walker foot raycast inside `motion`, `Sources::query_pages()` (`support.rs:225`) serially inserts all `300,000` `Piece`s into a brand-new `BTreeMap` on 1 core (charging `~3–6 ms` into `motion`!), which is thrown away 50 ms later.

### 2.4 Duplicate `Settled` Build Inside `rubble` + Uncached Rotated & Index-Shifted `RubbleFloorProof` (`burst.rs:8007, 8050, 8112-8180`)
- Whenever any resting piece sits on another piece (`!stacked.is_empty()` — always true in rubble piles), pre-motion `rubble` (`blast.rs:9505`) calls `Settled::around_bounds_into` (`burst.rs:8112`) across all `444k` fragments, queries support, and **immediately `.clear()`s it (`line 8173`)**, only for post-motion `Debris::step_observed` (`blast.rs:11083`) to rebuild `Settled` from scratch on the same tick!
- `burst.rs:8050`: `*proof = (f.basis == IDENTITY).then(...)` skips caching `RubbleFloorProof` for every rotated stone (`f.basis != IDENTITY`), and `floor_proofs` is indexed by raw `self.fragments` slot `i` (`burst.rs:8037, 9439`) — so deleting a single early fragment in `retain_live` shifts all downstream slots and mass-invalidates up to `444k` cached proofs at once!

### 2.5 Serial `O(N)` `build_keys`, `keep_on_map`, and Linear `Economy::wrecks` Compaction (`burst.rs:7543, 7781, 7873-7894`)
- `keep_on_map` (`7543`) and `build_keys` (`7781`, `4.16 ms`) iterate **serially** over all `444k` fragments every tick, recomputing `fragment_join::Geometry::of(f)` even in `32^3` `PileGrid` cells where zero fragments landed or woke.
- `retain_live` (`7873, 7880`) linearly shifts `444k` `Fragment`s and `440k` `Economy::wrecks` (`1.56 ms`).

### 2.6 Unbounded Accumulation of Non-Structural Foliage & Soil Crumbs (`range_wave_energy.rs:113`, `data/range-navigation.ron:84`, `blast.rs:10128`)
- `relieve_autonomous_damage_pressure` (`range_wave_energy.rs:113-144`) grows `max_resting_fragments` by `+25%` every `10` ticks up to `u32::MAX` while `felling_pending() > 0`.
- `data/range-navigation.ron:84` has `dust_materials: (0,)` (`AIR`) instead of `(4,)` (`Foliage`), while `yielding = [4, 5]` is **explicitly excluded from `Rubble` floor and `Sources` (`burst.rs:8031, 8319`)**! Thus `200,000+` felled leaf fragments sit permanently in `self.fragments` and `e.wrecks`, having **zero effect on vehicle ground height under wheels**, yet paying full `O(N)` tax in `Settled`, `wake`, `build_keys`, and `compact` every tick!

---

## 3. Hard Engine Invariants (`CLAUDE.md`, `docs/13-gpu.md`, `architecture.rs`)

Any fix in `sim-core` and `nav` MUST obey:
1. **Strict Fixed-Point Determinism:** Zero `f32`/`f64`, zero `std::time`, zero `HashMap`/`HashSet` iteration (`fx::lookup::FxLookup` queries/sharding must preserve ascending fragment index / ID order across `1/2/4/8` Rayon workers).
2. **Same-Tick Authoritative Visibility (`docs/13-gpu.md:134-136`):** Walkability, terrain connectivity, hull collisions, and `Rubble` height under wheels MUST reflect changes in the **same tick** (no lagged GPU readback).
3. **Exact Matter Conservation (`sunk_total() == 0`, `blast.rs:15402`):** Every gram/voxel removed from `World` or `UnitBody` is accounted in `Economy::ledger` (`wrecks` / `debris` / deposited `World` cells); mass may never vanish silently.
4. **Snapshot & Replay Integrity:** Derived caches (`Settled`, `RubbleScratch`, `Sources::pages`, dirty-cell bitsets) must either reconstruct deterministically on `BlastRange::restore` or round-trip identically to a cold run (`ADR-426`).

---

## 4. Five Architectural Variants Compared

| Criterion | V1: Targeted Local Fixes (`[u64; 4]` Hulls + Rotated `FloorProof` + Par `build_keys`) | V2: Event-Driven Dirty Wake + Persistent Incremental `SettledGrid` & `PileGrid` | V3: Incremental Paged `Rubble` & Split Static/Moving `support::Sources` | V4: Deterministic `World` Crumb Re-Baking + Foliage Dust / Pool Cap (`P0.2`) | V5: Verifiable GPU Integer Debris/Rubble Solver (`docs/13-gpu.md`) |
|---|---|---|---|---|---|
| **Preserves Exact `state_hash` (`GOLDEN_600`)?** | **YES (100% bit-identical)** | **YES (100% bit-identical)** | **YES (100% bit-identical)** | No (intentional lifecycle evolution; updates golden hash) | Blocked by `13-gpu.md:135` same-tick rule |
| **`debris` @ `444k` (`25.4 ms` now)** | `~18.5 ms` | **`~1.4 – 2.2 ms`** (`>11x` faster) | *(pairs with V2)* | **`~0.8 – 1.5 ms`** (caps live pool `<32k`) | Slower than V2 (`50 MB` PCIe sync) |
| **`rubble` @ `444k`, `73` units (`7.6..44.8 ms` now)** | `~4.5 ms` (kills `44.8 ms` cliff) | *(reuses `Settled`: `-2 ms`)* | **`~0.4 – 0.9 ms`** (+ saves `3–6 ms` in `motion`!) | **`~0.3 – 0.6 ms`** | Disallowed (`0`-tick lag required) |
| **Per-Tick Heap Churn (`>100 MB/tick` now)** | `~75 MB/tick` | `< 2 MB/tick` (`Settled` side) | **`< 0.5 MB/tick`** (kills `62 MB` `Vec<Piece>`!) | **`< 0.2 MB/tick`** | High staging traffic |
| **Save/Snapshot Size & RAM (`444k` frags)** | Unchanged | Unchanged | Unchanged | **`10x–14x` smaller** | Unchanged |
| **Implementation Risk** | **Very Low** | **Low–Medium** (oracle-testable vs `Settled::around`) | **Low–Medium** (oracle-testable vs `Sources::new`) | **Medium** (ledger + `a_tank_fells_trees` rules) | **Rejected** (violates canon) |

### Deep Dive on Each Variant

1. **Variant 1 — Immediate Cliff & Scan Fixes (`100%` Bit-Identical):**
   - Replace `hulls: u64` / `changed_hulls: u64` in `gather_column_spans` (`burst.rs:8190, 9542-9628`) with `[u64; 4]` (`256` live hulls) or `SmallVec` per nearby span, immediately restoring row-cached span merging when `units > 64`.
   - Allow `RubbleFloorProof` (`burst.rs:8050`) on **any** `f.basis` (storing `basis` in `RubbleFloorProof::matches` instead of requiring `f.basis == IDENTITY`).
   - Parallelize `keep_on_map` (`burst.rs:7543`) and `build_keys` (`burst.rs:7781`) on Rayon chunks.

2. **Variant 2 — Event-Driven Support Wake + Persistent `SettledGrid` (`100%` Bit-Identical):**
   - **Key Theorem:** A resting fragment (`f.resting == true`) whose support was already verified at settlement can **ONLY** lose support on tick `T` if its support footprint `(lo.x..hi.x, lo.y - 0.5..hi.y, lo.z..hi.z)` intersects:
     1. A `World` edit since `T-1` (`world_changed` / dig / granular / melt / collapse),
     2. A moving or newly woken/merged/reclaimed `Fragment` since `T-1`, or
     3. The previous footprint of a `Hull` that moved on `T-1` (plus a cold-restore one-time sweep if `settled_verified` is not yet warmed).
   - Replacing blind `25%/tick` `support_due` polling with a **spatial dirty-cell wake set** shrinks `Settled` queries from `111,113` scattered pieces/tick down to **only the `~500..4,095` flying pieces + dirty crater neighborhoods (`< 2%` of map)**!
   - Maintain a **persistent paged `SettledGrid`** (updated incrementally only when a fragment lands, wakes, merges, or retires) shared by BOTH `rubble` (stacked-piece support) and `debris` (`Settled`), eliminating the double `444k` `Settled` rebuild AND gating `PileGrid` merge checks (`build_keys`) strictly to `32^3` pile cells that received a newly landed fragment on this tick!

3. **Variant 3 — Incremental Paged `Rubble` & Split Static/Moving `support::Sources` (`100%` Bit-Identical):**
   - Split `nav::vehicle::support::Sources` (`support.rs:111`) into:
     - **`static_pages: Arc<BTreeMap<[i32; 2], StaticPage>>`** (or persistent flat sorted `Piece` pool + persistent `QueryPage` map) holding `parkable` resting non-yielding pieces, updated **only** for fragments whose `(id, content, pose, stable)` actually changed on this tick!
     - **`moving_pieces: Vec<Piece>`** holding ONLY `!f.resting` non-yielding pieces (`<= 4,096` items = `< 800 KB` instead of `62 MB`!).
   - Result: `62 MB` per-tick `Vec<Piece>` allocation vanishes, `124 MB` serial `Sources::changes` becomes an `O(dirty)` delta list emitted directly by `rubble`, and walker sole raycasts in `motion` **keep `99.9%` of `QueryPage` + `RayBins` cached across ticks** instead of rebuilding a `300k` `BTreeMap` every 50 ms!

4. **Variant 4 — Authoritative Matter Lifecycle: Settled Soil/Foliage Coalescing + Bounded Autonomous Pools (`P0.2`):**
   - **Foliage (`mat 4`):** Since `yielding` materials (`4, 5`) never contribute to `Rubble` height (`burst.rs:8031`), resting `mat 4` leaf piles that sit undisturbed for `N` ticks (or overflow `max_resting_fragments`) can either settle into surface mulch/soil or recycle under an explicit `data/sim.ron` cap while preserving ledger accounting (`sunk_total == 0` in non-recycle tests like `a_tank_fells_trees`).
   - **Natural Unpainted Soil/Sand Crumbs (`paint.is_none() && chunk.is_none() && matches!(mat, 1|7|8|10)`):** When saturated/resting beyond a cooldown, coalesce whole-voxel volume (`count >= 1` world voxel) back into the terrain column via `World` edits and transfer their `Economy::wrecks` ledger balance back to terrain (`sunk_total == 0`), while capping `relieve_autonomous_damage_pressure` (`range_wave_energy.rs:113`) at a finite ceiling (e.g., `65,536` resting instead of `u32::MAX`).

5. **Variant 5 — GPU Debris/Rubble Compute (`Rejected`):**
   - Directly violates `docs/13-gpu.md:134-136` (walkability and body collisions cannot lag behind the simulation tick), and synchronous `0`-lag GPU round-tripping over `444k` records is slower than `0.50 ms` CPU `debris_translate` + incremental V2/V3 indexing.

---

## 5. Adversarial Review Audit (`#192`) — Critical Determinism, Scaling & Ledger Corrections (`P0 / P1 / P2`)

An adversarial source-level review (`#192`) stress-tested Sections 1–4 against `burst.rs`, `burst_molten.rs`, `fragment_join*.rs`, `blast.rs`, `range_matter.rs`, `support.rs`, and `GOLDEN_600` / `sunk_total() == 0` invariants, uncovering **5 `P0` blockers**, **5 `P1` traps**, and **4 `P2` high-leverage wins** required to make Stage A truly `100%` bit-identical and Stage B conservation-safe:

### 5.1 `P0` Blockers & Exact Architectural Fixes
1. **`[P0.1]` `V2` Event-Driven Support Wake Breaks `GOLDEN_600` in 4 Ways (`burst.rs:7582-7727, 8901-8916, 10587-10599`):**
   - *Wake-tick phase aliasing:* Current code wakes unsupported pieces only when `support_due(f.id, tick, t, damage_waiting)` (`phase == 0 || (damage_waiting && tick > 0 && phase == 1)` mod `8`) is true. Waking immediately on edit tick `T` shifts falls by `1..7` ticks, mutating `f.position`, `e.wrecks`, `rubble`, and `Sources` (serialized into `state_hash` at `blast.rs:7515, 8967`).
   - *Single-tick dirty clear & `room == 0` throttling:* Clearing dirty cells on tick `T` strands stones whose `rest_phase != 0` at `T` floating forever, and even an 8-tick window drops wakes when `max_flying`/`max_fragments` (`room == 0` / `working_room == 0`, `burst.rs:7582-7608, 7702-7726`) throttles wakeups.
   - *Incomplete invalidation theorem:* Must also invalidate on **stationary hull death, yaw turn (`h.head`), or voxel damage (`u.revision`)** (`burst.rs:10792`), **fragment merges (`head` + `donor`), reclaims, sweeps, molten drains, and `keep_on_map` clamps**, **cascading multi-layer pile wakes** (waking `A` dirties `B` above it for `T+1`), and **post-`debris` `drain_settled_world_melt` (`blast.rs:11153` after `world_changed` reset at `10479`)**.
   - *Exact Fix:* Maintain a derived `support_verified` bitset + `suspect` list (all unverified on cold start / `restore`). On any world removal, fragment wake/merge/retire/clamp, or hull move/yaw/death/revision-change, query `SettledGrid` in the event's box expanded upward by `+0.5` Y and mark `verified[slot] = false`. On tick `T`, check ONLY `suspect` pieces where `support_due(...)` is true, setting `verified[slot] = true` **iff** `can_wake && push.is_none() && supported(...) == true`.
2. **`[P0.2]` `V2` Persistent `SettledGrid` Index Shifts & Dynamic `h.carries()` (`burst.rs:7873, 8392, 10587-10597`):**
   - `Settled` currently stores raw `self.fragments` indices `i: u32` (shifted by every `retain_live`) and excludes `h.carries(lo[1], f.position)` (which differs between pre-motion `rubble` at `blast.rs:9505` and post-motion `debris` at `blast.rs:11083` even when the stone never moved).
   - *Exact Fix:* Back `SettledGrid` with a **stable free-list slab** (`entries: Vec<SettledEntry>`, referenced by non-saved `settled_slot: u32` on `Fragment`) storing all resting pieces, and compute a tiny per-call `carried` bitset only for resting pieces inside the `~73` live hulls' footprint AABBs (`O(near_hulls)`), checked inside `hit_impl` while keeping `rubble_with_scratch_changed(&self)` pure.
3. **`[P0.3]` `V2` Dirty-Cell `PileGrid` (`build_keys`) Gated Only on Landings Misses Legal Merges (`burst.rs:7774-7870`, `fragment_join.rs:117`, `fragment_join_memo.rs:147-148`):**
   - A `RestingPile` can merge with zero newly landed fragments when a `T-1` merge mutates `head`'s `(position, shape, side)` (potentially crossing a `32^3` boundary), when wake/reclaim/sweep/clamp frees one of the `HEADS = 16` slots (`fragment_join.rs:117`) in a `>=17`-piece cell, or on cold `restore`.
   - *Exact Fix:* Maintain a persistent ordered per-`RestingPile` membership index (`head < donor` required by `split_at_mut` at `burst.rs:7861`) + `dirty_piles: BTreeSet<RestingPile>` marked on every eligible birth/landing, wake, reclaim/sweep/molten-drain, `keep_on_map` clamp, merge (`old_key` + `new_key` of `head`, plus `donor`), and cold `restore`.
4. **`[P0.4]` `V3` Splitting `support::Sources` by `resting` vs `!resting` Breaks Tie-Breaking & `state_hash()` (`burst.rs:8345-8346`, `support.rs:128-162, 323-422`, `blast.rs:7513-7516, 9356`):**
   - `burst.rs:8345-8346` emits **three** classes: `stable: true` (floor), `stable: false, moving: false` (resting on hull roofs or awaiting `support_due`), and `stable: false, moving: true` (flying). All `!piece.stable` pieces tie-break equal `rounded` height by **lowest `source.id`** (`support.rs:335-338, 383-386`), and `Sources::save_baseline` is hashed into `state_hash` (`blast.rs:7515, 8967`). Also `self.rubble = rubble` (`blast.rs:9356`) currently discards `Sources` whenever any column height changes.
   - *Exact Fix:* Split strictly by **`stable == true` (`static_pages: BTreeMap<[i32; 2], Arc<StaticPage>>` holding `OnceLock<RayBins>`) vs `stable == false` (`dynamic: Vec<Piece>` sorted by `source.id`)**. Query `dynamic` before `static_pages` (`foot_floor_cell` at `support.rs:410` filters `!p.stable` and never touches `static_pages`!), merge-iterate by `source.id` in `save_baseline`, and pass `&self.rubble.sources()` into `rubble_with_scratch_changed` for Arc-COW page reuse + `O(dirty)` `support_changed`.
5. **`[P0.5]` `V4` `dust_materials: (4,)` & Cross-Material Mulch Break `sunk_total() == 0`, `a_tank_fells_trees`, and `e.ground` Density (`range_matter.rs:617, 802`, `blast.rs:15402-15411`, `burst_molten.rs:501-511`):**
   - `dust_materials` routes through `heat::VAPOR` (`sunk_total() > 0`), failing `a_tank_fells_trees` (`blast.rs:15402-15411`); baking `mat 4 -> mat 1` violates per-material density (`e.per_voxel`); baking `mat 4 -> mat 4` triggers infinite fell-bake-fell loops; tumbled leaves have `basis != IDENTITY` so `fragment_join::Geometry::of` (`fragment_join.rs:16`) skips them; and capping `relieve_autonomous_damage_pressure` without an active drain starves combat damage (`CLAUDE.md`).
   - *Exact Fix:* Clone the `drain_settled_world_melt` (`burst_molten.rs:450-598`) safety & `e.ledger.transfer(held, e.ground, amount)` pipeline (`!world.solid(p)`, `world.solid(below)`, no unit/body/water/pending-dig overlap) for unpainted natural soil/sand (`mm == WORLD_MM`), settle tumbled `mat 4` foliage to `IDENTITY` `4^3` piles (or explicitly canonize foliage compost in `docs/07-economy.md`), fix `felling.cells_per_tick` (`blast.rs:10128-10135`), and cap `relieve_autonomous_damage_pressure` only after the drain is active.

### 5.2 `P1` Traps & `P2` Additional High-Leverage Wins
- **`[P1.1]` Compact Hull Span Refs (`burst.rs:9473-9485`):** `[u64; 4]` bloats `RubbleRowSpan` `16 B -> 40 B` (`~19 MB -> ~48 MB`) and still cliffs at `#257`. Use inline `hulls: [u16; 2]` + overflow side-table (`16 B -> 12 B`, `65,534` hulls, zero cliff) + `changed_hulls: Vec<u64>`.
- **`[P1.2 & P1.3]` Slab-Backed Rotated `RubbleFloorProof` (`burst.rs:8037, 8050, 9456`):** Store `RubbleFloorProof` on the stable `SettledEntry` slab (preventing `retain_live` shift invalidation), match exact `basis: [V3; 3]`, and widen dirty-box margin by `ceil(max_radius) + 2` for `mm = 1000` (`fragment_join.rs:149`).
- **`[P1.4 & P1.5]` Lint-Safe Parallel `keep_on_map` & `>128`-Hull Substeps (`burst.rs:7543, 11056`):** Compute `(chunk_flying, chunk_parkable)` per `par_chunks_mut(256)` without banned Rayon `reduce`/`sum` (`CLAUDE.md`) to locate exact `parked_end`; widen `inside: u128` (`11056`) alongside `>128`-unit scaling.
- **`[P2.1–P2.4]` Additional Missed Wins:** (1) `O(H)` 2D hull footprint grid (`< 5 us`) killing `21.9M` `O(N*H)` checks in `gather_column_spans` (`9543`), `classify` (`8058`), and `Settled` (`10587`); (2) `active_flying` list + moving-hull spatial query shrinking `debris_wake` (`7701`) and `debris_translate` (`7753`) from `444k` scans to `~5k`; (3) `if !self.corpses.is_empty()` guard at `burst.rs:7920` + `FxLookup<u32, ()>` fallback in `retain_live` (`9394`); (4) incremental `rubble::classify` over dirty slabs.

---

## 6. Final Corrected Implementation Blueprint

### Stage A — `100%` Bit-Identical Engine Speedup (`GOLDEN_600` & Snapshot Byte-Exact)
1. **Step A1 (`rubble` Cliff, 2D Hull Grid, Rotated Slab `FloorProof` & `e.wrecks` Guards):**
   - Replace `u64` hull masks in `RubbleColumnSpan`/`RubbleRowSpan` with inline `[u16; 2]` + overflow side-table + `changed_hulls: Vec<u64>` (lifting `hulls.len() <= 64` at `burst.rs:8190` and shrinking `RubbleRowSpan` `16 B -> 12 B`).
   - Add 2D hull footprint grid for `gather_column_spans` and `classify`; enable rotated `RubbleFloorProof` (`basis: [V3; 3]` + `ceil(max_radius) + 2` margin) compacted with fragments; guard `burst.rs:7920` (`!self.corpses.is_empty()`) and switch `retain_live` (`9394`) fallback to `FxLookup<u32, ()>`.
   - *Verification Gate:* `GOLDEN_600` bit-exact + oracle test vs `gather + merge_columns_observed` at `80` and `300` live hulls.
2. **Step A2 (Incremental `stable`-Split `nav::vehicle::support::Sources`):**
   - Split `Sources` into `static_pages: BTreeMap<[i32; 2], Arc<StaticPage>>` (`stable == true`, preserving `OnceLock<RayBins>`) + `dynamic: Vec<Piece>` (`stable == false`, sorted by `source.id`); query `dynamic` before `static_pages` (`foot_floor_cell` queries `dynamic` only), pass previous `Sources` into `rubble_with_scratch_changed` for Arc-COW reuse and `O(dirty)` `support_changed`, and merge-sort `save_baseline` by `source.id`.
   - *Verification Gate:* Byte-exact `save_baseline` / snapshot round-trip + differential oracle test vs `legacy26_support_sources` (`burst.rs:8371`) across all query methods.
3. **Step A3 (Stable-Slab `SettledGrid` + `support_verified` Wake + Dirty `PileIndex` + `active_flying`):**
   - Add stable free-list slab `SettledGrid` (`settled_slot: u32`) shared by `rubble` (`&self`) and `debris` with per-call `O(near_hulls)` `carried` bitset; drive support checks via `support_verified` + `suspect` (`verified = true` iff `can_wake && push.is_none() && supported()`); maintain `active_flying` + moving-hull spatial wake queries; replace full-array `build_keys` scan with ordered per-`RestingPile` index + `dirty_piles`.
   - *Verification Gate:* Tick-by-tick dense oracle parity on wakeups, merges, `Settled::supports`/`hit`, `1/2/4/8`-worker Rayon determinism, mid-battle cold `restore`, and `GOLDEN_600` (`debris + rubble` target: **`33.0 ms -> ~1.0–2.0 ms/tick`** at `444k` fragments).

### Stage B — Bounded Battlefield Matter Lifecycle (Separate Rules PR, Updates Golden Hashes)
1. **Step B1 (Conserved Unpainted Soil/Sand Terrain Coalescing):** Reuse the `drain_settled_world_melt` (`burst_molten.rs:450-598`) safety & `e.ledger.transfer(held, e.ground, amount)` contract (`sunk_total() == 0`, `world.solid(below)`, bounded per-tick cap in `data/sim.ron`).
2. **Step B2 (Foliage Compaction & Bounded Felling Pressure):** Fix `felling.cells_per_tick` runaway (`blast.rs:10128-10135`), settle tumbled `mat 4` foliage into `IDENTITY` `4^3` piles (or canonize foliage compost in `docs/07-economy.md`), and cap `relieve_autonomous_damage_pressure` (`range_wave_energy.rs:113-144`), verified against `sunk_total() == 0`, `a_tank_fells_trees`, and `1800`-tick `playable-world --ai-vs-ai`.

---

## 7. Stage A Implementation & Verified Release A/B/C Results (`2026-11-26`)

Implemented across `crates/nav/src/{vehicle.rs, vehicle/support.rs}` and `crates/sim-core/src/{burst_hull_grid.rs, burst_settled_grid.rs, hull_queries.rs, burst.rs, burst_molten.rs, fragment_join_memo.rs, blast.rs, burst_stage_a_oracle_tests.rs}` (`#195`..`#211`, keeping gameplay/queues/golden untouched per `ADR-742`):
- **Step A1:** `[u16; 2]` + overflow side-table hull span refs (`RubbleRowSpan` `16 B -> 12 B`, up to `65,534` live hulls), `32x32` 2D `HullFootprintGrid` + `16x16` `HullQueries` BVH (`>128`-hull `HullMask`), slab-indexed rotated `RubbleFloorProof` (`basis: [V3; 3]` + `ceil(max_radius_xz) + 2` margin) + `StackedWitness` cache, corpse-scan guard, `FxLookup` + tail-only `retain_live_from` (`8 B` `FragSyncMeta` + `O(1)` `live_held_bits`), and sparse/parallel `keep_fragments_on_map_synced`.
- **Step A2:** `stable`-split `nav::vehicle::support::Sources` (`BTreeMap<[i32; 2], Arc<StaticPage>>` preserving `OnceLock<RayBins>` across ticks + `dynamic: Vec<Piece>` sorted by `source.id`), Arc-COW `update_incremental` wired through `BlastRange::refresh_rubble`, `O(dirty)` `Sources::changes`, and byte-identical `save_baseline`.
- **Step A3:** Persistent free-list slab `SettledIndexState` (`328x328` `xz_tiles` `u64` column occupancy bitmask + `SettledPhaseView` shared across `rubble`, `debris`, and `step_molten_interacting`), exact `support_verified` + `suspect` wake tracking, parallel `prepare_debris_phase` (`active_flying` + 8-stripe `flying_want` + flat `O(1)` `phase_moving_infos`), and persistent `PileIndex` (`dirty_piles` -> `38.1x` faster `debris_merge_keys`).

### 7.1 Determinism & Mechanics Verification (`0` Warnings, `0` Skipped)
- **`GOLDEN_600` (`crates/sim-core/tests/golden.rs`):** `0x25d8_ffb0_4a32_01af` — all `2,400` intermediate per-tick `state_hash()`es identical across `1, 2, 4, 8` workers.
- **`bench_battle` (`--playable-world --ai-vs-ai --ticks 1800 --workers 8`):** Final hash **`9b2776e77cd840f3 == 9b2776e77cd840f3`** (`100%` bit-identical across `444,453` fragments and `73` units).
- **Suites:** `stage_a_oracle_tests` (`9/9`), `vehicle::support::tests` (`14/14`), `test-fast.py` (`sim-core-lib` `144/144`, `nav-lib` `22/22`, `modding-lib` `2/2`, `scenes` `7/7`, `architecture` `12/12`, `docs` `7/7`).

### 7.2 Headless Authoritative `bench_battle.exe` (`out/performance/stage-a-verify-20261126/playable-world.txt`)

| Metric / Phase (`8` workers) | `1..1800` Before | `1..1800` After | Speedup `1..1800` | `1501..1800` (`444k` frags, `73` units) Before | `1501..1800` After | Speedup `1501..1800` |
|---|---:|---:|---|---:|---:|---|
| **Total `sim-core` Tick (`Mean / P50`)** | `66.01 / 67.91 ms` | **`57.29 / 55.63 ms`** | **`-8.72 / -12.29 ms` (`-18.1%` P50)** | `81.11 / 80.59 ms` | **`59.11 / 58.09 ms`** | **`-22.01 / -22.50 ms` (`-27.1%` Mean)** |
| **Total `sim-core` Tick (`P95 / Max`)** | `100.16 / 137.63 ms` | **`91.91 / 130.47 ms`** | **`-8.24 / -7.16 ms`** | `102.02 / 118.54 ms` | **`88.38 / 104.14 ms`** | **`-13.64 / -14.40 ms`** |
| **`rubble` (`Mean / P95 / Max`)** | `7.58 / 16.73 / 44.76 ms` | **`3.21 / 5.41 / 11.19 ms`** | **`2.36x` Mean / `4.00x` Max** | `16.14 / 18.22 / 19.50 ms` | **`4.69 / 6.07 / 11.19 ms`** | **`3.44x` Mean (`-11.45 ms`)** |
| **`debris` (`Mean / P50`)** | `14.03 / 10.82 ms` | **`10.13 / 8.49 ms`** | **`1.39x` Mean** | `25.43 / 25.36 ms` | **`13.91 / 11.01 ms`** | **`1.83x` Mean / `2.30x` P50 (`-14.36 ms` P50)** |
| **`debris_merge_keys` (Mean)** | `1.917 ms` | **`0.079 ms`** | **`24.4x` faster** | `4.157 ms` | **`0.109 ms`** | **`38.1x` faster** |
| **`debris_settled` (Mean)** | `6.231 ms` | **`4.017 ms`** | **`1.55x` faster** | `12.574 ms` | **`5.549 ms`** | **`2.27x` faster** |
| **`debris_compact` (Mean)** | `0.398 ms` | **`0.317 ms`** | **`1.26x` faster** | `0.894 ms` | **`0.404 ms`** | **`2.21x` faster** |
| **Combined `debris + rubble` (`Mean / P50`)** | `21.61 / 16.17 ms` | **`13.34 / 11.52 ms`** | **`-8.27 ms/tick`** | `41.57 / 41.66 ms` | **`18.60 / 15.51 ms`** | **`2.24x` Mean / `2.69x` P50 (`-22.97 ms`)** |

### 7.3 3-Way Native Client `world-battle` (`blast.exe`, `1600x900`, `ValidForComparison = True`, `evidence_valid = True`)

| Metric (`native-world-95s`) | `1: Mega-Audit Baseline` | `2: + Item #1 (V3-Lite)` | `3: + Item #2 (Stage A)` | Combined Gain (`#3` vs `#1`) | Stage A Delta (`#3` vs `#2`) |
|---|---:|---:|---:|---|---|
| **`SimulationTicks` (`0..95s`) / Pace** | `1,079` (`0.5663`) | `1,165` (`0.6114`) | **`1,201` (`0.6305`)** | **`+122` ticks (`+11.3%`)** | **`+36` ticks (`+3.1%`)** |
| **Peak Fragments Reached (`0..95s`)** | `222,218` | `258,510` | **`273,335`** | `+51,117` more fragments | `+14,825` more fragments |
| **Matched `1..1079`: `MeanFps` / `P99`** | `13.62 FPS` / `145.23 ms` | `15.83 FPS` / `128.70 ms` | **`16.41 FPS` / `124.94 ms`** | **`+20.5%` FPS / `-20.29 ms` P99** | **`+3.7%` FPS / `-3.76 ms` P99** |
| **Matched Late `900..1079`: `MeanFps` / `P99`** | `8.51 FPS` / `176.47 ms` | `9.97 FPS` / `152.20 ms` | **`10.69 FPS` / `147.56 ms`** | **`+25.6%` FPS / `-28.91 ms` P99** | **`+7.2%` FPS / `-4.64 ms` P99** |
| **Matched Late `900..1079`: `core / debris / rubble / motion`** | `79.55 / 11.93 / 11.79 / 42.30` | `77.24 / 11.90 / 8.50 / 43.19` | **`70.46 / 9.19 / 4.41 / 41.84 ms`** | **`core -9.09 ms`, `rubble 2.67x`** | **`core -6.78`, `rubble -4.09`, `debris -2.71`, `motion -1.35 ms`** |
| **Wall `80..95s`: `MeanFps` / `1% Low FPS`** | `7.96` / `5.37 FPS` | `8.52` / `6.69 FPS` | **`8.98` / `6.84 FPS`** | **`+12.8%` Mean / `+27.4%` 1% Low** | **`+5.4%` Mean / `+2.2%` 1% Low** |
| **Wall `80..95s`: Frame `P99 / Max` (ms)** | `176.47 / 195.81 ms` | `141.82 / 157.35 ms` | **`143.42 / 149.06 ms`** | **`-33.05 ms` P99 / `-46.75 ms` Max** | **`-8.29 ms` Max** *(at `273k` frags)* |
| **Wall `80..95s`: `rubble` + `fragments_ms`** | `13.04` + `15.77 ms` | `10.42` + `4.86 ms` | **`5.45` + `5.05 ms`** | **`28.81 -> 10.50 ms` (`2.74x` faster)** | **`rubble -4.97 ms` (`1.91x`)** |

### 7.4 Post-Implementation Adversarial Code Audit (`#214`) Hardening
- **Exact Out-of-Band `World` Epoch & `rubble_fresh` Invalidation (`voxel/src/world.rs`, `blast.rs`, `burst_settled_grid.rs`):** Added monotonic `mutation_epoch` and `flush_epoch` on `voxel::World` (replacing `.take(64)` edit hashes), resetting `self.rubble_fresh = false` alongside `invalidate_all_support_verified()` in `BlastRange::step` and handling multi-flush / `>64`-edit standalone mutations in `observe_standalone_env`.
- **Cross-Instance `RubbleScratch` Safety, `>65,534`-Hull Fallback & Sparse/Negative Cleanups (`burst.rs`, `burst_settled_grid.rs`, `support.rs`):** Added `self_id` to `SlotFloorProof` + owner pointer checks on `RubbleScratch`, added linear carry fallback above `OVERFLOW_SPAN_HULL` in `rubble`, moved `cells.get` ahead of 27-neighbor `cell_in_phase_want` probes in `SettledPhaseView::hit_impl_slot`, and unified `floor_fx_i32` / `ceil_fx` across negative fractional coordinates in `nav::vehicle::support`.
