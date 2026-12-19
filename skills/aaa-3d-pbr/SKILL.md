---
name: aaa-3d-pbr
description: Build AAA-detail 3D units with smooth/beveled/subdivided geometry, Nano Banana 2K PBR textures (albedo, normal, ORM, emissive + HDR Bloom), Cycles GPU baking, and VXM2 voxel-destructible compilation for live rendering in blast.exe.
---

# AAA 3D PBR (`VXM2` Hybrid Blender + Nano Banana Pipeline)

Child skill of [`voxel-studio`](../voxel-studio/SKILL.md). Use this pipeline when a unit requires **true AAA surface quality** inside live `blast.exe`:
- Smooth organic curves (`Subsurf`), chamfered hard-surface silhouettes (`Bevel`), recessed bays (`Boolean`), smooth vertex normals & tangents;
- Micro-surface detail via **Nano Banana (`image-generator`)** seamless 2K albedo/height/trim maps + **Cycles GPU** raytraced Ambient Occlusion + geometry Pointiness edge wear;
- Full PBR shader in Bevy (`albedo`, `normal`, `ORM` [R=AO, G=Roughness, B=Metallic], `emissive` driving HDR Bloom);
- **100% honest voxel destruction**: every triangle is sliced along the physical voxel grid (`body.json`) so combat impacts blow real holes through the 3D shell, expose charred steel cut faces (`scar_cap`), detach physical flying fragments, and toggle cleanly to `F3` voxel view.

> **Never use Image-to-3D AI mesh generators** — their topology, symmetry, proportions, and UVs are unreliable for articulated RTS units. Always build clean parametric/subdivided geometry in Blender (`bpy`) and use Nano Banana strictly for **2D concept sheets and seamless PBR textures**.

## Universal Engine Coexistence

`VXM2` coexists seamlessly with every older pipeline in the same `blast.exe` binary:
- Classic Voxels (`-Classic` / `F3`)
- Legacy Studio `VXP` (`model.vxp`)
- Foundry Parametric `VXM1` (all 31 fleet units)
- AAA PBR `VXM2` (`model.vxm`, loaded automatically by `--studio <dir>` or Foundry catalog)

## Prerequisites

Dedicated Python 3.11 tools environment (outside the git repo, e.g. `D:\rts-vox-tools\venv`):

```powershell
uv venv D:\rts-vox-tools\venv --python 3.11
uv pip install --link-mode=copy --python D:\rts-vox-tools\venv\Scripts\python.exe numpy pillow scipy trimesh bpy
```

Verify Blender GPU baking:
```powershell
D:\rts-vox-tools\venv\Scripts\python.exe -c "import bpy; print('BPY:', bpy.app.version_string)"
```

## 4-Stage Production Workflow

### Stage 1 — Concept & Seamless 2K PBR Textures (Nano Banana)

Use `image-generator` (Nano Banana) to create:
1. Optional 3/4 + ortho concept sheet (or work from user-supplied concept art).
2. **Flat orthographic top-down seamless PBR texture tiles** (no perspective, no shadows, evenly lit):
   - Armor plate albedo (e.g. `behemoth_armor_albedo.jpg`, `nimbus_carapace_albedo.jpg`)
   - Monochrome height/bump sheet (`scifi_armor_height.jpg`: recessed seams, hex rivets, cooling louvers, beveled hatches)
   - Track tread / mechanical texture (`track_tread_albedo.jpg`)

Inspect generated textures via `python scripts/image-preview.py <img...>` before baking.

### Stage 2 — High-Detail 3D Modeling & Cycles GPU PBR Baking (`scripts/aaa_blender_kit.py`)

Write a clean parametric Blender builder script (see reference pilots `scripts/aaa_behemoth_t3000.py` and `scripts/aaa_nimbus_t3000.py`) using `scripts/aaa_blender_kit.py`:

- **Coordinate convention (Blender):** `+X` forward nose, `+Y` left, `+Z` up, in metres. The glTF exporter converts automatically to engine `+X` forward, `+Y` up, `-Z` left.
- **Turret separation:** Name every rotating turret/barrel/shield/VLS object with one of the turret tokens (`turret`, `cannon`, `railgun`, `barrel`, `mantlet`, `shield`, `vls`, `optic`, `mast`, `bustle`) and keep turret geometry above `turret_y` so the engine's `turret_y` cleanly rotates the turret!
- **Geometry tools:** `make_box` (with Bevel), `make_loft` (faceted or `subsurf=2` organic curves), `make_lathe` (barrels/collars/wheels), `make_cylinder_between` (hydraulic pistons/antennas/trim conduits), `make_torus_ring` (accelerator coils), `make_dome` (geodesic shield emitter), `boolean_cut` (recessed bays).
- **Shader & Baking (`make_pbr_material` + `smart_uv_and_bake_pbr`):**
  - Box-projects Nano Banana albedo + height maps, multiplies Cycles Raytraced AO, blends geometry Pointiness metallic edge wear, and packs one shared UV atlas across all objects.
  - Keep Blender emissive bake intensity `<= 1.0` so 8-bit `emissive.png` preserves saturated neon color; drive real HDR Bloom via `--emissive-strength 5.0..7.5` in `vxm2_compile.py`.
  - Outputs `model.glb` + 4 PNG maps (`albedo.png`, `normal.png`, `orm.png`, `emissive.png`).
  - Use `--tex-size 1024` for fast visual iteration (~15-30s on RTX GPU), and `--tex-size 2048` for final production bake.

### Stage 3 — Compile to Engine `VXM2` + Playable Studio Bundle (`scripts/vxm2_compile.py`)

```powershell
D:\rts-vox-tools\venv\Scripts\python.exe scripts/vxm2_compile.py `
  --glb D:\out\baked\model.glb `
  --albedo D:\out\baked\albedo.png `
  --normal D:\out\baked\normal.png `
  --orm D:\out\baked\orm.png `
  --emissive D:\out\baked\emissive.png `
  --out D:\out\studio `
  --title "T-3000 BEHEMOTH" `
  --callsign "BHM-3K" `
  --target-length 9.6 `
  --mm 200 `
  --tex-size 2048 `
  --turret-y-frac 0.53 `
  --emissive-strength 6.0
```

What `vxm2_compile.py` guarantees:
- Scales mesh to exact `--target-len` metres, sits base cleanly on `Y = 0`.
- Voxelizes into a solid physical `body.json` occupancy grid with `CORE`, `ENGINE`, `WEAPON` (continuous X-run for muzzle alignment), and `ARMOUR` roles.
- Slices every triangle along voxel planes (Sutherland-Hodgman) while linearly interpolating `pos`, smooth `normal`, `uv0`, and `tangent` — zero UV distortion across voxel cuts.
- Encodes all 4 PBR maps as lossless QOI (decoded natively in pure Rust by `crates/render/src/model/qoi.rs` with mip pyramids + 8× anisotropic filtering).
- Writes `model.vxm` (`VXM2`), `stats.json`, `scene.ron` (showcase), and `duel.ron` (live combat damage test).

### Stage 4 — Live In-Game RTX Verification & Visual Iteration

Iterate in the fast cached `sim-test` build of `blast.exe`; build `--release` once after visuals pass:

```powershell
# 1. Pristine 3/4 showcase close-up (--shots writes PNGs into the target directory)
D:\rts-vox-assemblies-20261217\cargo-target\sim-test\blast.exe `
  --studio D:\out\studio --view exposed --zoom 0.55 --paused `
  --shots D:\out\captures\showcase --frames 8

# 2. Live combat destruction (verify voxel holes, charred inner cuts, intact outer PBR)
D:\rts-vox-assemblies-20261217\cargo-target\sim-test\blast.exe `
  --studio D:\out\studio --range D:\out\studio\duel.ron --view exposed --zoom 0.70 `
  --shots D:\out\captures\combat --frames 180

# 3. Generate compact previews and inspect *.preview.jpg (never open raw PNGs)
python scripts/image-preview.py D:\out\captures\showcase\*.png D:\out\captures\combat\*.png
```

Check every capture for:
1. Silhouette & proportions vs. concept sheet (turret size, railgun length, stance width).
2. Material read under Bevy ACES lighting (metallic reflections, micro-normal panel seams, AO crevices, chipped edge wear).
3. HDR Bloom intensity (glowing vents/coils/shield should bloom crisply without washing out adjacent armor).
4. Clean turret split & honest voxel holes with charred steel `scar_cap` on battle damage.
5. `F3` voxel grid legibility.

## Engine Files Reference

- `crates/render/src/model/qoi.rs` — zero-dep QOI decoder + linear/sRGB/normal mip pyramid generator
- `crates/render/src/model/pbr_mesh.rs` — `VXM2` binary parser, `draw_pbr`, denting, charred `scar_cap` cuts, `F3` `Cells` fallback
- `crates/render/src/model/polygon.rs` & `foundry.rs` — universal `Pack::parse` dispatching `VXM1` and `VXM2`
- `crates/render/src/bin/blast/model_atlas.rs` — `PbrMaterialBank` uploading 4 QOI textures into Bevy `StandardMaterial` + HDR emissive + burned wreck twin
