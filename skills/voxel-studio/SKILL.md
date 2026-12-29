---
name: voxel-studio
description: Author and verify rts-vox maps, destructible structures, articulated units, rail stock and PBR models. Use for terrain, world surveys, WKM3, VXF1 shells, Foundry, VXM2, LOD, voxel import, attachment checks and native damage review.
---

# Voxel Studio

Start at the repository root with [Asset Studio](../../docs/19-asset-studio.md).
Identify the physical source and the actual loader first. Record the revision,
art sources and rights, pitch, target views and one pass/fail case for damage.

| Task | Start here | Check |
| --- | --- | --- |
| New playable map or update | [Map production](../../docs/voxel-studio/playable-map.md) | RON, survey version, rock faces and deposition below them, trees, water, moving shadows and skyline |
| Existing map blocks and destructible props | [World kits](references/world-kits.md) | WKM3 owners, air cuts, same scene and tree LOD |
| Depth, normals and layout | [Terrain V6](references/terrain-v6.md) | Protect roads and pads, then sample the graded RON |
| Existing physics, new 3D shell or train | [Model production](../../docs/voxel-studio/production-models.md) | Lock the grid and mounts, test each moving frame, LOD and failure state |
| Parametric fleet solids and articulated segments | [Foundry](../foundry-3d/SKILL.md) | Physical body, carrier, joints, catalog and published VXM2 v3 |
| Textured hero or fleet refinish | [AAA](../aaa-3d-pbr/SKILL.md) | Registered maps, intact and sliced geometry, GLB binding and replay |
| Concept sheet or silhouette | [image-unit](references/image-unit.md) | Classic cells, Studio RON, masks and contact poses |
| Rigid GLB or connected parts | [GLB and assemblies](references/glb-assembly.md) | VXP with paired RON, every moving frame and attachment |
| Terrain, prop, building or refinish recipe | [Recipes](references/recipes.md) | Occupancy and changed bounds |

## Quick checks

These read existing files on CPU. Run the tests without a build or GPU.
Add `--vxm` to check a Foundry shell, `--vxf` for equipment on a volume export,
or `--kit` for the WKM3 directory paired with a survey.

```powershell
python -B -m unittest scripts.test_asset_studio_review
python -B scripts/asset-studio.py model-check data/asset-studio/foundry/Tank/body.json
python -B scripts/asset-studio.py survey-check --help
```

Classic equipment, Foundry and Studio have different registration paths.
A Studio package alone does not enroll a fleet kind. A VXF surface on a
procedural body needs a matching runtime binding. Keep a separate physical
reference for each size. A change to a visual finish must preserve contact,
role codes, matter, weapons and navigation.

For a new relief and forest variant on the existing kilometre map, use
`scripts/world_seed.py --seed 431 --biome granite --out out/granite-431`.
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
