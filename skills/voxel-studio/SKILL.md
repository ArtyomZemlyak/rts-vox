---
name: voxel-studio
description: Turn a prompt or concept image into an rts-vox scenario containing terrain, a rigid, wheeled, walking or wheel-legged unit, a static building, or destructible props. Use for generation, voxel import, and masked terrain revisions in this repository.
---

# Voxel Studio

Start in the repository root with [Asset Studio](../../docs/19-asset-studio.md).
Use the physical recipe and intended motion to choose the route.

| Input | Output | Verification and instructions |
| --- | --- | --- |
| Concept sheet or silhouette | Classic cells and Studio RON | [image-unit](references/image-unit.md) · compare masks and contact poses |
| Existing rigid GLB or connected parts | VXP and paired RON | [GLB and assemblies](references/glb-assembly.md) · check every moving frame and attachment |
| Terrain, prop, building or refinish | Staged recipe and voxel output | [Recipes](references/recipes.md) · compare occupancy and changed bounds |
| Existing map blocks, forests and rocks | `world-build` and a matched map | [World kits](references/world-kits.md) |
| Dry depth, normals and layout | Asset Studio v2 heightfield | [Terrain V6](references/terrain-v6.md) · protect routes and verify packed layers |
| Parametric fleet solids | Registered VXM1 and body.json | [Foundry](../foundry-3d/SKILL.md) · verify the registry and catalog fingerprint |
| Textured Blender hero model | VXM2 v2 or v1 and matching Studio scenes | [AAA](../aaa-3d-pbr/SKILL.md) · independent readback, replay and native captures |

Classic stock registrations come from stock_fleet.py. Foundry has its own registry.
A standalone Studio package does not enroll a new fleet kind.

## Shared checks

- The simulation owns matter, collision, role codes, support and damage. Keep the CPU
  template, split and pitch authoritative. Give each solid one moving frame. Check
  connectivity on both sides of each bearing, joint contact and clearance through turns.
- Compare both team colors and pristine, damaged, detached and restored poses.
  Keep tyres and cut surfaces neutral. Compare the detached subtree with the contact report.
- Use the actual matching package. A required pack mismatch must fail validation.
  F3 switches voxel display. F4 controls the grid. Exercise each on a damaged part
  and after save/load. Keep damage states separate from diagnostic views.
- For native smoke runs use a fresh shots directory, a hidden window and the same camera.
  Share these flags across workflows.

```powershell
$view = @('--profile-background','--window','1600,900','--fps-limit','200',
          '--compute-workers','2','--physics-workers','2','--nav-workers','2')
& "$env:CARGO_TARGET_DIR/sim-test/blast.exe" @view --studio $studio --view exposed --paused --frames 8 --shots $shots
python scripts/image-preview.py "$shots/0000.png"
```

Inspect the companion `*.preview.jpg` first. Use a targeted crop only for a specific
detail. Paused frames show appearance. Compare performance in identical unpaused runs.

## V8, V9 and world rendering

For unique exterior UVs and localized paint, contact, relief and runoff use
the [V9 bespoke armor workflow](../aaa-3d-pbr/references/bespoke-armor.md).
Publish all four projects with `--preserve-body` and check the body hashes.
Use the same Golden camera and binary revision for both sides of a comparison.

VXM2 v2 uses 4096x4096 KTX2 BC7 sRGB albedo, BC5 tangent normal and BC7
linear ORM, with 256x256 QOI emission and a 2048x2048 BC7 burned ORM.
Check BC and CPU expansion. `ArmorExt` applies microdetail before lighting.
Only `crates/render/src/model/armor_ext.wgsl` may use Bevy imports and shader
defs. Keep signed remainder out of all WGSL. EclipseT1 has twin kinetic barrels.
The single Studio source bore is mirrored in the registered physical body.

Use [world kits](references/world-kits.md) for `world-build`,
smooth terrain, destructible structures, instanced trees and rocks. Compare
`--look golden`, `overcast`, `dusk` and `legacy` with a fixed camera.
