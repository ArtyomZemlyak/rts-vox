# Editable worlds

Work from the repository root with project Python and matching Foundry
tools. Run one job at a time. Keep logs and stop on errors. See the
[operator guide](../../../docs/voxel-studio/worlds.md).

## 1. Choose one source

Create fresh outputs outside all published folders. The CLI looks for
`asset-studio-check` and `landscape-sample` under `CARGO_TARGET_DIR` or
`target` in `sim-test` then `release`.

```powershell
$env:OPENBLAS_NUM_THREADS = '1'
$env:OMP_NUM_THREADS = '1'
$env:RAYON_NUM_THREADS = '1'
python -B scripts/asset-studio.py world new --side 2048 --out out/valley.ron
$src = @('--scene', 'out/valley.ron')
python -B scripts/asset-studio.py world editor @src --out out/valley.html
```

- `new` creates continuous terrain, 512–16384 dm per side in multiples of
  32. Read the actual grid origin, pitch and extent on existing maps.
  The RON needs an editable heightfield. If absent, return to
  [map production](../../../docs/voxel-studio/playable-map.md).
- For a catalogue map skip `new` and set
  `$src = @('--scene','data/range-proving-ground-v2.ron','--owners','data/asset-studio/world/proving-ground-v2-kit.json')`
  before `editor`. Substitute the chosen RON and matching recipe. Preserve
  ordered block indices including air cuts. Bind [WKM3 owners](world-kits.md)
  to matching physical blocks.
- For a Studio export use `$src = @('--scene','out/original/scene.ron')`.
  Its verified `source/base.ron`, `source/kit.json` and `plan.json` reopen
  the original grid, owners and complete history. Keep the whole folder.
  Only legacy exports need `--base ORIGINAL.ron` and possibly `--owners`.

## 2. Edit real terrain

Open the HTML. Reserve roads, pads, spawns and crossings. Sculpt slopes
and ridges. Place walls, rocks and trees by rotated XZ centre. Paint grass
and woodland around clear routes. Inspect support and clearance. Use
realistic 3D geometry for art and physical cells for support and damage.

Click river points, press Enter to commit or Esc to cancel. Use one continuous
stroke for connected bends. Water requires an interpolated field. Keep banks
inside the map and clear of other basins. Raise the bed locally for a ford.
Save the complete plan as `out/valley-plan.json`. Keep its `studio-world/1`
source fingerprint, which binds RON bytes, owners and catalogue. Resolve a
mismatch at the source. Limits are 512 actions, 512 points per stroke and 8 MiB.
An explicit `--plan` replaces the entire embedded history.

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
lane. Reapply these checks on later edits. Optional `--reseat DM` allows a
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
bindings, native survey match and a tick with save/restore.

## 4. Prove water and vehicle contact separately

```powershell
cargo run --offline --locked --profile sim-test -j1 -p sim-cli --features foundry --example studio-water-probe -- out/map-a/scene.ron --ticks 120
```

For one reach add `--window X Z WIDTH DEPTH` in dm. Check initial liquid,
pore uptake, outflow, peak cells, mass drift and restored hash. This probe
measures water. To claim a traversable ford, drive the intended vehicle
across the actual edited reach, confirm wet contact, support and exit on
the opposite bank. Compare a mid-contact restore to the uninterrupted run.
The `ford-contact` example without `--scene` uses the default Proving Ground
fixture. For an authored crossing use the scene and the actual ford window.
The numbers below apply to the first Narrows crossing on a 2048 dm field.

```powershell
cargo run --offline --locked --profile sim-test -j1 -p sim-cli --features foundry --example ford-contact -- tank out/wet-probe --scene out/map-a/scene.ron --ford 416 720 544 928 --ticks 600
```

Use a fresh folder outside the map, then repeat with `strider`. Require
successful exit and `verified.txt`. `contact.csv` alone cannot confirm arrival.
This probe adds one battle actor, tests both dry footprints and samples
water around the moving chassis centre. It resumes the single original move
from a wet save. Use the separate player mode below for input testing.

### Put the player in a sandbox

For unzoned, empty fields made with `world new`, use the editor's F1 build
panel to pick a dry pad. Leave room for the whole chassis. Save the plan
and copy the generated build command. The optional tank position belongs
to the command and the published `source/spawn.json`, outside the downloaded
history. `world build --scene out/map-a/scene.ron --spawn X Z --out out/drive`
places or moves the tank while preserving source and history. Reopen with
`--no-spawn` on the next build to remove it. The native checker validates
the footprint after all edits. Run `asset-studio-check out/drive/scene.ron
--ride X Z` with a nearby clear destination to test the player's move and
one subsequent save/restore. This mode provides a single player tank.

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
Paused captures establish appearance only.

`-WorldFolder` is a Windows launcher option. `-ShowCommand` prints arguments
without validating the files, building or launching. Removing it can trigger
a release build if `target/release/blast.exe` is missing. Pin `--exe`
on `world capture` to use the cached development client.
Studio exports with zones use drive mode. With zero zones
omit `-Zone`. A published sandbox tank starts in drive mode. Other unzoned maps start in overview. Seeded world folders use `world.ron`.
For reproducibility give the next agent the checkout revision, exact binaries,
catalogue, source inputs, ordered plan, package and capture manifests, route
windows, camera arguments, test results and any unverified steps.
