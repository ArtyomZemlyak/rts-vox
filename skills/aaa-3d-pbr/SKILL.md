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
- **Turret separation (`Z_SPLIT`):** Name every rotating turret/barrel/shield/VLS/cupola object with one of the turret tokens (`turret`, `cannon`, `railgun`, `barrel`, `mantlet`, `shield`, `vls`, `optic`, `mast`, `bustle`, `cupola`), keep hull geometry strictly below `Z_SPLIT` and turret geometry strictly above `Z_SPLIT`, set `turret_pivot = (cx, 0.0, Z_SPLIT)`, and pass `--turret-y-glb <Z_SPLIT>` to `vxm2_compile.py` (`0` triangles crossing `turret_y`).
- **Geometry tools:** `make_box` / `make_oriented_box` / `make_prism_z` / `make_prism_y` (with Bevel), `make_loft` (faceted stealth armor or `subsurf=2` organic curves), `make_lathe` (barrels/collars/wheels — remember closed end caps occlude recessed interiors unless Boolean-hollowed!), `make_cylinder_between` (telescoping hydraulic pistons/antennas), `make_torus_ring` (accelerator coils/launch rings), `make_geodesic_shield_dome` (Goldberg dual hexagonal/pentagonal forcefield dome), `boolean_cut` (transfers cutter material to recessed bays/grooves).
- **Shader, Normals & Baking (`make_pbr_material` + `smart_uv_and_bake_pbr`):**
  - **Scene-linear RGB invariant:** All Blender shader RGB sockets are scene-linear — always convert sRGB swatches via `srgb_to_linear`, and **never** use negative linear `ShaderNodeBrightContrast` (clamps R/G < 0 into dark navy blotches).
  - **16-bit deadzoned micro-bump (zero TV-static normals):** Never feed 8-bit height PNGs or per-pixel Gaussian noise into Cycles `ShaderNodeBump` (`±1/255` steps differentiate into `±25°` TV-static normal noise!). Use `prepare_registered_detail_maps` (`float32` deadzoned flat plates + periodic `scipy.ndimage.gaussian_filter` -> `uint16` `I;16` PNG) with `Bump(Distance=0.005, Strength<=0.30)`. For angular stealth armor, avoid floor-grating tiles with black vent slots under box projection (`generate_clean_stealth_armor_tile`).
  - **Face-area Weighted Normals & Hero UV Priority:** Apply `WEIGHTED_NORMAL(mode="FACE_AREA", weight=100, keep_sharp=True)` with `default_smooth_angle=19.0` on faceted stealth armor (`48.0` on lathes/cylinders/domes/Subsurf) to eliminate bevel pillow-shading. Down-scale UVs of flat-color emissives (`0.25x`) and tiny micro-hardware (`< 0.24 m^2`) before `uv.pack_islands` so hero armor plates get ~3× higher texel density.
  - **Emissives & Wreck Power-Off:** Bake dark absorptive glass (`sRGB ~ (0.04, 0.07, 0.11)`) into `albedo.png` for emissive meshes so dead wrecks power off cleanly (no painted cyan stickers), and keep `R <= 0.04` in `emissive_srgb` (two-tone `cyan_deep` + `cyan_core`) with `--emissive-strength 6.0..7.0` so ACES Fitted tonemapping preserves electric blue-cyan HDR Bloom instead of desaturating to flat white.
  - Outputs `model.glb` + 4 OpenGL (`+X/+Y/+Z`) PNG maps (`albedo.png`, `normal.png`, `orm.png`, `emissive.png`). Use `--tex-size 1024` for fast iteration and `--tex-size 2048` for final production (~35s on RTX 5090 OptiX).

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
  --target-length 9.8 `
  --mm 200 `
  --tex-size 2048 `
  --turret-y-glb 1.84 `
  --emissive-strength 6.5
```

What `vxm2_compile.py` guarantees:
- Scales mesh to exact `--target-length` metres, resting cleanly on `Y = 0`.
- Voxelizes via dense adaptive triangle surface sampling + true 3D cavity fill + non-destructive 6-connectivity bridging into `body.json` (`CORE`, `ENGINE`, `WEAPON`, `SENSOR`, `ARMOUR`).
- **100% unconditional per-voxel triangle slicing** (no `box_vol > 27` skip!) + post-slice vertex welding: every output triangle has `max_span <= 1.00` voxel cell, eliminating stretched triangle spikes under arbitrary combat destruction.
- Computes OpenGL `+Y` tangents (`w` flipped to match `bevy_mesh::mikktspace` so `B = w * cross(N, T)` points along `-V_gltf`).
- Encodes all 4 PBR maps as lossless QOI (`crates/render/src/model/qoi.rs` with sRGB/linear/renormalized-normal mip pyramids + 8× anisotropic filtering).

### Stage 4 — Live In-Game RTX Verification & Interactive Showcase

Iterate in the cached `sim-test` build of `blast.exe`; build `--release` once after visuals pass:

```powershell
$common = @("--profile-background", "--window", "1600,900", "--fps-limit", "200", "--compute-workers", "2", "--physics-workers", "2", "--nav-workers", "2")

# 1. Pristine Front 3/4 (`exposed`) & Rear 3/4 (`sheltered`) close-ups
D:\rts-vox-assemblies-20261217\cargo-target\sim-test\blast.exe @common `
  --studio D:\out\studio --view exposed --zoom 0.54 --paused --shots D:\out\captures\showcase --frames 8
D:\rts-vox-assemblies-20261217\cargo-target\sim-test\blast.exe @common `
  --studio D:\out\studio --view sheltered --zoom 0.54 --paused --shots D:\out\captures\rear --frames 8

# 2. Authoritative physical voxel fracture (`sim-cli --features foundry --example studio-destruction`)
D:\rts-vox-assemblies-20261217\cargo-target\sim-test\examples\studio-destruction.exe D:\out\studio\scene.ron D:\out\break
D:\rts-vox-assemblies-20261217\cargo-target\sim-test\blast.exe @common `
  --studio D:\out\studio --load D:\out\break\break.bin --view exposed --zoom 0.58 --paused --shots D:\out\captures\combat\break --frames 8

# 3. Live combat duel (NOTE: always pass `--start-battle` in `--studio` mode so AI & weapons fire!)
D:\rts-vox-assemblies-20261217\cargo-target\sim-test\blast.exe @common `
  --studio D:\out\studio --range D:\out\studio\duel.ron --start-battle --view exposed --zoom 0.72 `
  --shots D:\out\captures\combat\duel --frames 240

# 4. Generate compact previews and inspect *.preview.jpg (never open raw PNGs)
python scripts/image-preview.py D:\out\captures\showcase\*.png D:\out\captures\rear\*.png D:\out\captures\combat\break\*.png D:\out\captures\combat\duel\*.png
```

When building standalone WebGL/Three.js previews (`scripts/aaa_showcase_html.py`), always bind `PMREMGenerator` + `RoomEnvironment` (`scene.environment`) so `metallic > 0.7` reflects environment lighting instead of rendering black, plus `EffectComposer` + `UnrealBloomPass` + `OutputPass` and `flipY = false` on glTF textures.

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
