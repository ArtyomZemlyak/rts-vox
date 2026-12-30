---
name: voxel-studio
description: Edit and verify full rts-vox maps, Voxel Studio world plans, library assets, destructible structures, units, rail stock and PBR models. Use for terrain and river brushes, fords, forests, published maps, V10 surveys, WKM3 owners, VXF1, Foundry, VXM2, LOD, attachment and damage review.
---

# Voxel Studio

Start at the repository root with [Asset Studio](../../docs/19-asset-studio.md).
Identify the physical source and the actual loader first. Record the revision,
art sources and rights, pitch, target views and one pass/fail case for damage.

| Task | Start here | Check |
| --- | --- | --- |
| Create or reopen a physical map, sculpt terrain, paint grass, plant a forest or cut a river | [Editable worlds](references/editable-worlds.md) | Source RON, full brush history, protected routes, owners, survey and native proof |
| Find a reusable model, assemble a kit or stage a registered unit | [Library](../../docs/voxel-studio/library.md) and [offline editor](../../docs/voxel-studio/editor.md) | Physical grid, rotated footprint, owners, Studio recipe and matching client |
| Design playable routes or tune survey fields | [Map production](../../docs/voxel-studio/playable-map.md) | RON, survey version, rock faces and deposition below them, trees, water, moving shadows and skyline |
| Existing map blocks and destructible props | [World kits](references/world-kits.md) | WKM3 owners, air cuts, same scene and tree LOD |
| Depth, normals and layout | [Terrain V6](references/terrain-v6.md) | Protect roads and pads, then sample the graded RON |
| Living fungal base, shelf fungus or organic Studio body | [Трутовик](references/polypore.md) | `building` preset, explicit `surface:Some(Polypore)`, shared physical volume, F3 and cuts |
| Existing physics, new 3D shell | [Model production](../../docs/voxel-studio/production-models.md) | Lock the grid and mounts, test each moving frame, LOD and failure state |
| Working locomotive, wagon, deck or borer | [Rolling stock](references/rail-stock.md) | RSH1 shells, bogies, couplers, cargo space, wheel pivots and cut ownership |
| Parametric fleet solids and articulated segments | [Foundry](../foundry-3d/SKILL.md) | Physical body, carrier, joints, catalog and published VXM2 v3 |
| Textured hero or fleet refinish | [AAA](../aaa-3d-pbr/SKILL.md) | Registered maps, intact and sliced geometry, GLB binding and replay |
| Concept sheet or silhouette | [image-unit](references/image-unit.md) | Classic cells, Studio RON, masks and contact poses |
| Rigid GLB or connected parts | [GLB and assemblies](references/glb-assembly.md) | VXP with paired RON, every moving frame and attachment |
| Terrain, prop, building or refinish recipe | [Recipes](references/recipes.md) | Occupancy and changed bounds |

## Edit a full map

Follow [Editable worlds](references/editable-worlds.md) for the
`python -B scripts/asset-studio.py world` workflow. Start from the real RON
or a published project's `scene.ron`. Keep the complete `studio-world/1`
history and original owners. Open the editor, save the plan, optionally
adapt a river, then build and verify a new sibling publication. Reopen it
before handing it off. Compare native views of its V10 survey and any WKM3
kit. Check crossings in the simulation with the intended vehicle.

Use the [map guide](../../docs/voxel-studio/worlds.md) for an operator walkthrough.
The library workflow below stages individual models and small assemblies.
Its `studio-plan/1` placements use a different anchor and file format.

## Build a library scene

Start with the physical plan. Use the six presets `harbor`, `depot`,
`outpost`, `fleet`, `quay` and `grove` under `data/asset-studio/library`. The editor
can also make a seeded recipe or a flat site. Preserve the recipe before
moving objects. Both downloads are `studio-plan/1`. The workshop's saved
plan freezes repeats and scatter. The compiler's `recipe.json` is a separate
Studio v1 input with expanded assets.

The preset [Роща на уступе](../../data/asset-studio/library/grove.json) uses
32 × 32 terrain samples at 16 dm. A wall, tower, three crags, three banks
and three pines stay fixed. Two scatter groups add five rocks and eight
woodland objects, filling all 24 slots. The plateau reaches 140 dm, the
wall and tower sit at 110 dm, and the 64 dm wide reserved corridor is at
80 dm. To vary the scatter, change seed 431 in a copy of the source JSON
and reopen it. The editor's Сосновая долина generator makes its own terrain.

Run commands from the root with the asset-tools Python. For a quick example
use a fresh folder and an existing Foundry-enabled checker. The last command
creates an offline HTML editor. Its body directory is the verified subset
copied into this scene.

```powershell
$bin = if ($env:CARGO_TARGET_DIR) { "$env:CARGO_TARGET_DIR/sim-test" } else { 'target/sim-test' }
$env:OPENBLAS_NUM_THREADS = '1'
$env:OMP_NUM_THREADS = '1'
$env:RAYON_NUM_THREADS = '1'
python -B scripts/asset-studio.py library assemble data/asset-studio/library/outpost.json --out out/post-01 --checker "$bin/asset-studio-check.exe"
if ($LASTEXITCODE) { throw 'Studio assembly failed' }
python -B scripts/asset-studio.py library verify out/post-01 --require-assembly
if ($LASTEXITCODE) { throw 'Studio replay failed' }
python -B scripts/asset-studio.py library editor --body-dir out/post-01/models --out out/post-01.html
```

Use `--stock-bodies` for the four stock hulls alone. `--body-dir DIR` embeds
these plus released custom variants. Add `--surfaces assets/packs/world_props_pbr.vpak`
when WPK3 is present. `--previews` bakes resource shelf images. A missing
release leaves a diagnostic volume. Rebuild stale split packages. Pick the same
variant, pitch, team and rotation before comparing views.

With `--surfaces` the oblique preview samples WPK3 normals, occlusion,
roughness and metalness for `crag_*` and `shore_*`. Check the neutral
granite, wooden piles and concrete in the [material review](../../docs/voxel-studio/editor.md#свет-и-материалы).
The maps top out at 128 × 128 and highlights follow the editor camera.
Use the native client to judge final lighting, reflections and damage.

For an interactive scene use the exact `--scene`, optional `--world-kit` and
optional `--studio-models` arguments printed by `assemble`. Supply them to
the matching cached client with `--skip-menu`. The `--studio` single-package
example below applies to a different workflow. Check `assembly.json` exists
before relying on `verify` for the published visual files. Keep the checker
log and require a native shot for any claim about lighting or damage.

## Reuse and placement

Look up the actual templates before starting an unrelated asset from scratch.
Use `library catalog` for placeable models, `library resources` for production
files, and `library editor` for the offline layout and preview. Capture the
seed, manual exclusions and named variants in a `studio-plan/1` file.
For a quick physical export and a resource inventory use

```powershell
python -B scripts/asset-studio.py library catalog --family rail
python -B scripts/asset-studio.py library resources --family foundry
python -B scripts/asset-studio.py library place data/asset-studio/library/harbor.json --out out/port-study
python -B scripts/asset-studio.py library verify out/port-study
```

To check an individual reusable gate, stage it alone, then assemble its saved
plan with the WKM3 shell. Use the same checker and fresh paths as above.

```powershell
python -B scripts/asset-studio.py library model gate --yaw 1 --out out/gate-a --checker "$bin/asset-studio-check.exe"
python -B scripts/asset-studio.py library assemble out/gate-a/plan.json --out out/gate-b --checker "$bin/asset-studio-check.exe"
python -B scripts/asset-studio.py library verify out/gate-b --require-assembly
```

On a full map select `studio_gate` from [the shared catalogue](../../scripts/studio_parts.py)
or use `{"kind":"place","model":"studio_gate","x":320,"z":224,"yaw":1,"scale":1}`
in that map's own plan. Choose a clear site there. For a new independent
prop define ordered half-open boxes and owners in [field parts](../../scripts/world_recipes/field_parts.py),
preserve buried feet, and check all four turns with `python -B -m unittest scripts.test_studio_parts`.
Catalogue changes affect full-map source fingerprints. Keep the original catalogue for existing plans.

Use fresh output directories. The library plan anchor is the minimum XZ after turning,
in decimetres. The exporter centres bodies and rotates object blocks. Preserve
the four ordered pine blocks, the unclipped gate and the protected corridor.
Scale changes physical volume. Check body pitch and equipment again after resizing.
Use `library stock KIND` to stage an existing Foundry rig including articulated
parts. The rail catalogue contains static props. For moving trains use
`library resources --family rail`, follow [Rolling stock](references/rail-stock.md)
and check a working consist in the rail scenario. Preview its launch arguments
with `scripts/play-range.cmd -Rail -Zone 2 -ShowCommand`.

Verify the exported RON with a matching `asset-studio-check` before native review.
Pass `--checker PATH` during export to make this a publication gate. The Python
replay only checks sources and files. For registered fleet models the checker
and client both need Foundry. For `place`, build the optional WKM3 separately
from its sibling `kit.json` following [world kits](references/world-kits.md).
`assemble` does this and packages the selected custom bodies. It uses
`--body-dir` as a strict input cache when supplied.

## Art and physics acceptance

1. Start with a catalogue template and the rotated footprint. Keep the
   entire pad level and `reserved` clear. In `quay` and `grove` the oblique
   [terrain preview](../../docs/voxel-studio/editor.md#земля-и-опора-модели)
   blends relief and colour. Use Plan and Physics for the source columns,
   then verify the RON. A brush stroke can still block a route.
2. Give visible assets continuous, realistic geometry. Use the physical grid
   for support and damage. Carry `crag` bedding into `erratic` toes. Align
   `bank`, `jetty` piles and `breakwater` returns. Water needs the map workflow.
   Place wear on exposed edges and variation where materials meet.
3. Author `crag_`, `shore_`, `arc_` and `fab_` owners locally. Compose authored
   and placement turns once. Keep the pine records ordered. Check filtered
   UVs, normals and a cut after removing an adjacent support.
4. Pair each VXM2 v3 with its GLB and stats. Ranger and Scout have one
   frame with two layers, `rotating_at` = `split` = 12 and 10 respectively.
   Bastion and Stack use 0. Keep stock registrations. Verify pitch, team
   mask, bearing and owners in both streams. Run the
   [broadside and restore check](../../docs/voxel-studio/library.md#боковой-выстрел-и-восстановление)
   against the exact releases. Editor yaw rotates the whole placement.
5. Compare high RTS views from opposite corners, overhead and low side
   views under fixed lighting. Repeat after damage and restore. Check the
   feet, silhouette, clearances, team colours, cut and cast shadow.

## Quick checks

Use CPU checks before a build or GPU run. The layout test reads the HTML
created above. Supply the path of your own generated page when it differs.
Add `--vxm` to check a Foundry shell, `--vxf` for equipment on a volume export,
or `--kit` for the WKM3 directory paired with a survey.

```powershell
python -B -m unittest scripts.test_asset_studio_review
python -B -m unittest scripts.test_studio_library
python -B -m unittest scripts.test_studio_editor scripts.test_studio_body_preview scripts.test_studio_relief
node --test scripts/studio_editor/body_preview.test.cjs scripts/studio_editor/earth.test.cjs scripts/studio_editor/relief.test.cjs
node scripts/studio_editor/layout.test.cjs out/post-01.html
python -B scripts/asset-studio.py model-check data/asset-studio/foundry/Tank/body.json
python -B scripts/asset-studio.py survey-check --help
```

For an optional CPU comparison, run
`node scripts/studio_editor/relief.test.cjs out/full-studio.html` on an
existing HTML bundle built with `--surfaces` and the quay preset. It checks
picking across camera angles and reports median software frame times.

Classic equipment, Foundry and Studio have different registration paths.
A Studio package alone does not enroll a fleet kind. A VXF surface on a
procedural body needs a matching runtime binding. Keep a separate physical
reference for each size. A change to a visual finish must preserve contact,
role codes, matter, weapons and navigation.

For a seeded relief and forest variant on the existing kilometre map, use
`python -B scripts/world_seed.py --seed 431 --biome granite --out out/granite-431`.
Repeat with `--verify` before editing the generated `world.ron`.
For an interactive Windows preview,
`scripts/play-range.cmd -WorldFolder out/granite-431 -Zone 7`
pairs the scene and its survey. Add `-ShowCommand` for an offline check
without launching a window or building.
See [the variant workflow](../../docs/voxel-studio/playable-map.md#варианты-полигона-с-теми-же-игровыми-связями)
for the two other presets, protected footprints and the required survey check.
Keep the generated scene and its matching surface together.

## Shared checks

- The simulation owns matter, collision, role codes, support and damage. Keep the CPU
  template, split and pitch authoritative. Give each solid one moving frame. Check
  connectivity on both sides of each bearing, joint contact and clearance through turns.
- Compare both team colors and pristine, damaged, detached and restored poses.
  Keep tyres and cut surfaces neutral. Compare the detached subtree with the contact report.
- Use the actual matching package. A required pack mismatch must fail validation.
  F3 switches voxel display. F4 controls the grid. Exercise each on a damaged part
  and after save/load. Keep damage states separate from diagnostic views.
- Finish focused CPU checks before opening the client. On a constrained Windows
  host use [world_guard](../../docs/25-graphics-review.md) and one job at a time.
  Stop on a failed check, device error or stalled capture. Preserve its log.
- Use a cached development binary, a fresh shots directory and the same camera.
  The following example is for a standalone Studio package.
  Set `$studio` to the directory containing the paired Studio scene and package,
  `$shots` to a new output directory and `$bin` to the cached sim-test directory.

```powershell
$view = @('--profile-background','--mute','--window','1920,1080','--fps-limit','15',
          '--compute-workers','1','--physics-workers','1','--nav-workers','1')
& "$bin/blast.exe" @view --studio $studio --view exposed --paused --frames 8 --shots $shots
if ($LASTEXITCODE) { throw 'Studio capture failed' }
python -B scripts/image-preview.py "$shots/0000.png"
```

When auditing shared lighting or surface stability, run the paired
[map measurements](../../docs/voxel-studio/playable-map.md#6-отделите-ошибки-освещения-от-мерцания).
Compare the linear light meter against the display images. Separate camera travel
from the stationary hold in `world_motion.py`. For `--path-tracing`, require
the recorded path pass and ready terrain. Compare the same camera, sun,
materials and geometry with the regular path. Check one destroyed surface and
its shadow. Record unsupported hardware or fallback as an unverified run.

Inspect the companion `*.preview.jpg` first. Use a targeted crop only for a specific
detail. Paused frames show appearance. Compare performance in identical unpaused
runs with the existing 200 FPS ceiling. Record omissions and explicit test skips.

For unique exterior UVs and localized paint, contact, relief and runoff see
[V9 bespoke armor](../aaa-3d-pbr/references/bespoke-armor.md). The four-project
import there handles legacy Studio sources. Check the current v3 fleet path in
[model production](../../docs/voxel-studio/production-models.md) before publishing.
