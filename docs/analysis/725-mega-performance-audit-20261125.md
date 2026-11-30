# 725 — Mega Performance Audit & Bottleneck Prioritization (2026-11-25)

## 1. Scope & Methodology

End-to-end performance audit across authoritative simulation (`sim-core`, `voxel`, `nav`) and native Bevy/Vulkan client (`render` / `blast.exe`), covering **9 native live-window profiles** and **4 headless authoritative simulation benchmarks** on the release binary (`8` physics workers, `8` navigation workers, `AutoNoVsync`, `--profile-background`, `200 FPS` ceiling, zero competing processes, `ValidForComparison = True` on every run).

Raw artefacts (`summary.csv`, `*.analysis.md`, `*.core.csv`, `*.render.csv`, `*.gpu.csv`, `*.slow-frames.jsonl`, `*.trace.json`, `*.ticks.csv`) are preserved in `out/performance/mega-audit-20261125/`.

---

## 2. Cross-Scenario FPS & Pacing Summary

### 2.1 Native Client (`blast.exe` via `scripts/profile-range.ps1`)

| Scenario / Config | Resolution | Window | Mean FPS | 1% Low FPS | Min FPS | P95, ms | P99, ms | Max, ms | Sim Realtime Ratio | Debt / Dropped Ticks | Peak `fragment_records` |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| **`world-battle` (late window `80..95s`)** | `1600x900` | `15s` slice | **8.0** | **5.4** | **5.2** | **147.71** | **175.73** | **192.70** | `~0.42` | `19` / growing | **222,218** |
| **`world-battle` (full `0..95s`)** | `1600x900` | `95s` (`1079t`) | **13.6** | **6.4** | **5.1** | **131.39** | **145.23** | **195.81** | **0.5662** | `19` / `803.1` | **222,218** |
| **`world-battle` (`0..45s`)** | `1600x900` | `45s` (`614t`) | **18.4** | **8.1** | **7.5** | **100.42** | **115.58** | **134.23** | **0.6797** | `19` / `267.6` | **110,948** |
| **`world-battle` 4K (`0..35s`)** | `3840x2160` | `35s` (`484t`) | **18.6** | **7.8** | **7.5** | **102.47** | **118.93** | **133.39** | **0.6883** | `19` / `197.9` | **105,839** |
| **`world-battle` SavedTuning (`0..35s`)** | `1600x900` | `35s` (`496t`) | **21.7** | **8.5** | **7.8** | **98.29** | **112.32** | **127.75** | **0.7052** | `19` / `185.8` | **117,757** |
| **`siege`** (heavy breach + artillery) | `1600x900` | `20s` (`400t`) | **161.3** | **49.6** | **21.2** | **11.88** | **14.06** | **47.09** | **1.0000** | `0` / `0` | `7,942` |
| **`drive`** (forest + terrain driving) | `1600x900` | `20s` (`400t`) | **182.2** | **77.9** | **36.6** | **7.26** | **10.82** | **27.31** | **1.0000** | `0` / `0` | `1,892` |
| **`flame`** (thermal stream + melt) | `1600x900` | `20s` (`400t`) | **182.2** | **78.1** | **33.4** | **7.00** | **9.61** | **29.98** | **1.0000** | `0` / `0` | `1,654` |
| **`clouds`** (8 volumetric gas plumes) | `1600x900` | `20s` (`400t`) | **182.9** | **79.4** | **47.9** | **7.08** | **10.14** | **20.87** | **1.0000** | `0` / `0` | `1,748` |
| **`battle-eight`** (8-unit range combat) | `1600x900` | `20s` (`400t`) | **184.8** | **97.2** | **51.6** | **6.33** | **8.83** | **19.38** | **1.0000** | `0` / `0` | `2,115` |

### 2.2 Headless Authoritative Simulation (`bench_battle.exe`, 20 Hz = `50.0 ms` real-time tick budget)

| Scenario | Ticks | Units | Mean, ms | P50, ms | P95, ms | P99, ms | Max, ms | Peak `fragments` | Peak `felling` |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `playable-world --ai-vs-ai` (`1..300`) | `300` | `64` | `35.94` | — | — | `66.73` | — | `79,984` | `631,748` |
| `playable-world --ai-vs-ai` (`301..600`) | `300` | `66` | `53.59` | — | — | `97.94` | — | `109,537` | `1,328,910` |
| `playable-world --ai-vs-ai` (`601..900`) | `300` | `68` | `60.94` | — | — | `102.29` | — | `159,012` | `2,416,976` |
| **`playable-world --ai-vs-ai` (`901..1200`)** | `300` | `70` | **78.78** | — | — | **132.66** | — | `272,911` | **3,128,365** |
| **`playable-world --ai-vs-ai` (`1201..1500`)** | `300` | `72` | **85.69** | — | — | **120.56** | — | `375,958` | `2,612,186` |
| **`playable-world --ai-vs-ai` (`1501..1800`)** | `300` | `73` | **81.11** | — | — | **111.30** | — | **444,453** | `2,477,118` |
| `playable-world --ai-vs-ai` (overall `1..1800`) | `1800` | `64->73` | **66.01** | `69.92` | `102.63` | `118.42` | **144.89** | **444,453** | **3,128,365** |
| `siege` | `1200` | `18` | `3.59` | `3.33` | `5.21` | `8.86` | `37.04` | `11,003` | `0` |
| `canister` | `900` | `9` | `4.95` | `3.99` | `12.67` | `22.40` | `31.28` | `17,041` | `0` |
| `spider` | `900` | `1` | `1.12` | `1.00` | `1.75` | `2.14` | `2.88` | `1,437` | `0` |

### 2.3 Progressive Degradation Curve in Live `world-battle` (`native-world-95s`)

| Wall Window | Frames | Mean FPS | 1% Low FPS | Mean Frame, ms | P95, ms | P99, ms | Max, ms | `simulation_input_ms` | `fragments_ms` | Peak `fragments` | Peak `felling_pending` |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `0..30s` | `640` | `21.36` | `7.90` | `46.83` | `103.47` | `120.50` | `130.24` | `34.30` | `3.49` | `101,665` | `990,592` |
| `30..65s` | `389` | `11.12` | `6.48` | `89.94` | `128.70` | `146.13` | `174.73` | `66.47` | `8.79` | `147,753` | `2,123,079` |
| `65..95s` | `266` | `8.88` | `5.62` | `112.59` | `142.66` | `165.23` | `192.70` | `82.19` | `13.40` | `221,781` | `2,886,245` |
| **`80..95s`** | `119` | **7.97** | **5.43** | **125.43** | **147.71** | **175.73** | **192.70** | **93.99** | **15.80** | **221,781** | **2,886,245** |
| *Projected `120..160s` (`444k` frags)* | — | **~5.5–6.5** | **~4.8** | **~155–180** | — | **~210** | — | **~105** | **~30+** | **444,453+** | `2,477,118` |

---

## 3. End-to-End Frame Latency Anatomy (Why AI Battle Hits `6 FPS`)

### 3.1 Main Thread Disjoint Wall Budget (`native-world-95s`, `1600x900`)

| Main-Thread Partition | Full-Run Mean, ms | `80..95s` Mean, ms | P99, ms | Share | What Runs Inside |
|---|---:|---:|---:|---:|---|
| `simulation_input_ms` | `53.76` | **93.99** | **113.78** | **73.2%** | `moving::before` (`fragments.capture` over `222k` items) + `range.step_observed` (`58.6 ms` mean -> `85.7 ms` late) + `moving::after` |
| `outside_update_ms` | `11.03` | **~15.4** | **18.34** | **15.0%** | `main_after_update` (`5.97 ms` mean / `11.68 ms` p99 / `25.01 ms` max: Bevy `TransformPropagate` + `CheckVisibility`) + `pipeline_handoff` (`3.88 ms` mean / `8.02 ms` p99: `extract_callback` + `gas_extract`) + `main_before_update_next` (`1.00 ms` / `3.43 ms` p99) |
| `fragments_ms` | `7.11` | **15.80** | **23.11** | **9.7%** | `fragments::draw` + `Batches::update` (`Vec<Stamp>` `64B * N`, full-slice equality scan, `BTreeMap` regroup, unbatched `FragmentSlot` transform sync) |
| `presentation_ms` | `1.37` | `1.55` | `2.53` | `1.9%` | Terrain diff sync into `GasInput`, plumes, shells, overlays, HUD |
| `unit_mesh_ms` | `0.13` | `0.14` | `0.34` | `0.2%` | Damaged unit section remeshing |

### 3.2 Render Thread & Extract Stages (`native-world-95s`)

| Stage | Mean Wall, ms | P99, ms | Max, ms | Root Cause |
|---|---:|---:|---:|---|
| `render_schedule` | `12.42` | **23.67** | **41.35** | Dominated by `render_prepare` (`9.76 ms` mean / `20.76 ms` p99 / `37.94 ms` max) |
| `render_prepare` (non-gas) | `7.95` | **~17.5** | **35.39** | Bevy PBR mesh/transform/visibility uniform preparation across tens of thousands of unbatched `FragmentSlot` entities (`BUILDS = 8/frame` throttle) |
| `extract_callback` | `3.57` | **7.79** | **9.70** | Synchronous Main<->Render barrier; includes `gas_extract` (`2.47 ms` mean / `5.42 ms` p99 / `5.79 ms` max) + entity extraction |
| `gas_prepare` + `gas_terrain_upload` | `1.81` | **4.12** | **5.64** | Re-uploading cumulative `204,482` terrain patches (`9.54 MB` per frame, `5.55 GB` total in `95s`) due to pipelined revision race |
| `render_system` / `render_graph` | `2.62` | `3.64` | `4.77` | Render graph encode + draw submission |

### 3.3 Vulkan GPU Pass Timings (`1600x900` vs `3840x2160` 4K vs Non-Battle Suites)

| GPU Pass (`elapsed_gpu`) | `world-battle` `900p` Mean / P99, ms | `world-battle` **4K** Mean / P99, ms | `siege` `900p` Mean / P99, ms | `clouds` `900p` Mean / P99, ms | `flame` `900p` Mean / P99, ms |
|---|---:|---:|---:|---:|---:|
| `terrain-prepass` | `0.771 / 1.089` | **4.158 / 4.809** | `0.747 / 1.287` | `0.607 / 1.138` | `0.456 / 0.695` |
| `terrain-colour` | `0.716 / 1.390` | **3.842 / 7.251** | `0.588 / 1.350` | `0.352 / 0.367` | `0.294 / 0.317` |
| `gas-composite` | `0.883 / 2.928` | **3.175 / 7.684** | `0.415 / 1.320` | `0.285 / 1.604` | `0.017 / 0.018` |
| `ssao` | `0.099 / 0.316` | **0.486 / 0.706** | `0.124 / 0.541` | `0.098 / 0.299` | `0.095 / 0.096` |
| `voxel-occlusion` | `0.044 / 0.045` | **0.272 / 0.496** | `0.043 / 0.044` | `0.044 / 0.045` | `0.048 / 0.049` |
| `gas-simulation` | `0.229 / 0.511` | `0.183 / 0.501` | `0.026 / 0.269` | `0.015 / 0.249` | `0.000 / 0.001` |
| `early prepass` (Bevy meshes) | `0.220 / 0.545` (`2.30` max) | `0.161 / 0.490` | `0.038 / 0.048` | `0.025 / 0.026` | `0.018 / 0.024` |
| `bloom` + `smaa` + `tonemapping` | `0.103 / 0.107` | `0.265 / 0.908` | `0.103 / 0.326` | `0.104 / 0.521` | `0.098 / 0.493` |
| `ui` | `0.010 / 0.012` | `0.013 / 0.020` | `0.006 / 0.006` | `0.009 / 0.009` | `0.008 / 0.008` |
| **Total Measured GPU Sibling Work** | **3.36 ms / 6.63 ms** | **12.85 ms / 21.32 ms** | **2.23 ms / 4.35 ms** | **1.71 ms / 3.83 ms** | **1.14 ms / 1.60 ms** |

**Key GPU Verdict:**
- At **`1600x900`**, the GPU finishes the entire frame in **`3.36 ms` mean (`>250 FPS` theoretical GPU rate)**. The `6 FPS` battle lag is **>95% CPU-bound**.
- At **`3840x2160` (4K)**, full-resolution raymarching (`terrain-prepass` + `terrain-colour` + `gas-composite` = `11.18 ms` mean / `19.74 ms` p99) currently hides behind the `54–145 ms` CPU frame, so 4K and 900p report identical `~18.5 FPS`. Once CPU bottlenecks are fixed, 4K GPU raymarching becomes the `~50–75 FPS` ceiling unless `gas-composite` / `terrain-colour` scale resolution or empty-tile culling.

---

## 4. Top Bottlenecks & Exact Root Causes

### B1 (P0 — Critical): Unbounded Fragment Growth (`444,453+` records) + Forest Felling Flood (`3.13M` queued cells)
- **Evidence:** `fragments` grows monotonically (`80k` at `t=15s` -> `222k` at `t=54s` -> **`444,453`** at `t=90s`), and `felling_pending` peaks at **`3,128,365`** cells. Together they drive:
  - `SIM debris`: **`25.43 ms/tick` mean (`51.53 ms` max)** in `1501..1800`;
  - `SIM motion_felling`: **`15.14 ms/tick` mean (`18.52 ms` p99)**;
  - `SIM rubble`: **`7.58 ms/tick` mean (`44.76 ms` max)**;
  - `Client moving::before` + `fragments_ms` + `main_after_update` + `render_prepare`: **`45–75+ ms/frame`** on Main/Render threads!
- **Exact Code Causes:**
  1. **`crates/sim-core/src/range_wave_energy.rs:113-144` (`relieve_autonomous_damage_pressure`):** Every `10` ticks in autonomous battle, whenever `felling_pending() > 0`, `max_resting_fragments`, `max_flying`, `max_fragments`, and `max_claims` grow by **`+25%` (`value + value/4`) up to `u32::MAX`**, completely disabling the `131,072` resting pool cap in `data/sim.ron:29-31` instead of baking/merging settled soil/foliage/wood crumbs back into voxel `World` cells (which preserves `sunk_total() == 0` mass accounting!).
  2. **`data/range-navigation.ron:83-84` & `crates/sim-core/src/blast.rs:10128-10135`:** `fell` uses `radius: 14, materials: (4, 5), dust_materials: (0,)` (`0` is `AIR`, while foliage is `4` in `data/range-materials.ron:17`). Every hull brushing forest triggers a 14-voxel cascading canopy BFS (`3.1M` cells), and `blast.rs:10128-10135` overrides `cells_per_tick` (`4,096`) to `backlog / 20` (**`156,000` cells/tick**), turning millions of leaves into individual rigid-body `Fragment` records.
  3. **`crates/sim-core/src/burst.rs:10484, 7781, 8951`:** `Settled::for_phase_into` (`12.57 ms`), `build_keys` (`4.16 ms`), and `fragment_wake_queries` (`2.94 ms`) rebuild spatial structures over **all `444k` sleeping/parked fragments every tick**, instead of maintaining an incremental spatial grid updated only when fragments settle/wake.

### B2 (P0 — Critical): `SIM motion` Serial Single-Thread Stalls (`28.1–45.0 ms/tick` mean, `61.09 ms` p99)
- **Evidence:** `motion` is the #1 SIM phase in the first 60 seconds (`44.95 ms/tick` mean in `901..1200`), despite having an 8-thread `navigation_pool`.
- **Exact Code Causes:**
  1. **Serial `terrain_changed_in_world` (`crates/sim-core/src/blast.rs:9578-9628` -> `crates/sim-core/src/range_motion.rs:8436`):** Inside `detail("motion_traffic")` (`8.37 ms` mean, **`25.39 ms` p99, `35.31 ms` max**), `for u in &mut self.units { u.motion.terrain_changed_in_world(&self.world, &self.rubble, &u.body, self.tick, &changed); }` runs **100% serially on 1 thread**, re-probing routes of all 64–73 units every tick whenever any crater/tree/rubble touches `changed`. `&self.world`, `&self.rubble`, and `&changed` are read-only here — this loop is trivially parallelizable on `navigation_pool`!
  2. **Serial `motion_commit` (`crates/sim-core/src/blast.rs:9866-10012` -> `crates/sim-core/src/range_motion.rs:8989`, `10.07 ms` mean / `21.30 ms` p99):**
     - `blast.rs:9883`: `if force_full_hulls || positions.len() < 128` disables `LiveHulls` spatial culling below 128 units (`playable-world` has 64–73 units).
     - Heavy walkers (`units 18, 19, 43, 47`) run multi-candidate swept `pose_collision_crush` voxel probes (`5.6–7.1 ms` serial) and synchronous `smooth_accepted_path` / `plan_to_observed` (`range_motion.rs:6662`) inside the serial commit order.
  3. **Serial `motion_coarse` (`crates/sim-core/src/blast.rs:9657-9723`, `data/range-navigation.ron:14`):** `global_work_per_tick: 2097152` runs serially in `continue_coarse`, spiking to **`18.93 ms` mean (`901..1200`) / `33.03 ms` max** when 20+ AI units replan simultaneously.

### B3 (P0 — Critical): `rubble` 64-Unit Bitmask Cliff (`crates/sim-core/src/burst.rs:8190`) + Per-Tick `Vec<Piece>` Rebuild (`burst.rs:8291`)
- **Evidence:** `rubble` jumps from `3.27 ms` (`484` ticks, `64` units) to **`16.73 ms` p95 / `44.76 ms` max** once economy spawns units `65..73`!
- **Exact Code Cause:** `burst.rs:8190`: `if floor.len() >= 1024 && hulls.len() <= 64` guards the fast row-cached `gather_column_spans` path because active hull overlap masks are stored in a single `u64`! In `playable-world`, initial live units = `64`; the moment a factory produces unit `#65`, `hulls.len() > 64` permanently trips the fallback into the uncached legacy voxel-by-voxel `gather` + `merge_columns_observed` path across `444k` fragments! Additionally, `support_sources_with_bounds` (`burst.rs:8291`) allocates a fresh `Vec<Piece>` for all `444k` fragments every tick. Widening the hull mask to `[u64; 4]` (or per-row small list) immediately restores the fast path up to 256 units.

### B4 (P0 — Critical): Client Fragment Presentation & Unbatched Bevy Entity Explosion (`moving.rs`, `fragments.rs`, `batches.rs`)
- **Evidence:** At `222k` fragments (`native-world-95s`), client-only fragment overhead adds **`35–55 ms/frame`** on top of SIM (`fragments_ms = 15.8 ms` mean / `23.1 ms` p99, `main_after_update = 11.7 ms` p99 / `25.0 ms` max, `render_prepare = 20.8 ms` p99 / `37.9 ms` max, plus `moving::before` `~10+ ms`).
- **Exact Code Causes:**
  1. `crates/render/src/bin/blast/moving.rs:931` (`v.fragments.capture`): clones pose state of all `222k–444k` fragments before every SIM tick, including parked resting fragments (`settled && ticks_still > 1`).
  2. `crates/render/src/bin/blast/fragments/batches.rs:123` (`Batches::update`): constructs a `Vec<Stamp>` (`64 B * N` = `14–28 MB`) every frame, runs `self.input != self.scratch` across all `N` elements, rebuilds a `BTreeMap` over all settled stamps whenever a single fragment settles (every tick in battle!), and caps batch mesh builds at `const BUILDS: usize = 8` (`batches.rs:20`), leaving **tens of thousands of individual `FragmentSlot` Bevy `Mesh3d` entities** alive in the ECS world — choking Bevy's `TransformPropagate`, `CheckVisibility`, `ExtractMeshes`, and `render_prepare`!

### B5 (P1 — High ROI): Pipelined Render Revision Race in `GasInput` (`crates/render/src/gas.rs:390` vs `1401`) — `5.55 GB` Redundant Terrain Uploads
- **Evidence:** In `native-world-95s`, `gas_extract` processes **`215,344` dirty ranges (`204,482` patches = `9.54 MB`)** in `5.79 ms` (inside the synchronous Main<->Render `extract_callback`!) and `gas_prepare` allocates two fresh multi-MB `wgpu::Buffer`s every frame (`5.64 ms`), transferring **`5,550,317,960 bytes` (`5.55 GB`)** in `95s`!
- **Exact Code Cause:** `GasInput::begin_frame` (`gas.rs:390`) only clears `self.terrain_dirty` when `self.uploaded.load(Acquire) == self.terrain_revision`. Under Bevy's `PipelinedRenderingPlugin`, while Render is still preparing frame `N-1` (`uploaded == R_{N-2}`), Main begins frame `N` (`begin_frame` sees `R_{N-2} != R_{N-1}`) and immediately runs SIM `step()`, advancing `terrain_revision` to `R_N`. Render then acknowledges `R_{N-1}`, so on frame `N+1` `begin_frame` sees `R_{N-1} != R_N`. **Equality is never reached for the entire battle**, so `terrain_dirty` retains every edit since `t = 0`!
- **Fix:** Tag dirty spans (or epoch buckets) with their `terrain_revision` and drain all entries with `rev <= uploaded` in `begin_frame` (and only extract `rev > uploaded` in `extract_resource`). Cuts `gas_extract + gas_prepare` by **`~8–11 ms/frame`** and eliminates `99.9%` of the `5.55 GB` PCIe traffic.

### B6 (P1 — Medium-High): Incremental `collapse_promote` Frontier (`crates/voxel/src/collapse.rs:717, 795`) + `battle_wave_step` / `battle_frontier` Spikes
- **Evidence:** `collapse_promote` reaches `2.77 ms` mean / `6.76 ms` p99 / **`16.13 ms` max** (`queued_max = 55,279`); `battle_wave_step` hits `14.88 ms` p99 and `battle_frontier` hits `12.41 ms` p99.
- **Exact Code Cause:** `collapse_promote` calls `extend_frontier()` (`collapse.rs:795`) inside its `while done < max_promote_per_tick` loop, scanning across accumulated `self.known` chunk components as battlefield craters multiply.

### B7 (P2 — 4K GPU Scaling & Local User Config Hazard)
1. **4K GPU Raymarch Cost (`12.85 ms` mean / `21.32 ms` p99 at `3840x2160`):** `terrain-prepass` (`4.16 ms`), `terrain-colour` (`3.84 ms`), and `gas-composite` (`3.18 ms`, `7.68 ms` p99). Needs half-res/upsampled `gas-composite` + screen-tile empty-plume skipping to sustain `90–120+ FPS` at native 4K once CPU bottlenecks are cleared.
2. **Saved User Tuning (`out/range-tuning.txt`):** Contains `melt.3 60` (`6x` below stock steel melt point `360` in `data/range-materials.ron:13`), accelerating hull melting and slag fragment creation (`117,757` fragments in `35s` vs `105,839` stock).

---

## 5. Prioritized Optimization Roadmap (`P0 -> P1 -> P2`)

| Priority | Work Package | Target Files | Expected Savings (Late AI Battle) | Determinism / Risk |
|---|---|---|---|---|
| **P0.1** | **Fix `rubble` >64-unit cliff (`[u64; 4]` hull mask) + incremental settled-fragment spatial index** | `crates/sim-core/src/burst.rs` (`8190`, `7781`, `8951`, `10484`) | **`-22..38 ms/tick`** (`rubble` spikes `44.8 -> <3 ms`, `debris` `25.4 -> ~4 ms`) | Bit-identical state hash if order preserved; low risk |
| **P0.2** | **Bound fragment lifecycle via deterministic resting-crumb voxel re-baking + bounded canopy felling** | `crates/sim-core/src/range_wave_energy.rs:113`, `blast.rs:10128`, `range_matter.rs:542`, `data/range-navigation.ron:84` | **`-15..25 ms/tick` SIM + `-20..35 ms/frame` Client** (caps live fragments `<32k` while keeping `sunk_total == 0`) | Intentional simulation pacing/matter lifecycle update (`GOLDEN` update with proof) |
| **P0.3** | **Parallelize `motion_traffic` (`terrain_changed_in_world`) + parallel `continue_coarse` + enable `LiveHulls` at `>=32` units** | `crates/sim-core/src/blast.rs` (`9578`, `9657`, `9883`), `range_motion.rs:8436` | **`-15..30 ms/tick`** (`motion` `28–45 ms -> 9–14 ms`, kills `35 ms` & `33 ms` serial spikes) | Deterministic per-unit map -> ordered commit; low risk |
| **P0.4** | **Client GPU-instanced fragment renderer & active-only `fragments.capture` (eliminate per-fragment Bevy ECS entities)** | `crates/render/src/bin/blast/fragments.rs`, `fragments/batches.rs`, `moving.rs:931` | **`-25..45 ms/frame` Main + `-15..20 ms` Render** (`fragments_ms`, `main_after_update`, `render_prepare` collapse to `<2 ms`) | Presentation-only (`0` SIM impact); medium effort |
| **P1.1** | **Fix `GasInput` pipelined `terrain_dirty` revision-epoch acknowledgement (`rev <= uploaded`)** | `crates/render/src/gas.rs` (`221`, `292`, `390`, `1401`) | **`-7..11 ms/frame`** (`gas_extract` `5.8 -> <0.1 ms`, `gas_prepare` `5.6 -> <0.3 ms`, `-5.5 GB` uploads) | Presentation-only (`0` SIM impact); very low risk, 1-hour fix |
| **P1.2** | **Incremental `collapse_promote` component frontier + reset `out/range-tuning.txt` `melt.3` override** | `crates/voxel/src/collapse.rs:717,795`, `out/range-tuning.txt` | **`-2..14 ms` p99 spikes** + stops premature steel slag flood | Low risk |
| **P2.1** | **4K GPU pass optimization: half-res bilateral `gas-composite` + coarse tile early-out in `terrain-colour` / `terrain-prepass`** | `crates/render/src/gas.rs`, shaders in `crates/render/src/shaders/` | **`-5..8 ms` GPU in 4K** (`12.8 ms -> ~5–6 ms` GPU, unlocking `120+ FPS` at `3840x2160`) | Presentation-only; medium shader effort |

**Combined Projected Outcome for `world-battle --ai-vs-ai`:**
- **SIM tick time (`64–73` units, late game):** `85.7 ms` (`132.7 ms` p99) -> **`~14–20 ms` (`<30 ms` p99)** — restores **`SimulationRealtimeRatio = 1.000`** (`0` dropped ticks at `20 Hz`) with `>2x` headroom.
- **Native Client FPS (`1600x900`):** `6–8 FPS` late battle -> **`85–130+ FPS` (`1% low > 55 FPS`)**.
- **Native Client FPS (`3840x2160` 4K):** `7.8 FPS` -> **`65–80 FPS`** after P0+P1, and **`110–140+ FPS`** after P2.1.
