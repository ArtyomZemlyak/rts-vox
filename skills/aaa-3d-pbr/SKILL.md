---
name: aaa-3d-pbr
description: Build and verify VXM2 v3 fleet shells and Blender hero units with VXM2 v2 and v1 voxel ownership, Cycles PBR atlases, independent Studio readback, native fracture captures and an offline showcase.
---

# AAA 3D PBR · VXM2 v3 and Studio sources

Use [Voxel Studio](../voxel-studio/SKILL.md) for shared capture rules, Classic and VXP.
[Foundry](../foundry-3d/SKILL.md) owns fleet registration. Loading a Studio VXM2
does not register it. The renderer reads the simulation. Never infer collision,
damage, fuel or weapon reach from decorative geometry.

## Current fleet models

First read [model production](../../docs/voxel-studio/production-models.md).
Keep the approved Foundry body and its frame-local grids. A published VXM2 v3
stores an intact stream and a sliced stream. Keep their material flags aligned.
Use `scripts/aaa_fleet_p10b.py` as a worked example for multiple frames and
`scripts/aaa_heroes.py` for the four V9 heroes. Each has a fixed input list.
Review the write targets before running a phase script. Hero export, upgrade
and the fleet `--finish` path write to the live catalog.

For a proposed shell, check the candidate against the **approved** body before
replacing any files. Supply the actual candidate path as `$vxm`.

```powershell
python -B scripts/asset-studio.py model-check data/asset-studio/foundry/Tank/body.json --vxm $vxm
```

The VXM2 check uses the independent frame reader. Follow with texture inspection,
GLB binding checks, fleet verification and in-game damage review. Preserve
physical roles, the seam above the bearing, owner-local cuts, neutral interior
faces and the drive chain. Atlas dimensions and budgets depend on the authoring
recipe. The following commands describe the four original Studio projects.

## Run

Check existing Python, bpy, NumPy, SciPy, Pillow, OptiX, local Three.js r170,
esbuild and the two cached sim-test binaries before changing the environment.
Check source hashes, rights, resolution and tile registration. Keep input files intact.

```powershell
$py = 'D:/rts-vox-tools/venv/Scripts/python.exe'
$env:CARGO_TARGET_DIR = 'D:/rts-vox-assemblies-20261217/cargo-target'
$runs = 'D:/rts-vox-aaa-20261219/v8-macro-crisp/runs'
& $py -B scripts/aaa_build.py eclipse_t1 --out $runs --quality v8 --stages all --jobs 2
```

The other recipe IDs are `aegis_vortex_t1`, `behemoth` and `nimbus`.
Use `--quality v8` for 4096x4096, `--quality draft` for 1024² or `final` for 2048². Source detail resolution
is independent. `--textures`, `--bin-dir`, `--gpu` and `--web-root` select local
resources. Run one OptiX bake at a time, with at most four threads.
`--stages readback` runs prerequisites and stops before replay. A comma-separated
list runs through the latest target. `--from-baked DIR` copies an existing GLB and
four PNGs to a fresh run, recording the imported stages. `--stages inspect`
rechecks the current published package without writing it.

Only complete builds advance `<id>/CURRENT`. Consult `manifest.json`, `audit.json`,
`baked/bake.json`, the replay logs and per-shot logs. Failed work remains in its
own directory. Run `scripts/test_vxm2_compile.py` and
`python -B -m unittest discover -s scripts -p "test_aaa_*.py"` after tool changes.

## Authoring contract

- Define a ModelSpec with stable ID, labels (up to 24 printable characters),
  source paths, builder, emissive strength and PhysicsSpec. Bind PartSpec IDs,
  material, frame, UV class and bevel intent before merging. Work in metres.
  Blender +X is forward, +Y port, +Z up. GLB +Y is up and +Z starboard.
  The root pivots about the grid centre in X/Z. Put the measured turret bearing
  on the exact integer split. Keep hull and rotating parts on their own sides.
  Require measured error below 0.01 m. Manual coordinates alone prove no error bound.
- Studio v1/v2 accepts 100 or 200 mm pitch, axes up to 128, total volume up to 64³,
  fewer than 65,535 occupied cells per frame and at most 500,000 vertices and
  500,000 triangles in the package. Verify supports, connected drive, buried core,
  fuel, sensors and a continuous occupied primary barrel. Eclipse keeps authored
  metres and its port bore. The importer mirrors the source bore. Both physical barrels fire kinetic shots.
- Use Nano Banana for concept sheets and registered 2D tile sources. Record source,
  prompt, seed if available, dimensions, scale, color space and hash. Ask for
  seamless orthographic material samples under even lighting without logos,
  perspective, baked shadows or painted highlights. Derive related height and
  roughness from the same registered features. Build silhouette and motion in Blender.
- Keep visible steps in low geometry. Freeze triangulation and +Y tangent normals
  before baking. For secondary bevels project one high mesh onto one low with
  `bake_bevel_normals`. Check cage topology, mirrored UVs and clearance.
  Bake sRGB albedo and emission, linear normal and ORM (AO, roughness, metallic).
  Use shared exposed wear and cavity deposits across color, r and M. Keep AO in R.
- Derive team paint from the underlying panel field. Preserve relief, fasteners,
  grime and roughness. Give large bare chips their own untinted triangles with
  shared seam positions via `aaa_materials.metal_chips(obj, face_indices)`.
  In v1 a whole triangle carries team tint. Never promise
  neutral pixel chips inside a tinted triangle. Keep markings unpowered.
- Prioritize roofs, cheeks and IFF. Inspect raster coverage, overlaps, missed
  texels, density and foreign-island and black fractions at mip 2–5 after export.
  Tune fractional packing margins and bounded nearest-island padding from those
  measurements. Reserve the palette strip for verified constant emitters only.
  Use 256² emission for verified swatches, preserve full resolution for mixed art.
  The standalone compiler inherits `--tex-size` unless `--emissive-size` is set.
  In v1 the four streams share 16,777,216 decoded pixels. The runtime pack limit is 64 MiB.

## Bespoke exterior finish

Select `--quality v8 --surface v9 --surface-root "$v9/nanobanana"` for
independently packed plates. Omitting both surface flags retains V8.
Use the [V9 recipe and publication checklist](references/bespoke-armor.md)
for the exact source contract, cache, readback and Foundry commands.

- Establish frame, stable part ID, clean finish, serviced area, exposed edge
  and quiet area before joining. Bind explicit IDs on new mirrored parts.
  Keep the source recipe and the nine reviewed JPEGs together.
- Inspect the per-part crop and finish plan, then check both UV resolutions.
  Bake hull and turret contact independently. Check the direction of runoff,
  tangent relief, worn metal and IFF keep-outs at the same physical station.
- Validate the decoded package, genuine negative UV control, native Golden
  captures and moving highlights. Always use matching run slots. Compare
  unpaused frame times separately and follow [Voxel Studio](../voxel-studio/SKILL.md#shared-checks)
  for damage and [Foundry](../foundry-3d/SKILL.md) for registry checks.

## Legacy V6 finish and inspection

- Pass an opt-in `aaa_recipe.Finish`. Trace paint G on the registered source
  before resampling. Supply a clean substrate to `prepare_registered_detail_maps`
  where paint crosses fasteners or joints. Keep the original pigment. Record
  mask, tile, scale, seed, amplitude and hashes in the material manifest.
- Multiply the final linear pigment by a blend toward
  `clamp(microLinear / max(meanLinear, .02), .68, 1.32)`. Seed the periodic
  field by stable part ID. Keep IFF free of grain and conductive scratches.
  Expose dielectric primer before bare metal. Gate oxide by deposits, roll
  by flank normal and lathe grooves by the bearing's local radius.
- Run `& $py -B scripts/aaa_strip_test.py $glb --out $qa` on a baked GLB.
  Review both columns and the worst pair. Require the shifted UV copy to fail.
  Compare the hull and turret samples in the audit through yaw and detachment.
- Find cards with `python -B scripts/asset-studio.py styles --pipeline VXM2-v1`.
  Use `styles show aaa-nimbus-strip-light` or `styles code eclipse_t1`.
  `eclipse` is the observatory. Resolve evidence under the AAA output root.
  Original implementations draw on cpp-3d-styles ([MIT](NOTICE.md)).

## Acceptance

1. Check every owner, split, tangent, KTX2 or QOI, GLB binding and physical signature
   across scene, duel, rear, rot90 and impact. Require the exact expected
   `STUDIO matched` count. Compare physical hashes to the approved version.
2. Follow the [shared native checks](../voxel-studio/SKILL.md#shared-checks).
   Compare both teams near and far, and inspect 0°, 90° and 180° bearing poses.
   A nonzero team triangle count is only a smoke test. Three.js shows appearance.
3. Distinguish F3 cells, F4 grid, a surviving live impact, the break tick,
   detached pieces, delayed snapshots and verified cold wrecks. Elapsed ticks
   alone do not prove cooling. Validate save/load and replay. Record untested
   states explicitly. A voxel fallback launch does not exercise a live F3 toggle.
4. VXM2 interiors use the shared 512² `pbr_cut` tile at 1.6 m. Inspect shell
   scorch, dent seams, cross-cell alignment and real openings. Verify no tint,
   emission or hidden role indicators on cut faces. Keep legacy scars independent.

## V8 hero textures and world rendering

VXM2 v2 uses 4096x4096 KTX2 BC7 sRGB albedo, BC5 tangent normal and BC7
linear ORM, with 256x256 QOI emission and a 2048x2048 BC7 burned ORM.
Check BC and CPU expansion. `ArmorExt` applies microdetail before lighting.
Only `crates/render/src/model/armor_ext.wgsl` may use Bevy imports and shader
defs. Keep signed remainder out of all WGSL. EclipseT1 has twin kinetic barrels.
The single Studio source bore is mirrored in the registered physical body.

Use [world kits](../voxel-studio/references/world-kits.md) for `world-build`,
smooth terrain, destructible structures, instanced trees and rocks. Compare
`--look golden`, `overcast`, `dusk` and `legacy` with a fixed camera.
