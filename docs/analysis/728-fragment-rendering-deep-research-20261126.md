# 728 — Deep Research: Rendering & Smooth Motion of 3D Debris Fragments (2026-11-26)

## 1. Problem Statement & Empirical Baseline

In `world-battle --ai-vs-ai` (`docs/analysis/725-mega-performance-audit-20261125.md`), client-side 3D fragment rendering and motion interpolation consume **24.9% of total match wall time** (`18.32 ms/frame` mean across `0..95s`), escalating to **32%+ (`35–55 ms/frame` combined Main + Render overhead)** once `scene.sim.matter.debris.fragments` grows to `222,218` (`t=95s`) and `444,453` (`1800` ticks).

Workload composition from `playable-world.txt` (`1800` ticks, `444,453` total fragments):
- **Moving / flying fragments (`!resting || velocity != 0`):** `500..4,095` peak (**`< 0.92%`** of total).
- **Motionless resting fragments (`resting && velocity == 0`):** `~440,358` (**`> 99.08%`** of total).
- **Complex multi-material detached unit hull sections (`chunk.is_some()`):** `< 0.1–0.2%` (`tens to a few hundred`), requiring 7-finish procedural PBR maps (`unit_surface.rs`) and charred damage state (`wreck.rs`).
- **Simple untextured fragments (`chunk.is_none()`):** **`> 99.8%`** (`single` `1x1x1` cubes = `196,927`, `full` `4x4x4` 16-variant rubble piles = `196,949`, plus small `2..4` bitmasks).

---

## 2. Exact Root Causes in Current Architecture

### 2.1 Redundant Full-Array History Capture (`moving.rs:931`, `history.rs:12`)
`moving::before` iterates over **all `N` fragments** before every simulation tick, converting `3 x Fx` (`i64 -> f64 -> f32`) and storing `(u64, Vec3)` into `History::positions` (`~6.7 ms` at `222k`, `~13.5 ms` at `444k`), solely in case a sleeping fragment wakes during `sim.step()`. Yet every sleeping fragment's pre-wake world translation is *already* cached inside its persistent render slot (`Slot.current.translation`).

### 2.2 Static Batch Thrashing & Build Starvation (`fragments/batches.rs:8-10, 123-303`)
1. **Per-frame `O(N)` `Stamp` rebuild & comparison:** `Batches::update` constructs `Vec<Stamp>` (`~112 B x 444k = ~49 MB` write) and runs `self.input != self.scratch` (`~98 MB` read) every frame, including `0`-step render frames.
2. **Tile invalidation domino (`batches.rs:138, 196-204`):** Grouping `PIECES = 64` per `(tile_32x32x32, mat)` means a single newly landed leaf in a `32^3` tile invalidates the altered group, **immediately despawning its `RestingBatch` mesh (`Self::retire`)** and forcing all 64 members back into **64 individual Bevy ECS `Entity`s** (`Prepared::Replace`).
3. **Throughput starvation (`BUILDS = 8/frame`):** At `8 FPS`, `8 builds/frame x 64 pieces = 4,096 pieces/sec` can be batched, whereas forest felling + combat produce `5,000–12,000 pieces/sec`. Thousands of groups sit permanently unpublished, stranding **`50,000–150,000+` individual Bevy `Entity`s** in the ECS world.

### 2.3 Stranded Bevy ECS & PBR Render-World Scaling (`fragments.rs:192`, `PostUpdate`, `Render`)
- Serial main-thread ECS query/command loop over all `N` entries (`fragments.rs:192-366`).
- `main_after_update` (`11.7 ms` p99 / `25.0 ms` max): `TransformPropagate` + `CheckVisibility` across `1 main camera + 4 shadow cascades` (`5 x 100k = 500k` CPU AABB frustum tests/frame).
- `render_prepare` (`20.8 ms` p99 / `37.9 ms` max): Bevy PBR `MeshUniform` extraction, binning, and GPU buffer preparation for tens of thousands of tiny draws.
- Sub-pixel raster overdraw: drawing `44`-triangle rubble meshes (`rubble.rs:119`) for distant `< 1 px` crumbs across main view + 4 shadow cascades.

### 2.4 Smooth Motion Artifacts (`fragments/slots.rs:97-102`)
1. **Zero rotational interpolation:** `interpolate()` lerps `translation` at `120–200 Hz`, but snaps `rotation` (`Quat`) at discrete `20 Hz` (`50 ms`) steps — visibly strobing on tumbling debris and blown-off turrets.
2. **First-tick birth freeze (`0..50 ms`):** Newly spawned explosion fragments lack an entry in `previous`, so `previous.unwrap_or(current.translation)` holds them frozen in mid-air at their end-of-tick-1 position for an entire `50 ms` before they start moving on tick 2.
3. **Chord vs ballistic parabola:** Linear `lerp(p0, p1, alpha)` flattens gravity arcs over `50 ms` steps.

---

## 3. Pipeline Integration Constraints in `rts-vox`

Any replacement architecture must preserve exact integration with:
1. **`EarlyPrepass` (`depth` + `normal` textures):** `terrain_prepass` (`crates/render/src/gas.rs:1667-1697`) loads Bevy's prepass depth & normals (`LoadOp::Load`), merges raymarched voxel depth/normals, and copies depth for `ssao`, `voxel-occlusion`, silhouette outlines (`crates/render/src/edge.rs`), and volumetric smoke occlusion (`gas-composite`).
2. **Directional cascade shadow maps (`crates/render/src/gas/shadows.rs`, `mesh_shadows.wgsl`):** Raymarched terrain samples Bevy's cascade shadow maps so large fragments/wrecks cast shadows onto terrain.
3. **Read-only determinism (`docs/13-gpu.md`):** Zero mutation of `sim.matter.debris`; `picking::pick` (`fragments/picking.rs:59`) already raycasts directly against `sim.matter.debris.fragments` on click without touching Bevy ECS.
4. **Laboratory diagnostic heatmaps (`laboratory::metric_mode()`):** Instant per-fragment RGB metric recoloring without multi-second mesh rebuilds.

---

## 4. Architectural Variants Compared

| Criterion | V1: Fixed CPU Static Batching (Append-Only + Active Pool) | V2: Bevy `Material` GPU Instancing / Vertex-Pulling (`~20` Entities) | V3: Full GPU-Driven Indirect (`Compute Cull + Hi-Z + LOD + DrawIndirect`) | V4: Hybrid Voxel-Terrain Splat / Re-Bake (`terrain_words`) | V5: Analytical Cuboid Impostors / Screen Splatting (as `LOD2`) |
|---|---|---|---|---|---|
| **Bevy ECS Entities** | `~3,000–8,000` batches + `4,096` pooled active | **`~20` permanent** (+ `<300` `chunk` wrecks) | **`1` render item** (+ `<300` `chunk` wrecks) | `0` for baked crumbs; `<4,096` active | Used inside V2/V3 for `<2 px` crumbs |
| **Main + Render CPU (`444k` frags)** | `~4.5–8.0 ms` (spikes on crater blasts) | **`~0.4–0.9 ms`** | **`~0.25–0.5 ms`** | **`~0.2 ms`** (+ saves `20+ ms` SIM in C2!) | `0.0 ms` extra CPU |
| **GPU Cost (`900p` / `4K`)** | `0.6 ms` / `2.8 ms` (no LOD) | `0.4 ms` / `1.6 ms` | **`0.15 ms` / `0.55 ms`** (Hi-Z + shadow/size LOD) | **`0.00 ms` extra** (free in terrain raymarch!) | **`-60..80%` raster** in 4K & far zoom |
| **VRAM Footprint (`444k` frags)** | `1,100–2,200 MB` duplicated vertices | **`14.2 MB`** (`32 B/instance`) | **`16.0 MB`** (`32 B` + indirect/vis buffers) | **`0 MB` extra** (uses existing `150 MB` grid) | `0 MB` extra |
| **`Laboratory` Heatmap Switch** | `150–400 ms` stall (rebuilds all meshes) | **`< 0.3 ms`** (1 color buffer upload) | **`< 0.3 ms`** | Requires unbaked metric overlay or SIM mode | **`< 0.3 ms`** |
| **Close-Up Visual Fidelity** | Exact (`100%` current) | **Exact (`100%` current + `200 Hz` rot!)** | **Exact (`100%` current + `200 Hz` rot!)** | Axis-aligned voxel cubes for baked soil/leaves | Seamless at `<2 px` screen radius |
| **Implementation Complexity** | Low (`2–3` files) | **Low-Medium** (uses Bevy PBR/Prepass/Shadows natively) | Medium-High (custom `Core3d` phase/shadow plumbing) | Low (render) / Medium (SIM conservation) | Low (15-line shader branch in V2/V3) |

---

## 5. Adversarial Review Audit (`#178`) — Critical Corrections (`P0 / P1`)

An adversarial source-level review (`#178`) audited Sections 1–4 against Bevy `0.19`, `docs/13-gpu.md`, and the `blast` fragment/shader codebase, catching **8 critical (`P0`) and major (`P1`) traps** that reshape the final blueprint:

### 5.1 Factual & Lifecycle Traps (`P0 / P1`)
1. **`[P0]` Batched pieces have `entry.slot == None` (`fragments.rs:248-256`):**
   - `Slot.current.translation` does **not** hold batched resting fragments today because `Prepared::Batched` calls `entry.slot.take()`. Furthermore, when `fragments` order becomes non-monotonic, `History::capture` (`history.rs:15-19`) allocates a `444k`-entry `HashMap<u64, Vec3>` (`self.imported`).
   - *Correction:* Only remove `History::capture` together with `Batches`, reading pre-wake poses from a persistent `cpu_mirror: Vec<GpuInstance>` indexed by a stable `id -> gpu_slot` freelist before applying post-step updates.
2. **`[P0]` Discovering deltas & `0`-step frame short-circuit:**
   - `sim.matter.debris.fragments` is a flat `Vec<Fragment>` with no change log. Gating CPU sync strictly on `(scene.sim.tick, scene.generation, mode)` immediately drops **all intermediate `120–200 Hz` render frames (`0` SIM steps) to `0.00 ms` CPU** (updating only `uniform alpha: f32`), while tick-bearing frames either consume a read-only `debris` change log or run a parallel diff against `cpu_mirror`.
3. **`[P1]` Worse `Batches` domino + `MAIN_WORLD` double-memory:**
   - `batches.rs:176-205` chunks each `(tile_32^3, mat)` in array order: inserting/removing 1 piece in `part 0` shifts **every downstream `part 1..k`** in that tile, retiring hundreds of entities at once. Also `Stamp` is `136 B` (`Fx = i64`), and `retained_mesh` (`fragments.rs:23`) sets `RenderAssetUsages::MAIN_WORLD`, doubling both CPU RAM and GPU VRAM in V1.

### 5.2 Bevy `0.19` / Vulkan Pipeline Traps (`P0 / P1`)
4. **`[P0]` Variant 2 (`Material` + `StorageBuffer`) hits 3 severe Bevy `0.19` traps:**
   - **`@builtin(instance_index)` UB:** Standard Bevy `Material` uses `DrawMesh` (`instance_count = 1`), where built-in `EarlyPrepass`, `Shadow`, and `MainOpaquePass3d` shaders index `mesh[instance_index]`. Issuing an instanced draw without custom `Opaque3d`, `Opaque3dPrepass`, and `Shadow` vertex pipelines causes out-of-bounds GPU reads.
   - **`ShaderStorageBuffer` full re-upload trap:** Mutating `Assets<ShaderStorageBuffer>` via `AsBindGroup` re-extracts and re-uploads the **entire `14+ MB` buffer** every tick (`~280–420 MB/s`). True `16–128 KB` delta uploads require a persistent `wgpu::Buffer` + small staging buffer + 1 scatter compute pass.
   - **Arbitrary `shape: u64` & `5x` shadow vertex blowup:** `fragments.rs:62` only maps unpainted soil/stone `u64::MAX` (`side=4`) to the `16` rubble variants; steel `u64::MAX` and partial `shape: u64` bitmasks produce hundreds of distinct shapes (requiring a shared **`MegaMesh`** vertex/index buffer rather than `~20` fixed entities), and `NoFrustumCulling` without compute culling shades `444k x 5` (`2.22M`) instances across `1` camera + `4` shadow cascades.
5. **`[P0]` Reject client-only `terrain_words` baking (V4-render) & billboard `LOD2` (V5):**
   - `terrain_words` (`docs/13-gpu.md:154-190`) is a **toroidal local `TerrainWindow`** overwritten on camera pan and coupled to `ADR-804`/`806` dirty ranges, while losing rotations, `mm` scale, team paint, bevel normals, and cascade shadows. Only authoritative `sim-core` `World` coalescing (`P0.2`) is valid.
   - Screen-space billboard impostors (`V5`) either break hardware Early-Z (`frag_depth`), create shimmering 1-px outline noise in `edge.wgsl` (`edge.rs:50-62`), or misalign in directional shadow cascades. Replace `LOD2` billboards with **`LOD1` = plain 12-triangle unbeveled cube** + `< 0.3 px` cull.
6. **`[P1]` Skip Hi-Z in Variant 3:**
   - `terrain_prepass` (`gas.rs:1630-1698`) merges raymarched depth *after* Bevy's `EarlyPrepass`, so same-frame terrain Hi-Z is unavailable without pass reordering. 5-view frustum + screen-pixel (`< 0.3 px`) + shadow-cascade size culling (`< 0.25m` in cascades `2..3`) captures `85–90%` of the GPU gain cleanly.

### 5.3 Smooth-Motion Math Fixes (`P0 / P1`)
7. **`[P0]` Drop parabolic gravity arch & guard birth back-projection:**
   - Over a `50 ms` tick (`dt = 0.05s`), `0.5 * 9.81 * dt^2 * 0.25` is only **`3.1 mm`** (visually imperceptible), whereas applying it on bounce/slide ticks makes resting/sliding debris hop off the ground (and signed `g < 0` flips the arch). Drop the parabolic term completely.
   - Post-bounce `pos_curr - vel * dt` extrudes newly spawned collided fragments underground or behind walls at `alpha = 0`; only interpolate from an explicit birth origin recorded by `sim-core` (or `pos_curr` when collided).
   - Preserve exact-join snap (`lifecycle_tests.rs:91-143`): snap `prev = curr` whenever `f.resting && (shape, side, mm) changed`, while keeping landing interpolation (`lifecycle_tests.rs:148-165`) when transitioning `!resting -> resting` with unchanged geometry.
8. **`[P0 / P1]` Hemisphere-aligned `nlerp` + split `32 B + 32 B` motion buffers + `f64` delta:**
   - Raw `slerp` divides by `sin(theta)` -> **`NaN`** when `q0 == q1`, and spins `>180 deg` backward when `dot(q0, q1) < 0.0`. Use **`nlerp`** (`normalize(mix(q0, select(q1, -q1, dot(q0, q1) < 0.0), alpha))`).
   - Resolve the `32 B` vs `72 B` layout budget by splitting into:
     - **`GpuInstance` (`32 B` x `444k` = `14.2 MB`):** `pos_curr: [f32; 3]` (12B), smallest-three `rot_curr: u32` (4B), `colour_mat: u32` (4B), `scale_f16_mesh_u16: u32` (4B), `active_idx: u32` (4B, `u32::MAX` when sleeping), `flags: u32` (4B).
     - **`ActiveMotion` (`32 B` x `<= 4,096` moving = `128 KB`):** `delta_pos: [f32; 3]` computed in `f64` on CPU (`(curr_f64 - prev_f64) as Vec3`, preventing `f32` cancellation at `24 km` coordinates) + `rot_prev: u32` + `flags`.

---

## 6. Final Corrected Target Blueprint ("V3-Lite" + Companion `P0.2`)

1. **Fragment Class Split:**
   - `chunk.is_some()` (`< 300` multi-material unit hull sections): retain Bevy PBR `WitnessArt` entities + add hemisphere-safe `nlerp` rotation.
   - `chunk.is_none()` (`99.8%+` bulk fragments): zero Bevy ECS entities; managed by custom GPU instancer.
2. **Tick-Gated Delta Sync (`20 Hz`, `0.00 ms` on `0`-step render frames):**
   - Persistent `id -> gpu_slot` freelist + `cpu_mirror: Vec<GpuInstance>`.
   - On `0`-step render frames (`120–200 Hz`), update **only `uniform alpha: f32`** (`0.00 ms` CPU).
   - When `(sim.tick, generation, mode)` advances, read pre-wake poses from `cpu_mirror[gpu_slot]` (eliminating `moving.rs:931` `History::capture`), upload dirty `GpuInstance` patches (`16–128 KB`) + compact `ActiveMotion` (`<= 128 KB`) via staging + 1 scatter compute pass.
3. **Shared `MegaMesh` (`LOD0` Beveled + `LOD1` 12-Tri Cube):**
   - Single static/appendable vertex+index buffer holding the `16` beveled rubble piles, `LOD1` 12-tri unbeveled cube (`< 2 px` proxy), and cached `(shape: u64, side)` meshes, plus a shader material LUT (`metallic`, `roughness`, `emissive`) supporting `< 0.3 ms` `laboratory` heatmap switches.
4. **Single Compute Cull Pass -> `5` Indirect Draw Slices (`Opaque3dPrepass`, `Opaque3d`, `Shadow`):**
   - One compute dispatch tests active slots against `1` main frustum + `4` directional shadow cascade frusta, dropping `< 0.3 px` crumbs everywhere and `< 0.25 m` crumbs in cascades `2..3`, writing `DrawIndexedIndirect` buffers consumed by a custom multi-phase `RenderCommand` with matching `NormalPrepass` + `DepthPrepass` outputs for `terrain_prepass` and `edge.wgsl`.

---

## 7. Implementation & Verified Release A/B Results (`2026-11-26`)

Implemented across `crates/render` (`src/fragment_gpu.rs`, `src/fragment_{upload,cull,prepass,shade}.wgsl`, `src/bin/blast/fragments/instancer.rs`, `src/bin/blast/fragments/instancer_tests.rs`, `src/bin/blast/fragments.rs`, `src/bin/blast/fragments/slots.rs`, `src/bin/blast/moving.rs`, `src/gas.rs`, `src/bin/blast.rs`) with `0` edits outside `crates/render`, including two post-profile hardening fixes (`Arc<AtomicUsize>` append-only tail extraction/upload + `32-bit` `mesh_id` with `lod1_first_meshlet` in `mesh_infos[id].w` + `[i16; 6]` quantized `LOD1` AABB deduplication, and 16-entry bounded lookahead + monotonic `prev_live_idx` re-locking in `Instancer::sync`).

### 7.1 Automated & Visual Verification
- `cargo test --profile sim-test -p render --lib`: **173 passed, 0 failed** (including headless `naga` validation of all 4 self-contained WGSL shaders and `> 65,536` `MegaMesh` tail-extraction test).
- `cargo test --profile sim-test -p render --bin blast fragments::`: **36 passed, 0 failed** (`1e-4` world vertex/normal/colour parity, `24 km` `f64` `delta_pos` precision, wake without `History`, exact-join snap, landing interpolation, `!world.solid` birth guard, cursor re-lock, and `laboratory` metric recoloring).
- `cargo test --profile sim-test -p harness --test architecture --test docs`: **12/12** (`architecture`) and **7/7** (`docs`) passed.
- **Visual & `wgpu` verification (`out/performance/v3-lite-verify-20261126/visual-{shell,siege}/*.preview.jpg`):** `0` `wgpu` validation errors or warnings; beveled 3D rubble, rotated flying shrapnel, felled forest debris, 4-cascade terrain shadows, `edge.wgsl` outlines, SSAO, molten HDR emissive (`13|14|16`), and volumetric gas occlusion verified clean.

### 7.2 Uncontaminated Release A/B Profile (`world-battle`, `1600x900`, `8/8` Workers, `FpsLimit 200`)
Evidence: `out/performance/mega-audit-20261125/native-world-{45s,95s}` vs `out/performance/v3-lite-verify-20261126/native-world-{45s,95s}` (`ValidForComparison = True`, `InvalidReasons = none` on all runs). Note that freeing client frame time allowed the `95s` run to advance **`+86` further ticks** into heavier late combat (**`258,135` peak fragments vs `222,218` baseline**):

| Metric (`95s` `world-battle`) | Before (`mega-audit`, `222k` frags) | After (`V3-Lite`, `258k` frags) | Improvement |
|---|---:|---:|---|
| **`fragments_ms` (`80..95s` late battle mean / p95 / p99)** | `15.80 / 29.92 / 33.12 ms` | **`4.87 / 5.42 / 8.08 ms`** | **`3.25x` mean / `5.52x` p95 / `4.10x` p99 faster** |
| **`fragments_ms` (full `95s` mean / p99)** | `7.12 / 23.11 ms` | **`2.15 / 5.21 ms`** | **`3.31x` mean / `4.43x` p99 faster** |
| **`fragments_ms` (`0`-step render frames mean / p95)** | `0.514 / 1.659 ms` | **`0.165 / 0.270 ms`** | **`3.12x` mean / `6.14x` p95 faster** |
| **`main_after_update` (Bevy PostUpdate mean / p99 / max)** | `5.97 / 11.68 / 25.01 ms` | **`3.00 / 4.07 / 4.53 ms`** | **`2.00x` mean / `2.87x` p99 / `5.52x` max faster** |
| **`render_prepare - gas_prepare` (`85..95s` Bevy prepare)** | `9.95 ms` (`@ 222k`) | **`4.05 ms` (`@ 258k`)** | **`2.46x` faster (`render_prepare` max `37.94 -> 18.70 ms`)** |
| **`extract_callback - gas_extract` (non-gas extract)** | `1.10 ms` | **`0.95 ms`** | **`-13.3%`** (`0` full-buffer copies) |
| **Total GPU Fragment Instancer (`cull + prepass + 4 shadows + shade`)** | *(scattered across PBR)* | **`0.183 ms` mean** (`0.036 + 0.027 + 0.090 + 0.030`) | **Sub-`0.2 ms` total GPU @ `258k` fragments** |
| **Frame `P95 / P99 / Max` (`95s`)** | `131.39 / 145.23 / 195.81 ms` | **`121.96 / 132.31 / 163.28 ms`** (`128.70 ms` matched `<=1079t` p99) | **`-16.53 ms` matched P99 / `-32.53 ms` Max** |
| **`MeanFps` (`95s` full / matched `tick <= 1079`)** | `13.62 / 13.62 FPS` | **`15.04 / 15.83 FPS`** (`45s` matched: `18.39 -> 20.83 FPS`) | **`+16.2%` matched FPS (`+10.9%` 1% Low FPS)** |
| **`SimulationTicks` / `SimulationRealtimeRatio`** | `1,079` / `0.5662` | **`1,165` / `0.6114`** | **`+8.0%` simulation throughput** |

### 7.3 Post-Implementation Adversarial Code Audit (`#214`) Hardening
- **Atomic Async `scatter_pipeline` Gate (`fragment_gpu.rs`):** Gated `active_motion_buf`, `slots_buf` grow/upload, `pipeline.high_water`, and `FragmentCullUniform.counts.x` together behind `slots_can_apply` so deferred `>2048` patch batches while `scatter_pipeline` compiles never desync motion indices or drop `copy_buffer_to_buffer` on resize.
- **`PaletteTable::intern` `u16` Saturation & `look_id` Sync (`fragment_gpu.rs`, `instancer.rs`):** Guarded `u16` saturation before cast (`0` wraparound to white slot `0` past `65,536` colours) with a `16,384`-bucket `4-4-4-2` fallback, added `look_id` to `sync_key` and `recolor_all`, cached `cull`/`geom`/`shade` `BindGroup`s across frames, shrank peak slot/visibility buffers on `generation_changed`, and switched `fragments_shadow` fallback to `LoadOp::Clear(0.0)`.
