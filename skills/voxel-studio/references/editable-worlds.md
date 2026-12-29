# Editable worlds

Work from the repository root with project Python and matching Foundry
tools. Run one job at a time. Keep logs and stop on errors. See the
[operator guide](../../../docs/voxel-studio/worlds.md).

## 1. Choose one source

Create fresh outputs outside all published folders. The CLI looks for
`asset-studio-check` and `landscape-sample` under `CARGO_TARGET_DIR` or
`target` in `sim-test` then `release`. Build both from the same checkout
with `cargo build --locked --offline --profile sim-test -j1 -p sim-cli --features foundry --bin asset-studio-check --bin landscape-sample`.
A stale checker can hide tank controls or reject `--check-spawn`.

```powershell
$env:OPENBLAS_NUM_THREADS = '1'
$env:OMP_NUM_THREADS = '1'
$env:RAYON_NUM_THREADS = '1'
python -B scripts/asset-studio.py world new --side 2048 --out out/valley.ron
$src = @('--scene', 'out/valley.ron')
python -B scripts/asset-studio.py world editor @src --out out/valley.html
```

- `new` creates continuous terrain, 512–16384 dm per side in multiples of
  32. For example `--side 10240` creates a 1,024 m square at a 16 dm field
  pitch. The UI displays metres. World cells and command coordinates are dm.
  Read the actual grid origin, pitch and extent on existing maps.
  The RON needs an editable heightfield. If absent, return to
  [map production](../../../docs/voxel-studio/playable-map.md).
- For a catalogue map skip `new` and set
  `$src = @('--scene','data/range-proving-ground-v2.ron','--owners','data/asset-studio/world/proving-ground-v2-kit.json')`
  before `editor`. Substitute the chosen RON and matching recipe. Preserve
  ordered block indices including air cuts. Bind [WKM3 owners](world-kits.md)
  to matching physical blocks.
- For a generated 1 km Proving Ground variant, follow [the seed workflow](../SKILL.md#quick-checks)
  with `granite`, `sandstone` or `upland`. Replace the catalogue scene above
  with the verified variant's `world.ron`, keeping its matching Proving Ground
  owners. For a new elevation master use [Terrain V6](terrain-v6.md), then
  open the compiled RON. Publish edits to a fresh folder with a new survey.
- For a Studio export use `$src = @('--scene','out/original/scene.ron')`.
  Its verified `source/base.ron`, `source/kit.json` and `plan.json` reopen
  the original grid, owners and complete history. Keep the whole folder.
  If the manifest is missing, recover the publication before editing.
  The kit's copy of the scene shares its parent history.
  Only legacy exports need `--base ORIGINAL.ron` and possibly `--owners`.

### Reuse a library layout on any compatible map

In the map editor open **F1 → План и сборка → Перенести из мастерской**.
Choose **Пример из библиотеки → Грузовое депо** for the embedded offline plan.
For custom layouts, use **Сохранить план** in the workshop and **Выбрать файл**
in the map editor to load `studio-plan.json`.
Use one object or all static objects. Review any omitted bodies and explicitly
confirm omission. Enter the minimum XZ in metres and choose **Перенести на карту**.
The editor preflights the full group, including gate clearance. Ctrl+Z reverses
the import in one step. **Правка → Сдвиг** (M or 7) activates after import.
Drag one object to move it. A click changes nothing. For deletion, choose
**Ластик** (E) and click the target. Save the new `world-plan.json` with Ctrl+S. Reopening keeps
individual actions, with a fresh undo stack. The terminal alternative in the
same section transfers the whole static group and expects coordinates in dm.

Use `world import-layout` to append a `studio-plan/1` assembly as ordinary
editable `place` actions. Reuse the same layout on each target with that
target's own `@src`. [Two-map example and expected centres](../../../docs/voxel-studio/worlds.md#перенести-сборку-из-мастерской-на-две-карты).

```powershell
python -B scripts/asset-studio.py world import-layout data/asset-studio/library/depot.json @src --at 192 224 --out out/station.json
python -B scripts/asset-studio.py world editor @src --plan out/station.json --focus 397 80 350 560 --out out/station.html
```

These coordinates assume the blank 2048 dm map above. On an edited target
supply `--plan` with the complete target history including unpublished edits.
The published prefix is mandatory. `--at` gives the static group's minimum XZ
in dm. Keep the library file. Repeats and seeded scatter become individual
instances. Source terrain, camera and reserved areas stay behind. Match relative
grades and level every footprint, including openings. A mixed plan requires
explicit `--objects-only` and review of each omitted body. Confirm owners,
clearance, player spawn and access after `world build` and `world verify`.
Never rewrite a foreign world plan's fingerprint to transfer a layout.

## 2. Edit real terrain

Open the HTML. Reserve roads, pads, spawns and crossings. Sculpt slopes
and ridges. Place walls, rocks and trees by rotated XZ centre. Paint grass
and woodland around clear routes. Inspect support and clearance. Use
realistic 3D geometry for art and physical cells for support and damage.

Shape a long ridge, flatten the route and paint exposed rock. Stamp a
`studio_crag` at a supported break in the slope and smaller `studio_erratic`
boulders below it. Use `studio_bank` at the shore. Check the registered
3D faces against their physical blocks from both sides and after a hit.
Reuse these catalogue IDs with new coordinates on another map. Start with
its own plan and retain its existing actions and fingerprint.

Click river points, press Enter to commit or Esc to cancel. Use one continuous
stroke for connected bends. Water requires an interpolated field. Keep banks
inside the map and clear of other basins. Raise the bed locally for a ford.
Save the complete plan as `out/valley-plan.json`. Keep its `studio-world/1`
source fingerprint, which binds RON bytes, owners and catalogue. Resolve a
mismatch at the source. Limits are 512 actions, 512 points per stroke and 8 MiB.
For `editor` and `river`, `--plan` replaces the entire embedded history.
For `build` the replacement plan is positional.

In a system file picker wait for the write to finish. Cancelling or
keeping a later revision open preserves its unsaved state. With the browser
download fallback, confirm the exact downloaded JSON with Ctrl+O to mark
the revision saved without clearing Undo. Use its actual filename in the
build command, including any suffix added by the browser.

## 3. Check a river and publish

For a plan with one river, the optional command below tries natural banks
in radius order. For several rivers add `--river N` with the **one-based
action number**. Skip this command for ordinary banks or a dry map.

```powershell
$plan = 'out/valley-plan.json'
python -B scripts/asset-studio.py world river @src --plan $plan --radius 40 36 32 --out out/natural.json
$plan = 'out/natural.json'
```

Water radius ranges from one field pitch to 200 dm. Repeat `--dry`,
`--ford` (cross along Z) or `--ford-x` windows as `X0 Z0 X1 Z1` in dm,
upper bounds excluded. Require level dry routes, dry ford ends and a
continuous water path across the crossing with 1–2 dm maximum depth per
lane. Bed steps inside the window must be at most 1 dm on both axes.
A ford window checks the finished crossing. Shape the bed first. Repeat
the same window checks on later edits. Optional `--reseat DM` allows a
bounded search for single props. Review reported shifts. Check final forest
clearance. Set `--max-water` for total seed box volume before occlusion and
`--max-blocks` for total blocks, both including the base. Leave headroom under
native limits for subsequent edits. If skipping `river`, set
`$plan = 'out/valley-plan.json'` before building.

```powershell
python -B scripts/asset-studio.py world build $plan @src --out out/map-a
python -B scripts/asset-studio.py world verify out/map-a
python -B scripts/asset-studio.py world editor --scene out/map-a/scene.ron --out out/reopened.html
python -B scripts/asset-studio.py world build --scene out/map-a/scene.ron --out out/map-b
python -B scripts/asset-studio.py world verify out/map-b
```

Compare `world.json` source, state, blocks, water, owners and survey hash
for the unchanged replay. Supply a new positional plan to `build` for the
next revision. Pair `scene.ron` with its V10 `surface/survey.bin` (`RTSVGS10`),
paint masks and optional WKM3 `kit/manifest.json`. `verify` checks files,
bindings, native survey match and a tick with save/restore. For current
packages it also compares the launch zone count with the native scene.
A rebuilt portable `surface/build.json` lists only its two shipped outputs.
The diagnostic index and PNGs stay in the build workspace.

## 4. Prove water and vehicle contact separately

```powershell
cargo run --offline --locked --profile sim-test -j1 -p sim-cli --features foundry --example studio-water-probe -- out/map-a/scene.ron --ticks 120
```

For one reach add `--window X Z WIDTH DEPTH` in dm. Check initial liquid,
pore uptake, outflow, peak cells, mass drift and restored hash. This probe
measures water. To claim a traversable ford, drive the intended vehicle
across the actual edited reach, confirm wet contact, support and exit on
the opposite bank. Compare a mid-contact restore to the uninterrupted run.
Run both chassis on each finished crossing of the Narrows plan in a
single batch. For a custom world use its measured windows. Supply a new
report directory outside the map.

```powershell
cargo build --offline --locked --profile sim-test -j1 -p sim-cli --features foundry --example ford-contact
python -B scripts/asset-studio.py world ford out/map-a --ford 416 720 544 928 --ford 880 1120 1024 1344 --ticks 600 --out out/ford-report
```

The editor’s build panel takes bank positions in metres with one decimal place. Its copy button converts them to integer decimetres for `--ford`. The launch command below the replay starts the real map at the authored spawn, which can differ from the probe start.

Open `index.html` for the interactive profile. Preserve `report.json` and
all trip directories. The tool publishes only when the restored paths
agree, receipts match the map, and every actor reaches a dry exit.
Use `--vehicle tank` or `--vehicle strider` for one chassis. For individual
diagnostics use the native executable directly.

The `ford-contact` example without `--scene` uses the default Proving Ground
fixture. For an authored crossing use the scene and the actual ford window.
The numbers below apply to the first Narrows crossing on a 2048 dm field.

```powershell
cargo run --offline --locked --profile sim-test -j1 -p sim-cli --features foundry --example ford-contact -- tank out/wet-probe --scene out/map-a/scene.ron --ford 416 720 544 928 --ticks 600
```

Use a fresh folder outside the map, then repeat with `strider`. Require
successful exit and `verified.txt`. `contact.csv` alone cannot confirm arrival.
Use `--ford-x` for travel along X. For a different approach, pass the
measured dry endpoints as `--from X Z --to X Z` inside the window.
This probe adds one battle actor, tests both dry footprints and samples
water around the moving chassis centre. It resumes the single original move
from a wet save. Use the separate player mode below for input testing.

For the stock Narrows plan the second crossing uses
`--ford 880 1120 1024 1344`. Use each window once per chassis. Compare
the published terrain key and starting water mass. Each run must
produce its own wet archive, matching observations through arrival and
a matching final state hash. A centre height can dip below the bed in
the walking reference frame. Keep the raw value in `ground_y`. For
walking contacts inspect the loaded sole probes and the water on the
bed under both the chassis and the approach line. Exclude swing legs,
broken legs and water separated by a deck. For a profile, divide
`bed_column` by `units_per_voxel` to get the equivalent water depth in dm
up to the first gap. The horizontal axis of a tick plot is time.

### Put the player in a sandbox

For unzoned, empty fields made with `world new`, use the editor's F1 build
panel to pick exposed ground on a dry, level pad. Keep every column under
the chassis clear, including the outer corners. Recheck the start after
terrain, water and object edits. Esc cancels a pick. Use the restore
button in the build panel to recover the initial tank choice without
changing the terrain history. Save the plan
and copy the generated build command. The optional tank position belongs
to the command and the published `source/spawn.json`, outside the downloaded
history. `world build --scene out/map-a/scene.ron --spawn X Z --out out/drive`
places or moves the tank while preserving source and history. Reopen with
`--no-spawn` on the next build to remove it. The native checker validates
the footprint after all edits. Run `asset-studio-check out/drive/scene.ron
--ride X Z` on the published scene. Choose a reachable destination more
than 8 dm away along at least one axis. Check arrival within 180 ticks and
the subsequent save/restore. In the game, right-click bare ground with
ground fire off. This mode provides a single player tank.

## 5. Check the native view

```powershell
.\scripts\play-range.cmd -WorldFolder out/map-a -ShowCommand
$bin = if ($env:CARGO_TARGET_DIR) { "$env:CARGO_TARGET_DIR/sim-test" } else { 'target/sim-test' }
python -B scripts/asset-studio.py world capture out/map-a --exe "$bin/blast.exe" --look golden --size 1600,900 --camera 320,1150,370,1024,80,1024,1800,45 --camera 950,160,830,1024,80,1024,0,44 --out out/views-a
python -B scripts/image-preview.py out/views-a/view-01.png out/views-a/view-02.png
```

Use cameras over your subject. Each takes eye XYZ, aim XYZ, vertical span
in dm (zero for perspective) and FOV 20–90°. Keep the aim off vertical.
Record the runtime ground lift. Inspect RTS and bank-level preview JPEGs,
then check damage live. Require `capture.json`, ready terrain at quality
2 or 3 for V10 and `path_dispatch` evidence for `--path-tracing`.
Check one matching `WATER_FRAME` per still, with a stable generation and a positive region count plus `Optical(true)` on a wet map. `--allow-old-water-log` is for legacy comparisons only. A null water record gives no evidence of readiness.
Paused captures establish appearance only.

`-WorldFolder` is a Windows launcher option. `-ShowCommand` previews the
arguments without building or launching. It can reject a changed spawn
marker. Run `world verify` for the complete package check. Launching without
`-ShowCommand` can trigger a release build if `target/release/blast.exe` is missing. Pin `--exe`
on `world capture` to use the cached development client.
Studio exports with zones use drive mode. With zero zones
omit `-Zone`. A published sandbox tank starts in drive mode. Other unzoned maps start in overview. Seeded world folders use `world.ron`.
For reproducibility give the next agent the checkout revision, exact binaries,
catalogue, source inputs, ordered plan, package and capture manifests, route
windows, camera arguments, test results and any unverified steps.
